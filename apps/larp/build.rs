//! Exports the two data symbols the D3D12 loader reads to pick the Agility
//! SDK's runtime (`src/agility.rs`), and compiles the replacement shaders.
//!
//! The replacement shaders (`shaders/replace/`, its `README.md`) are loaded
//! by the layer from `target/shader-replace/`, compiled. They are compiled
//! here so that no build of the program leaves them out or behind their
//! sources: each `<16 hex>.<stage>.hlsl` into `<16 hex>.<stage>.spv` when
//! that is missing or older than the source or than any include (`*.hlsli`,
//! `*.h` under `shaders/`); and a `.views` or `.interface` file beside a
//! source is copied beside the output. A file that fails, or is misnamed,
//! fails the build.
//!
//! The compiler is a dxc that writes SPIR-V: the one `LARP_DXC_SPIRV` or
//! `DXC` names, else the Vulkan SDK's (`VULKAN_SDK`), else `dxc` on the path
//! (the Windows Kits' dxc writes none). Where there is none the build says
//! so and the translation runs for those programs. The flags and binding
//! rule are `larp-spirv`'s (`docs/vulkan-port.md`): register space n is
//! set n, binding = register + 0/256/512/768 by class, the pixel stage's
//! 1024 further on but its `b0` (binding 1).
//! `191ecaed66eea3b1.compute` is also built `-Od` into `nvidia-od/`, for RTX 50 cards on drivers 616 to 620.
//!
//! The script runs again when anything under `shaders/` changes, and when
//! the output folder does: a compiled file taken out of it (to see a fault
//! go with a replacement) is put back by the next build. A build that
//! wrote into that folder is therefore followed by one more run of the
//! script, which writes nothing.

use std::path::{Path, PathBuf};
use std::process::Command;
use std::time::SystemTime;

fn main() {
    println!("cargo:rerun-if-changed=build.rs");
    if std::env::var("CARGO_CFG_TARGET_ENV").as_deref() == Ok("msvc") {
        println!("cargo:rustc-link-arg-bins=/EXPORT:D3D12SDKVersion,DATA");
        println!("cargo:rustc-link-arg-bins=/EXPORT:D3D12SDKPath,DATA");
    }
    replacements();
}

/// A replacement's stage names and dxc's target profiles.
const STAGES: [(&str, &str); 4] = [("compute", "cs_6_6"), ("pixel", "ps_6_6"), ("vertex", "vs_6_6"), ("mesh", "ms_6_6")];

/// The target profile of a file named `<16 hex>.<stage>` (without its
/// extension); `None` for any other name.
fn profile(name: &str) -> Option<&'static str> {
    let (hash, stage) = name.split_once('.')?;
    if hash.len() != 16 || !hash.bytes().all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b)) {
        return None;
    }
    STAGES.iter().find(|(s, _)| *s == stage).map(|(_, p)| *p)
}

fn modified(path: &Path) -> Option<SystemTime> {
    std::fs::metadata(path).and_then(|m| m.modified()).ok()
}

/// The newest include under `dir`, by modification time.
fn newest_include(dir: &Path, newest: &mut Option<SystemTime>) {
    for entry in std::fs::read_dir(dir).into_iter().flatten().flatten() {
        let path = entry.path();
        if path.is_dir() {
            newest_include(&path, newest);
        } else if matches!(path.extension().and_then(|e| e.to_str()), Some("hlsli" | "h")) {
            *newest = (*newest).max(modified(&path));
        }
    }
}

/// The first dxc among the candidates that writes SPIR-V.
fn dxc() -> Option<PathBuf> {
    let mut candidates: Vec<PathBuf> = Vec::new();
    for var in ["LARP_DXC_SPIRV", "DXC"] {
        if let Some(p) = std::env::var_os(var).filter(|p| !p.is_empty()) {
            candidates.push(p.into());
        }
    }
    if let Some(sdk) = std::env::var_os("VULKAN_SDK") {
        let bin = Path::new(&sdk).join("bin");
        candidates.push(bin.join("dxc.exe"));
        candidates.push(bin.join("dxc"));
    }
    candidates.push("dxc".into());
    candidates.into_iter().find(|dxc| {
        Command::new(dxc).arg("--help").output().is_ok_and(|o| String::from_utf8_lossy(&o.stdout).contains("-spirv"))
    })
}

/// dxc's flags for a module of stage `profile`: SPIR-V for Vulkan 1.3, D3D's buffer layout, the
/// entry `main`, and the binding rule.
fn flags(profile: &str) -> Vec<&'static str> {
    let (b, t, u, s) = if profile.starts_with("ps_") { ("1", "1280", "1536", "1792") } else { ("0", "256", "512", "768") };
    let mut flags = vec![
        "-nologo",
        "-spirv",
        "-fspv-target-env=vulkan1.3",
        "-fvk-use-dx-layout",
        "-fspv-entrypoint-name=main",
        "-HV",
        "2021",
        "-fvk-bind-resource-heap",
        "0",
        "2",
        "-fvk-bind-sampler-heap",
        "0",
        "3",
    ];
    for (flag, shift) in [("-fvk-b-shift", b), ("-fvk-t-shift", t), ("-fvk-u-shift", u), ("-fvk-s-shift", s)] {
        flags.extend([flag, shift, "all"]);
    }
    flags
}

