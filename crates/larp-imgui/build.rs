//! Builds Dear ImGui 1.93.1 (ocornut, MIT; LICENSE.txt beside its sources) from `third-party/imgui-1.93.1` of this
//! workspace (or `LARP_IMGUI_SRC`): its core, its DX12 renderer, and the layer's own parts in `cpp/` (the
//! DirectWrite font loader, the menu, the bridge to Rust).

use std::path::{Path, PathBuf};

fn main() {
    let root = std::env::var_os("LARP_IMGUI_SRC").map(PathBuf::from).unwrap_or_else(|| {
        Path::new(env!("CARGO_MANIFEST_DIR")).join("..").join("..").join("third-party").join("imgui-1.93.1")
    });
    let own = Path::new(env!("CARGO_MANIFEST_DIR")).join("cpp");
    println!("cargo:rerun-if-env-changed=LARP_IMGUI_SRC");
    println!("cargo:rerun-if-changed={}", root.display());
    println!("cargo:rerun-if-changed={}", own.display());
    if !root.join("imgui.h").exists() {
        panic!("Dear ImGui: no sources at {} (set LARP_IMGUI_SRC)", root.display());
    }
    let mut build = cc::Build::new();
    build
        .cpp(true)
        .std("c++17")
        .include(&root)
        .include(&own)
        .define("IMGUI_USER_CONFIG", "\"larp_imconfig.h\"")
        .define("WIN32_LEAN_AND_MEAN", None)
        .define("NOMINMAX", None)
        .files([
            root.join("imgui.cpp"),
            root.join("imgui_draw.cpp"),
            root.join("imgui_tables.cpp"),
            root.join("imgui_widgets.cpp"),
            root.join("backends").join("imgui_impl_dx12.cpp"),
            own.join("dwrite_loader.cpp"),
            own.join("menu.cpp"),
            own.join("bridge.cpp"),
            own.join("draw_data.cpp"),
        ])
        .warnings(false)
        .opt_level(2);
    if std::env::var("PROFILE").is_ok_and(|p| p == "debug") {
        build.define("LARP_IMGUI_ASSERTS", None);
    }
    build.compile("larp_imgui");
    for lib in ["d3d12", "dxgi", "dwrite", "d3dcompiler"] {
        println!("cargo:rustc-link-lib={lib}");
    }
}
