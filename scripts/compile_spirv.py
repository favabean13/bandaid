#!/usr/bin/env python3
"""Compiles the project's HLSL shaders to SPIR-V for Vulkan, beside the DXIL the D3D12 build makes.

What is compiled:

- `shaders/replace/<hash>.<stage>.hlsl` (or `$LARP_SHADERS_DIR/replace/`): the replacement shaders
  `apps/larp/build.rs` compiles to DXIL, with the same entry (`main`), profiles (`cs_6_6`, `ps_6_6`,
  `vs_6_6`, `ms_6_6`), HLSL 2021 and `-O3`. Each goes to `<out>/shader-replace/<hash>.<stage>.spv`;
  a `.views` or `.interface` file beside a source is copied beside its output, as build.rs does.
- `crates/larp-gpu/src/mvfg.hlsl`: once per pass, `PASS` 0 to 7, as `crate::mvfg` compiles it, into
  `<out>/layer/mvfg.pass<N>.spv`.
- `crates/larp-gpu/src/nis/NIS_Main.hlsl`: the sharpening pass with `crate::sharpen`'s defines, SDR and
  HDR, into `<out>/layer/nis.sdr.spv` and `nis.hdr.spv`. NIS's own Vulkan binding path (`NIS_DXC=1`) is on.

The layer's other utility shaders, HLSL in Rust strings that `D3DCompile` builds at run time
(`host.rs`, `indirect.rs`, `rt.rs`, `rrdecode.rs`, `planes.rs`, `postfx.rs`), are not compiled here, and
neither are the title's own programs, which `larp-shader` translates to DXIL at run time.

How D3D12 bindings become Vulkan bindings (one rule for every file):

- register space N -> descriptor set N
- binding = register + 0 for b (constant buffers), + 256 for t (SRVs), + 512 for u (UAVs),
  + 768 for s (samplers). So `t252, space1` is set 1, binding 508; `b0, space0` set 0, binding 0.
- `ResourceDescriptorHeap` -> set 2, binding 0, and `SamplerDescriptorHeap` -> set 3, binding 0 (dxc
  aliases one runtime array per resource type there: VK_EXT_mutable_descriptor_type or descriptor
  buffers on the host side).
- Constant and structured buffers keep D3D's packing (`-fvk-use-dx-layout`; the host needs
  scalarBlockLayout), so the bytes the title and the layer write mean the same thing.
- NIS's explicit `[[vk::binding(n, 0)]]` attributes win over the rule for its file.

What the SPIR-V asks of a Vulkan host: Vulkan 1.3; shaderInt64 (the replacements use uint64_t); ray
queries (VK_KHR_ray_query) for the ones that trace; storage images and texel buffers without a format
(`shaderStorageImageReadWithoutFormat`, `...WriteWithoutFormat`) where a typed UAV declares none.
`[WaveSize(32)]` is not carried by SPIR-V: the host asks for 32-lane subgroups when it makes the
pipeline (VK_EXT_subgroup_size_control, `requiredSubgroupSize = 32`).

The compiler must be a dxc built with SPIR-V code generation: the Vulkan SDK's, or a release from
github.com/microsoft/DirectXShaderCompiler. The Windows SDK's dxc has none. It is `--dxc`, else the one
`DXC` names, else `$VULKAN_SDK/bin/dxc`, else `dxc` on the path. dxc validates every module it writes
(SPIRV-Tools' validator, for the target environment and layout above).

Usage: python scripts/compile_spirv.py [--dxc PATH] [--out DIR] [--jobs N] [--only replace|layer]
Writes `<out>/report.txt` (each file: compiled or failed, with dxc's messages). Exits 1 if any failed.
"""

from __future__ import annotations

import argparse
import os
import shutil
import subprocess
import sys
from concurrent.futures import ThreadPoolExecutor
from dataclasses import dataclass, field
from pathlib import Path

REPO = Path(__file__).resolve().parent.parent