/// One file compiled; written beside the output and renamed, so a reader
/// never sees half a file, and on failure the old output stays.
fn compile(dxc: &Path, from: &Path, to: &Path, profile: &str, opt: &str) -> Result<(), String> {
    let part = to.with_extension("spv.part");
    let run = Command::new(dxc)
        .args(flags(profile))
        .args(["-T", profile, "-E", "main", opt])
        .arg(from)
        .arg("-Fo")
        .arg(&part)
        .output()
        .map_err(|e| format!("dxc ({}) did not start: {e}; name the compiler in DXC", dxc.display()))?;
    if !run.status.success() {
        return Err(format!("{}:\n{}", from.display(), String::from_utf8_lossy(&run.stderr)));
    }
    std::fs::rename(&part, to).map_err(|e| format!("{}: {e}", to.display()))
}

fn replacements() {
    let repo = Path::new(env!("CARGO_MANIFEST_DIR")).join("..").join("..");
    // The replacement shaders are translations of the title's own programs, so their sources are
    // not in the repository: LARP_SHADERS_DIR names the local copy (the folder holding `replace\`).
    // Without one, `shaders` here (its README only) is read.
    println!("cargo:rerun-if-env-changed=LARP_SHADERS_DIR");
    let shaders = std::env::var_os("LARP_SHADERS_DIR")
        .filter(|d| !d.is_empty())
        .map(PathBuf::from)
        .unwrap_or_else(|| repo.join("shaders"));
    let sources = shaders.join("replace");
    let out = repo.join("target").join("shader-replace");
    println!("cargo:rerun-if-changed={}", shaders.display());
    println!("cargo:rerun-if-changed={}", out.display());
    for var in ["LARP_DXC_SPIRV", "DXC", "VULKAN_SDK"] {
        println!("cargo:rerun-if-env-changed={var}");
    }
    // The folder is made even with no sources: the layer starts with it empty, and runs the
    // translation for every program.
    std::fs::create_dir_all(&out).unwrap_or_else(|e| panic!("{}: {e}", out.display()));
    let mut files: Vec<PathBuf> = std::fs::read_dir(&sources)
        .map(|entries| entries.flatten().map(|e| e.path()).collect())
        .unwrap_or_default();
    files.sort();
    if !files.iter().any(|p| p.extension().is_some_and(|e| e == "hlsl")) {
        println!(
            "cargo:warning=no replacement shaders in {}: set LARP_SHADERS_DIR to the folder holding replace\\ (the translation runs for those programs)",
            sources.display()
        );
        return;
    }
    let mut include = None;
    newest_include(&shaders, &mut include);
    let mut compiler: Option<Option<PathBuf>> = None;
    let mut failed: Vec<String> = Vec::new();
    for path in &files {
        let (Some(name), Some(kind)) =
            (path.file_stem().and_then(|s| s.to_str()), path.extension().and_then(|e| e.to_str()))
        else {
            continue;
        };
        if !matches!(kind, "hlsl" | "views" | "interface") {
            continue;
        }
        let Some(profile) = profile(name) else {
            failed.push(format!("{}: not named <16 hex digits>.<compute|pixel|vertex|mesh>.{kind}", path.display()));
            continue;
        };
        let from = modified(path);
        if kind != "hlsl" {
            let to = out.join(format!("{name}.{kind}"));
            if modified(&to) < from
                && let Err(e) = std::fs::copy(path, &to)
            {
                failed.push(format!("{}: {e}", to.display()));
            }
            continue;
        }
        // The tiled cascade shadow program is also built -Od, into nvidia-od\: NVIDIA's compiler runs out of
        // memory on the -O3 build on RTX 50 cards with drivers 616 to 620 (larp-gpu `shader_replace`).
        let mut builds = vec![(out.join(format!("{name}.spv")), "-O3")];
        if name == "191ecaed66eea3b1.compute" {
            let od = out.join("nvidia-od");
            std::fs::create_dir_all(&od).unwrap_or_else(|e| panic!("{}: {e}", od.display()));
            builds.push((od.join(format!("{name}.spv")), "-Od"));
        }
        for (to, opt) in builds {
            if modified(&to).is_some_and(|made| Some(made) >= from && Some(made) >= include) {
                continue;
            }
            let Some(dxc) = compiler.get_or_insert_with(dxc) else {
                println!(
                    "cargo:warning=no dxc that writes SPIR-V (LARP_DXC_SPIRV, DXC, VULKAN_SDK, PATH): the replacement \
                     shaders are not compiled, and the translation runs for those programs"
                );
                return;
            };
            if let Err(e) = compile(dxc, path, &to, profile, opt) {
                failed.push(e);
            }
        }
    }
    assert!(failed.is_empty(), "replacement shaders:\n{}", failed.join("\n"));
}
