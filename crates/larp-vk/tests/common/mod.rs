#![allow(dead_code)]

pub mod target;

use std::sync::Arc;

use larp_vk::{Device, DeviceOptions};

/// The device the tests run on, validated. `None` (the test passes, saying why) only where the
/// system has no Vulkan at all, or `LARP_VK_TESTS=skip`; a device that is there but refused
/// fails the test.
pub fn device() -> Option<Arc<Device>> {
    device_with(DeviceOptions::default())
}

/// [`device`] made with `options` (and validation).
pub fn device_with(options: DeviceOptions) -> Option<Arc<Device>> {
    match Device::new(&DeviceOptions {
        validation: true,
        ..options
    }) {
        Ok(d) => {
            if !d.validating() {
                eprintln!("(no Khronos validation layer: API use is not checked)");
            }
            Some(d)
        }
        Err(e @ larp_vk::Error::Load(_)) => {
            eprintln!("skipped: {e}");
            None
        }
        Err(ref e @ larp_vk::Error::NoDevice(ref refused)) if refused.is_empty() => {
            eprintln!("skipped: {e}");
            None
        }
        Err(e) if std::env::var("LARP_VK_TESTS").as_deref() == Ok("skip") => {
            eprintln!("skipped: {e}");
            None
        }
        Err(e) => panic!("{e}"),
    }
}

/// Fails the test on any validation error so far.
pub fn no_validation_errors(device: &Device) {
    assert_eq!(
        device.validation_errors(),
        0,
        "validation errors (printed above)"
    );
}
