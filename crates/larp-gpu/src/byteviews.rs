//! Buffer shader resource views.
//!
//! Microsoft's runtime refused a buffer view ending past a buffer's first
//! 4 GiB, which made a view inside a long host copy need
//! `ID3D12Device15::TryCreateShaderResourceView` by byte offset. On Vulkan
//! a buffer view's offset and range are 64-bit, so the facade's
//! `CreateShaderResourceView` places any view by element: one path.

use larp_d3d::*;

/// The buffer view `desc` (dimension BUFFER) of `buffer` into the slot `at`.
pub(crate) fn srv(
    device: &ID3D12Device,
    buffer: &ID3D12Resource,
    desc: &D3D12_SHADER_RESOURCE_VIEW_DESC,
    _element: u64,
    at: D3D12_CPU_DESCRIPTOR_HANDLE,
) {
    // SAFETY: a live buffer and a slot of a heap of ours.
    unsafe { device.CreateShaderResourceView(buffer, Some(desc), at) };
    crate::shows::wrote(at, Some(buffer), "as a buffer view");
}
