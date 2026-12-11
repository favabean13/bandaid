//! Every module is SPIR-V the device takes: the validation layer checks each one (its
//! instructions, and the capabilities it asks against the features the device has enabled) as
//! the module is made.

use larp_spirv::all;
use larp_vk::{Device, DeviceOptions, vk};

/// The names of a module's entry points (`OpEntryPoint`).
fn entries(words: &[u32]) -> Vec<String> {
    let mut found = Vec::new();
    let mut at = 5;
    while at < words.len() {
        let (count, op) = ((words[at] >> 16) as usize, words[at] & 0xFFFF);
        if count == 0 {
            break;
        }
        if op == 15 {
            let name: Vec<u8> = words[at + 3..at + count]
                .iter()
                .flat_map(|w| w.to_le_bytes())
                .take_while(|&b| b != 0)
                .collect();
            found.push(String::from_utf8_lossy(&name).into_owned());
        }
        at += count;
    }
    found
}

#[test]
fn every_module_is_spirv() {
    let mut names = Vec::new();
    for (name, words) in all() {
        assert_eq!(
            words.first(),
            Some(&0x0723_0203),
            "{name}: SPIR-V's magic number"
        );
        assert_eq!(
            entries(words),
            ["main"],
            "{name}: one entry, named as pipelines ask"
        );
        names.push(name);
    }
    assert_eq!(names.len(), 30, "{names:?}");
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
