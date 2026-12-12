//! The host card's maker, for what only NVIDIA's cards have (DLSS frame
//! generation): on another card the frame generator falls back to AMD's FSR
//! (`crate::dlssfg`). Decided once, when the host device is made
//! ([`at_device`]). After larp-dilih 1.2.3's module of the same name
//! (GPL-3.0-or-later), its card's maker alone: the wave-size and
//! shader-compiler choices it also makes are not taken.

use std::sync::atomic::{AtomicU32, Ordering::Relaxed};

use larp_d3d::*;

pub const NVIDIA: u32 = 0x10DE;
pub const AMD: u32 = 0x1002;
pub const INTEL: u32 = 0x8086;

/// The host card's PCI vendor id; 0 until the device is made or where it
/// cannot be asked.
static VENDOR: AtomicU32 = AtomicU32::new(0);

/// The maker's name for vendor id `id`.
pub fn name(id: u32) -> &'static str {
    match id {
        NVIDIA => "NVIDIA",
        AMD => "AMD",
        INTEL => "Intel",
        0x1414 => "Microsoft (software)",
        0 => "unknown",
        _ => "other",
    }
}

/// The host card's PCI vendor id (0: not known).
pub fn vendor() -> u32 {
    VENDOR.load(Relaxed)
}

/// The host device is made: notes its card's maker.
pub(crate) fn at_device(device: &ID3D12Device) {
    // SAFETY: plain factory and adapter queries.
    let desc = unsafe {
        CreateDXGIFactory2::<IDXGIFactory4>(DXGI_CREATE_FACTORY_FLAGS(0))
            .and_then(|f| f.EnumAdapterByLuid::<IDXGIAdapter1>(device.GetAdapterLuid()))
            .and_then(|a| a.GetDesc1())
    };
    match desc {
        Ok(desc) => {
            VENDOR.store(desc.VendorId, Relaxed);
            tracing::info!("host GPU: {} (vendor {:#06x}, device {:#06x})", name(desc.VendorId), desc.VendorId, desc.DeviceId);
        }
        Err(e) => tracing::warn!(error = %e, "host GPU: its maker is not known (NVIDIA's features are tried)"),
    }
}
