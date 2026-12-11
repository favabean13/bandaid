//! Compiles the layer's own HLSL to SPIR-V, for the Vulkan host, with a dxc that writes SPIR-V:
//! `LARP_DXC_SPIRV`, else `DXC`, else `$VULKAN_SDK/bin/dxc`, else `dxc` on the path, the first of
//! them that has SPIR-V code generation (the Windows SDK's dxc has none).
//!
//! Where no such dxc is found, the modules are the ones in `prebuilt/`, which a build with one
//! writes there when `LARP_SPIRV_PREBUILT=write` (and which are committed, so that a build needs
//! no Vulkan SDK): a `cargo:warning` says which was used.
//!
//! Bindings, one rule for every module (`docs/vulkan-port.md`): register space N is descriptor set
//! N; binding = register + 0 (b), + 256 (t), + 512 (u), + 768 (s), the pixel stage's 1024
//! further on but its `b0` (binding 1); D3D's buffer layout. Then the root views and tables of
//! space 0 (t and u registers) move to set 1, where `larp_vk::RootLayout` pushes them; the user
//! data (`b0`) and static samplers stay in set 0.

use std::path::{Path, PathBuf};
use std::process::Command;

/// One module: its name (`<name>.spv`), source (from the workspace's root), entry, profile and
/// defines.
struct Job {
    name: String,
    source: &'static str,
    entry: &'static str,
    profile: &'static str,
    defines: Vec<String>,
}

fn job(name: &str, source: &'static str, entry: &'static str, profile: &'static str) -> Job {
    Job {
        name: name.to_owned(),
        source,
        entry,
        profile,
        defines: Vec::new(),
    }
}

/// `crate::sharpen`'s NIS block and group sizes; `crate::mvfg`'s passes; `crate::rrdecode`'s
/// root signature (the attribute that names it is read by D3D's compilers alone).
const NIS_BLOCK: u32 = 32;
const NIS_THREADS: u32 = 128;
const MVFG_PASSES: u32 = 8;
const RR_ROOT: &str = "RootConstants(num32BitConstants=2, b0), DescriptorTable(SRV(t0, numDescriptors=3), UAV(u0, numDescriptors=3))";

fn jobs() -> Vec<Job> {
    let s = |f: &'static str| f;
    let mut jobs = vec![
        job(
            "plane_corners",
            s("crates/larp-gpu/shaders/plane_corners.hlsl"),
            "corner",
            "vs_6_0",
        ),
        job(
            "plane_steps",
            s("crates/larp-gpu/shaders/plane_steps.hlsl"),
            "plane",
            "ps_6_0",
        ),
        job(
            "plane_floats",
            s("crates/larp-gpu/shaders/plane_floats.hlsl"),
            "plane",
            "ps_6_0",
        ),
        job(
            "card_compare",
            s("crates/larp-gpu/shaders/card_compare.hlsl"),
            "main",
            "cs_6_0",
        ),
        job(
            "card_fetch",
            s("crates/larp-gpu/shaders/card_fetch.hlsl"),
            "main",
            "cs_6_0",
        ),
        job(
            "indirect_clamp",
            s("crates/larp-gpu/shaders/indirect_clamp.hlsl"),
            "main",
            "cs_6_0",
        ),
        job(
            "planes.corner",
            s("crates/larp-gpu/shaders/planes.hlsl"),
            "corner",
            "vs_6_0",
        ),
        job(
            "planes.texel",
            s("crates/larp-gpu/shaders/planes.hlsl"),
            "texel",
            "ps_6_0",
        ),
        job(
            "planes.composite",
            s("crates/larp-gpu/shaders/planes.hlsl"),
            "composite",
            "ps_6_0",
        ),
        job(
            "postfx.vs",
            s("crates/larp-gpu/shaders/postfx.hlsl"),
            "vs",
            "vs_6_0",
        ),
        job(
            "postfx.ps",
            s("crates/larp-gpu/shaders/postfx.hlsl"),
            "ps",
            "ps_6_0",
        ),
        Job {
            defines: vec![format!("LARP_RR_ROOT=\"{RR_ROOT}\"")],
            ..job(
                "rr_decode",
                s("crates/larp-gpu/shaders/rr_decode.hlsl"),
                "larp_rr_decode",
                "cs_6_0",
            )
        },
        job(
            "rt_decode",
            s("crates/larp-gpu/shaders/rt_decode.hlsl"),
            "main",
            "cs_6_0",
        ),
        job(
            "rt_positions",
            s("crates/larp-gpu/shaders/rt_positions.hlsl"),
            "main",
            "cs_6_0",
        ),
        job(
            "rt_instances",
            s("crates/larp-gpu/shaders/rt_instances.hlsl"),
            "main",
            "cs_6_0",
        ),
        job(
            "rt_triangles",
            s("crates/larp-gpu/shaders/rt_triangles.hlsl"),
            "main",
            "cs_6_0",
        ),
        job(
            "rt_copy",
            s("crates/larp-gpu/shaders/rt_copy.hlsl"),
            "main",
            "cs_6_0",
        ),
        job(
            "vk.ui.vs",
            s("crates/larp-vk/shaders/ui.hlsl"),
            "vs",
            "vs_6_0",
        ),
        job(
            "vk.ui.ps",
            s("crates/larp-vk/shaders/ui.hlsl"),
            "ps",
            "ps_6_0",
        ),
        job(
            "vk.count_dispatch",
            s("crates/larp-vk/shaders/count_dispatch.hlsl"),
            "main",
            "cs_6_0",
        ),
    ];
    for pass in 0..MVFG_PASSES {
        jobs.push(Job {
            defines: vec![format!("PASS={pass}")],
            ..job(
                &format!("mvfg.pass{pass}"),
                "crates/larp-gpu/src/mvfg.hlsl",
                "main",
                "cs_6_0",
            )
        });
    }
    for (hdr, label) in [(0, "sdr"), (1, "hdr")] {
        jobs.push(Job {
            defines: vec![
                "NIS_DXC=1".into(),
                "NIS_SCALER=0".into(),
                format!("NIS_HDR_MODE={hdr}"),
                format!("NIS_CLAMP_OUTPUT={}", 1 - hdr),
                format!("NIS_BLOCK_WIDTH={NIS_BLOCK}"),
                format!("NIS_BLOCK_HEIGHT={NIS_BLOCK}"),
                format!("NIS_THREAD_GROUP_SIZE={NIS_THREADS}"),
            ],
            ..job(
                &format!("nis.{label}"),
                "crates/larp-gpu/src/nis/NIS_Main.hlsl",
                "main",
                "cs_6_0",
            )
        });
    }
    jobs
}

