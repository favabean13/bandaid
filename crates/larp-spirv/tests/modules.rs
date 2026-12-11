//! Every module is SPIR-V the device takes: the validation layer checks each one (its
//! instructions, and the capabilities it asks against the features the device has enabled) as
//! the module is made.

use larp_spirv::all;
use larp_vk::{Device, DeviceOptions, vk};

#[test]
fn every_module_is_spirv() {
    let mut names = Vec::new();
    for (name, words) in all() {
        assert_eq!(
            words.first(),
            Some(&0x0723_0203),
            "{name}: SPIR-V's magic number"
        );
        names.push(name);
    }
    assert_eq!(names.len(), 28, "{names:?}");
    assert!(larp_spirv::module("planes.texel").is_some());
    assert!(larp_spirv::module("no such module").is_none());
}

#[test]
fn the_device_takes_every_module() {
    let d = match Device::new(&DeviceOptions {
        validation: true,
        ..Default::default()
    }) {
        Ok(d) => d,
        Err(larp_vk::Error::Load(e)) => {
            eprintln!("skipped: no Vulkan ({e})");
            return;
        }
        Err(e) => panic!("{e}"),
    };
    for (name, words) in all() {
        let info = vk::ShaderModuleCreateInfo::default().code(words);
        let module = unsafe { d.raw.create_shader_module(&info, None) }
            .unwrap_or_else(|e| panic!("{name}: {e}"));
        unsafe { d.raw.destroy_shader_module(module, None) };
        assert_eq!(
            d.validation_errors(),
            0,
            "{name}: validation errors (printed above)"
        );
    }
}
