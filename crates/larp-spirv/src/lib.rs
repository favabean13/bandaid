//! The layer's own programs as SPIR-V, compiled when the crate is built (`build.rs` says how and
//! with which bindings): what `D3DCompile` builds from the same HLSL at run time on the D3D12
//! host.
//!
//! The modules, by name:
//! - `plane_corners`, `plane_steps`, `plane_floats`: the depth planes drawn from their twins;
//! - `card_compare`, `card_fetch`: the compare of copies in the card's memory;
//! - `indirect_clamp`: the indirect-argument clamp;
//! - `planes.corner`, `planes.texel`, `planes.composite`: the presented planes;
//! - `postfx.vs`, `postfx.ps`: the post effects' composite;
//! - `rr_decode`: the ray-reconstruction decode;
//! - `rt_decode`, `rt_positions`, `rt_instances`, `rt_triangles`, `rt_copy`: the ray tracing
//!   structures' inputs;
//! - `mvfg.pass0` to `mvfg.pass7`: the frame generator's passes;
//! - `nis.sdr`, `nis.hdr`: NVIDIA Image Scaling's sharpening.

/// Bytes aligned for reading as words.
#[repr(C)]
pub struct Aligned<B: ?Sized> {
    _words: [u32; 0],
    bytes: B,
}

include!(concat!(env!("OUT_DIR"), "/modules.rs"));

/// The module `name` as SPIR-V words.
pub fn module(name: &str) -> Option<&'static [u32]> {
    MODULES.iter().find(|m| m.0 == name).map(|m| words(m.1))
}

/// Every module, with its name.
pub fn all() -> impl Iterator<Item = (&'static str, &'static [u32])> {
    MODULES.iter().map(|m| (m.0, words(m.1)))
}

fn words(a: &'static Aligned<[u8]>) -> &'static [u32] {
    assert!(a.bytes.len().is_multiple_of(4) && cfg!(target_endian = "little"));
    // SAFETY: the bytes are aligned for u32 (the zero-length array) and a whole number of words.
    unsafe { std::slice::from_raw_parts(a.bytes.as_ptr().cast(), a.bytes.len() / 4) }
}