# The replacement stages and their profiles (apps/larp/build.rs `STAGES`).
STAGES = {"compute": "cs_6_6", "pixel": "ps_6_6", "vertex": "vs_6_6", "mesh": "ms_6_6"}

# Vulkan binding = D3D register + shift, per register class, in every space.
SHIFTS = {"b": 0, "t": 256, "u": 512, "s": 768}
RESOURCE_HEAP = (0, 2)  # (binding, set)
SAMPLER_HEAP = (0, 3)

COMMON = [
    "-nologo",
    "-spirv",
    "-fspv-target-env=vulkan1.3",
    "-fvk-use-dx-layout",
    "-HV",
    "2021",
    "-E",
    "main",
]
for kind, shift in SHIFTS.items():
    COMMON += [f"-fvk-{kind}-shift", str(shift), "all"]
COMMON += ["-fvk-bind-resource-heap", *map(str, RESOURCE_HEAP)]
COMMON += ["-fvk-bind-sampler-heap", *map(str, SAMPLER_HEAP)]

# crate::sharpen: NIS's block and group sizes (`BLOCK`, `THREADS`).
NIS_BLOCK = 32
NIS_THREADS = 128
MVFG_PASSES = 8  # crate::mvfg `PASSES`


@dataclass
class Job:
    source: Path
    output: Path
    profile: str
    defines: list[str] = field(default_factory=list)
    opt: str = "-O3"


@dataclass
class Result:
    job: Job
    ok: bool
    messages: str


def find_dxc(named: str | None) -> str:
    if named:
        return named
    if os.environ.get("DXC"):
        return os.environ["DXC"]
    sdk = os.environ.get("VULKAN_SDK")
    if sdk:
        for sub in ("bin", "Bin"):
            for exe in ("dxc", "dxc.exe"):
                candidate = Path(sdk) / sub / exe
                if candidate.is_file():
                    return str(candidate)
    found = shutil.which("dxc")
    if found:
        return found
    sys.exit("no dxc: pass --dxc, set DXC or VULKAN_SDK, or put a dxc with SPIR-V support on the path")


def check_spirv_support(dxc: str) -> None:
    try:
        run = subprocess.run([dxc, "--help"], capture_output=True, text=True, check=False)
    except OSError as e:
        sys.exit(f"dxc ({dxc}) did not start: {e}")
    text = run.stdout + run.stderr
    if "-spirv" not in text:
        sys.exit(f"{dxc} has no SPIR-V code generation (the Windows SDK's has none): use the Vulkan SDK's dxc")
    if "-fvk-bind-resource-heap" not in text:
        sys.exit(f"{dxc} is too old for ResourceDescriptorHeap in SPIR-V: use dxc 1.8.2403 or newer")


def replacement_jobs(shaders: Path, out: Path) -> tuple[list[Job], list[str]]:
    sources = shaders / "replace"
    dest = out / "shader-replace"
    dest.mkdir(parents=True, exist_ok=True)
    jobs: list[Job] = []
    problems: list[str] = []
    for path in sorted(sources.iterdir()) if sources.is_dir() else []:
        if path.suffix not in (".hlsl", ".views", ".interface"):
            continue
        name = path.stem  # <hash>.<stage>
        hash_, _, stage = name.partition(".")
        valid = len(hash_) == 16 and all(c in "0123456789abcdef" for c in hash_) and stage in STAGES
        if not valid:
            problems.append(f"{path}: not named <16 hex digits>.<compute|pixel|vertex|mesh>{path.suffix}")
            continue
        if path.suffix != ".hlsl":
            shutil.copy2(path, dest / path.name)
            continue
        jobs.append(Job(path, dest / f"{name}.spv", STAGES[stage]))
    return jobs, problems


