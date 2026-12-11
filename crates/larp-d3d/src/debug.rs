//! D3D12's debug interfaces: the debug layer is Vulkan's validation layer, device-removed data's
//! breadcrumbs are `larp-vk`'s (asked for before the device is made, as on D3D12), and the info
//! queue holds no messages (validation's go to the log).

#![allow(non_snake_case)]

use std::sync::atomic::{AtomicBool, Ordering};

use crate::com::*;
use crate::own::*;
use crate::types::*;

/// The debug layer was enabled before the device was made.
pub(crate) static VALIDATION: AtomicBool = AtomicBool::new(false);
/// Breadcrumbs were asked for before the device was made.
pub(crate) static BREADCRUMBS: AtomicBool = AtomicBool::new(false);

#[derive(Default)]
pub struct Debug {
    common: Common,
}

impl HasCommon for Debug {
    fn common(&self) -> &Common {
        &self.common
    }
}

impl ID3D12Debug {
    pub unsafe fn EnableDebugLayer(&self) {
        VALIDATION.store(true, Ordering::Relaxed);
    }

    pub unsafe fn SetEnableGPUBasedValidation(&self, _enable: bool) {}

    pub unsafe fn SetGPUBasedValidationFlags(&self, _flags: D3D12_GPU_BASED_VALIDATION_FLAGS) {}
}

#[derive(Default)]
pub struct InfoQueue {
    common: Common,
}

impl HasCommon for InfoQueue {
    fn common(&self) -> &Common {
        &self.common
    }
}

impl ID3D12InfoQueue {
    pub unsafe fn GetNumStoredMessages(&self) -> u64 {
        0
    }

    pub unsafe fn GetMessage(
        &self,
        _index: u64,
        _message: Option<*mut D3D12_MESSAGE>,
        _bytes: *mut usize,
    ) -> Result<()> {
        Err(invalid("no messages are stored: validation's are logged"))
    }

    pub unsafe fn ClearStoredMessages(&self) {}
}

/// Device-removed data: its settings (before the device), and what it read when the device was
/// removed (`larp-vk`'s breadcrumbs and device fault report say it in the log instead).
#[derive(Default)]
pub struct Dred {
    common: Common,
}

impl HasCommon for Dred {
    fn common(&self) -> &Common {
        &self.common
    }
}

impl ID3D12DeviceRemovedExtendedDataSettings {
    pub unsafe fn SetAutoBreadcrumbsEnablement(&self, enablement: D3D12_DRED_ENABLEMENT) {
        BREADCRUMBS.store(
            enablement == D3D12_DRED_ENABLEMENT_FORCED_ON,
            Ordering::Relaxed,
        );
    }

    pub unsafe fn SetPageFaultEnablement(&self, _enablement: D3D12_DRED_ENABLEMENT) {}
}

impl ID3D12DeviceRemovedExtendedData {
    pub unsafe fn GetAutoBreadcrumbsOutput(&self) -> Result<D3D12_DRED_AUTO_BREADCRUMBS_OUTPUT> {
        Err(fail("the breadcrumbs are in the log (larp-vk)"))
    }

    pub unsafe fn GetPageFaultAllocationOutput1(&self) -> Result<D3D12_DRED_PAGE_FAULT_OUTPUT1> {
        Err(fail("the device fault report is in the log (larp-vk)"))
    }
}

/// An object no one makes here (protected sessions, DXGI devices): only its type is named.
pub struct Never(std::convert::Infallible);

impl HasCommon for Never {
    fn common(&self) -> &Common {
        match self.0 {}
    }
}

/// `D3D12GetDebugInterface`: the debug layer or device-removed data's settings.
pub unsafe fn D3D12GetDebugInterface<T: Interface>(out: *mut Option<T>) -> Result<()> {
    let made = [
        Object::Debug(ID3D12Debug(Default::default())),
        Object::DredSettings(ID3D12DeviceRemovedExtendedDataSettings(Default::default())),
    ]
    .into_iter()
    .find_map(T::from_object);
    match made {
        Some(o) => {
            // SAFETY: the caller's place.
            unsafe { *out = Some(o) };
            Ok(())
        }
        None => Err(Error::from_hresult(HRESULT(0x8000_4002u32 as i32))),
    }
}