const FLAGS: &[&str] = &[
    "-nologo",
    "-spirv",
    "-fspv-target-env=vulkan1.3",
    "-fvk-use-dx-layout",
    // (every module's entry is `main`, whatever its HLSL calls it: the name `larp-vk`'s
    // pipelines ask for)
    "-fspv-entrypoint-name=main",
    "-HV",
    "2021",
    "-O3",
    "-fvk-b-shift",
    "0",
    "all",
    "-fvk-t-shift",
    "256",
    "all",
    "-fvk-u-shift",
    "512",
    "all",
    "-fvk-s-shift",
    "768",
    "all",
    "-fvk-bind-resource-heap",
    "0",
    "2",
    "-fvk-bind-sampler-heap",
    "0",
    "3",
];

/// The first dxc among the candidates that writes SPIR-V.
fn find_dxc() -> Option<PathBuf> {
    let mut candidates: Vec<PathBuf> = Vec::new();
    for var in ["LARP_DXC_SPIRV", "DXC"] {
        if let Some(p) = std::env::var_os(var).filter(|p| !p.is_empty()) {
            candidates.push(p.into());
        }
    }
    if let Some(sdk) = std::env::var_os("VULKAN_SDK") {
        let bin = Path::new(&sdk).join("bin");
        candidates.push(bin.join("dxc"));
        candidates.push(bin.join("dxc.exe"));
    }
    candidates.push("dxc".into());
    candidates.into_iter().find(|dxc| {
        Command::new(dxc)
            .arg("--help")
            .output()
            .is_ok_and(|o| String::from_utf8_lossy(&o.stdout).contains("-spirv"))
    })
}

/// Moves the bindings 256 to 767 of set 0 (space 0's t and u registers), and the pixel stage's
/// 1280 to 1791, to set 1.
fn root_views_to_set1(words: &mut [u32]) {
    const OP_DECORATE: u32 = 71;
    const BINDING: u32 = 33;
    const DESCRIPTOR_SET: u32 = 34;
    let decorations = |words: &[u32]| {
        let mut found = Vec::new();
        let mut at = 5;
        while at < words.len() {
            let (op, len) = (words[at] & 0xffff, (words[at] >> 16) as usize);
            if len == 0 {
                break;
            }
            if op == OP_DECORATE && len == 4 {
                found.push((at, words[at + 1], words[at + 2], words[at + 3]));
            }
            at += len;
        }
        found
    };
    let found = decorations(words);
    let moved: Vec<u32> = found
        .iter()
        .filter(|&&(_, _, d, v)| d == BINDING && ((256..768).contains(&v) || (1280..1792).contains(&v)))
        .map(|&(_, target, _, _)| target)
        .collect();
    for (at, target, d, v) in found {
        if d == DESCRIPTOR_SET && v == 0 && moved.contains(&target) {
            words[at + 3] = 1;
        }
    }
}