def layer_jobs(out: Path) -> list[Job]:
    src = REPO / "crates" / "larp-gpu" / "src"
    dest = out / "layer"
    dest.mkdir(parents=True, exist_ok=True)
    # D3DCompile builds these as cs_5_1; dxc's lowest compute profile is cs_6_0.
    jobs = [Job(src / "mvfg.hlsl", dest / f"mvfg.pass{p}.spv", "cs_6_0", [f"PASS={p}"]) for p in range(MVFG_PASSES)]
    for hdr, label in ((0, "sdr"), (1, "hdr")):
        defines = [
            "NIS_DXC=1",
            "NIS_SCALER=0",
            f"NIS_HDR_MODE={hdr}",
            f"NIS_CLAMP_OUTPUT={1 - hdr}",
            f"NIS_BLOCK_WIDTH={NIS_BLOCK}",
            f"NIS_BLOCK_HEIGHT={NIS_BLOCK}",
            f"NIS_THREAD_GROUP_SIZE={NIS_THREADS}",
        ]
        jobs.append(Job(src / "nis" / "NIS_Main.hlsl", dest / f"nis.{label}.spv", "cs_6_0", defines))
    return jobs


def shown(path: Path) -> str:
    try:
        return str(path.relative_to(REPO))
    except ValueError:
        return str(path)


def compile_one(dxc: str, job: Job) -> Result:
    part = job.output.with_suffix(".spv.part")
    args = [dxc, *COMMON, "-T", job.profile, job.opt]
    for define in job.defines:
        args += ["-D", define]
    args += [str(job.source), "-Fo", str(part)]
    try:
        run = subprocess.run(args, capture_output=True, text=True, check=False)
    except OSError as e:
        return Result(job, False, f"dxc did not start: {e}")
    messages = (run.stdout + run.stderr).strip()
    if run.returncode != 0 or not part.is_file():
        part.unlink(missing_ok=True)
        return Result(job, False, messages)
    os.replace(part, job.output)
    return Result(job, True, messages)


def main() -> int:
    parser = argparse.ArgumentParser(description=__doc__.split("\n")[0])
    parser.add_argument("--dxc", help="a dxc with SPIR-V support")
    parser.add_argument("--out", type=Path, default=REPO / "target" / "spirv", help="output folder")
    parser.add_argument("--jobs", type=int, default=os.cpu_count() or 1)
    parser.add_argument("--only", choices=("replace", "layer"))
    args = parser.parse_args()

    dxc = find_dxc(args.dxc)
    check_spirv_support(dxc)
    shaders = Path(os.environ.get("LARP_SHADERS_DIR") or REPO / "shaders")
    out: Path = args.out
    out.mkdir(parents=True, exist_ok=True)

    jobs: list[Job] = []
    problems: list[str] = []
    if args.only in (None, "replace"):
        found, problems = replacement_jobs(shaders, out)
        jobs += found
    if args.only in (None, "layer"):
        jobs += layer_jobs(out)

    print(f"dxc: {dxc}\ncompiling {len(jobs)} shaders into {out} with {args.jobs} jobs", flush=True)
    results: list[Result] = []
    with ThreadPoolExecutor(max_workers=max(1, args.jobs)) as pool:
        for result in pool.map(lambda j: compile_one(dxc, j), jobs):
            results.append(result)
            mark = "ok  " if result.ok else "FAIL"
            print(f"  {mark} {result.job.output.relative_to(out)}", flush=True)

    failed = [r for r in results if not r.ok]
    lines = [
        f"dxc: {dxc}",
        "flags: " + " ".join(COMMON) + " -T <profile> -O3",
        f"compiled: {len(results) - len(failed)} of {len(results)}",
        *problems,
        "",
    ]
    for r in results:
        lines.append(f"{'ok' if r.ok else 'FAILED'}  {r.job.output.relative_to(out)}  <- {shown(r.job.source)}"
                     + (f"  [{', '.join(r.job.defines)}]" if r.job.defines else ""))
        if r.messages:
            lines += ["    " + m for m in r.messages.splitlines()]
    (out / "report.txt").write_text("\n".join(lines) + "\n", encoding="utf-8")

    print(f"{len(results) - len(failed)} of {len(results)} compiled; report: {out / 'report.txt'}")
    for problem in problems:
        print(problem)
    return 1 if failed or problems else 0


if __name__ == "__main__":
    sys.exit(main())