fn main() {
    let root = Path::new(env!("CARGO_MANIFEST_DIR")).join("../..");
    let out = PathBuf::from(std::env::var_os("OUT_DIR").expect("cargo sets OUT_DIR"));
    let prebuilt = Path::new(env!("CARGO_MANIFEST_DIR")).join("prebuilt");
    for var in [
        "LARP_DXC_SPIRV",
        "DXC",
        "VULKAN_SDK",
        "LARP_SPIRV_PREBUILT",
        "PATH",
    ] {
        println!("cargo:rerun-if-env-changed={var}");
    }
    println!("cargo:rerun-if-changed=prebuilt");
    for dir in ["crates/larp-gpu/shaders", "crates/larp-gpu/src/nis"] {
        println!("cargo:rerun-if-changed={}", root.join(dir).display());
    }
    println!(
        "cargo:rerun-if-changed={}",
        root.join("crates/larp-gpu/src/mvfg.hlsl").display()
    );

    let jobs = jobs();
    let write_prebuilt = std::env::var("LARP_SPIRV_PREBUILT").as_deref() == Ok("write");
    match find_dxc() {
        Some(dxc) => {
            for j in &jobs {
                let to = out.join(format!("{}.spv", j.name));
                let mut cmd = Command::new(&dxc);
                // The pixel stage's user data (`b0`) at binding 1 of set 0, as
                // `larp_shader::emit::PIXEL_USER_DATA_BINDING` has it for translated programs.
                let pixel = j.profile.starts_with("ps_");
                let mut flags: Vec<&str> = FLAGS.to_vec();
                // And its other registers `larp_vk::PIXEL_SHIFT` (1024) further on, as the
                // translator's (`larp_shader::emit::PIXEL_SHIFT`).
                if pixel {
                    for (flag, shift) in [
                        ("-fvk-b-shift", "1"),
                        ("-fvk-t-shift", "1280"),
                        ("-fvk-u-shift", "1536"),
                        ("-fvk-s-shift", "1792"),
                    ] {
                        let at = flags
                            .iter()
                            .position(|f| *f == flag)
                            .expect("in FLAGS");
                        flags[at + 1] = shift;
                    }
                }
                cmd.args(&flags).args(["-E", j.entry, "-T", j.profile]);
                for d in &j.defines {
                    cmd.args(["-D", d]);
                }
                cmd.arg(root.join(j.source)).arg("-Fo").arg(&to);
                let run = cmd
                    .output()
                    .unwrap_or_else(|e| panic!("{}: {e}", dxc.display()));
                if !run.status.success() {
                    panic!(
                        "{} ({}): dxc failed:\n{}{}",
                        j.name,
                        j.source,
                        String::from_utf8_lossy(&run.stdout),
                        String::from_utf8_lossy(&run.stderr)
                    );
                }
                let bytes = std::fs::read(&to).expect("dxc wrote it");
                let mut words: Vec<u32> = bytes
                    .chunks_exact(4)
                    .map(|w| u32::from_le_bytes(w.try_into().unwrap()))
                    .collect();
                root_views_to_set1(&mut words);
                let bytes: Vec<u8> = words.iter().flat_map(|w| w.to_le_bytes()).collect();
                std::fs::write(&to, &bytes).expect("OUT_DIR is writable");
                if write_prebuilt {
                    std::fs::write(prebuilt.join(format!("{}.spv", j.name)), &bytes)
                        .expect("prebuilt/ is writable");
                }
            }
        }
        None => {
            println!(
                "cargo:warning=no dxc with SPIR-V code generation (LARP_DXC_SPIRV, DXC, VULKAN_SDK, \
                 PATH): the layer's SPIR-V is the prebuilt copy in crates/larp-spirv/prebuilt"
            );
            for j in &jobs {
                let name = format!("{}.spv", j.name);
                std::fs::copy(prebuilt.join(&name), out.join(&name)).unwrap_or_else(|e| {
                    panic!("prebuilt/{name}: {e}; build once with a dxc that writes SPIR-V")
                });
            }
        }
    }

    // The table the crate serves the modules from.
    let mut table = String::from("pub static MODULES: &[(&str, &Aligned<[u8]>)] = &[\n");
    for j in &jobs {
        table.push_str(&format!(
            "    ({name:?}, &Aligned {{ _words: [], bytes: *include_bytes!(concat!(env!(\"OUT_DIR\"), \"/{name}.spv\")) }}),\n",
            name = j.name
        ));
    }
    table.push_str("];\n");
    std::fs::write(out.join("modules.rs"), table).expect("OUT_DIR is writable");
}
