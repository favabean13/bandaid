//! What the vendors' libraries (NGX, AMD's FidelityFX API) are given on Vulkan: the device's
//! handles, the extensions and queues they ask for, a list to record into, and resources as
//! they name them. The libraries are not on the test systems: a stand-in records what one
//! would.

mod common;

use std::ffi::CString;

use larp_vk::sdk::{ffx, ngx};
use larp_vk::{
    DeviceOptions, GraphicsDesc, Image, ImageDesc, ImageView, Pipeline, QueueKind, SpareQueues,
    State, ViewUse, format, vk,
};

use common::target::*;

#[test]
fn a_library_records_into_the_list_and_the_list_draws_after_it() {
    let Some(mut s) = setup() else { return };
    let rgba8 = s.target.desc.format;
    let pipeline = Pipeline::graphics(
        &s.d,
        &s.root,
        &GraphicsDesc {
            vertex: Some(triangle_vs()),
            pixel: Some(color_ps()),
            targets: &[rgba8],
            ..Default::default()
        },
    )
    .unwrap();
    let user = ring(&s.d, &[([1.0, 0.0, 0.0, 1.0], 0.5)]);
    s.list.set_targets(&[Some(&s.rtv)], None);
    s.whole_viewport();
    s.list.bind(&pipeline, &s.heaps);
    s.list.set_root(&user, 0, &[], &[], &[]).unwrap();
    // The library takes the target in its own layout, clears it green, and leaves a scissor
    // and a viewport of its own set.
    s.list
        .hand_over(&s.target, State::RenderTarget, vk::ImageLayout::GENERAL);
    let d = s.d.clone();
    let target = s.target.raw;
    let recorded = s.list.record_external("library", |cb| {
        let range = [vk::ImageSubresourceRange {
            aspect_mask: vk::ImageAspectFlags::COLOR,
            base_mip_level: 0,
            level_count: 1,
            base_array_layer: 0,
            layer_count: 1,
        }];
        let green = vk::ClearColorValue {
            float32: [0.0, 1.0, 0.0, 1.0],
        };
        unsafe {
            d.raw
                .cmd_clear_color_image(cb, target, vk::ImageLayout::GENERAL, &green, &range);
            d.raw.cmd_set_scissor_with_count(
                cb,
                &[vk::Rect2D {
                    offset: vk::Offset2D { x: 7, y: 7 },
                    extent: vk::Extent2D {
                        width: 1,
                        height: 1,
                    },
                }],
            );
            d.raw.cmd_set_viewport_with_count(
                cb,
                &[vk::Viewport {
                    x: 0.0,
                    y: 0.0,
                    width: 1.0,
                    height: 1.0,
                    min_depth: 0.0,
                    max_depth: 1.0,
                }],
            );
        }
        7
    });
    assert_eq!(recorded, 7);
    s.list
        .take_back(&s.target, vk::ImageLayout::GENERAL, State::RenderTarget);
    // Its state is its own: no pipeline is bound after it.
    assert!(s.list.set_root(&user, 0, &[], &[], &[]).is_err());
    s.list.bind(&pipeline, &s.heaps);
    s.list.set_root(&user, 0, &[], &[], &[]).unwrap();
    s.list.draw(3, 1, 0, 0);
    let (d, texels) = s.finish();
    let pic = picture(&texels);
    // The list's own viewport and scissors again: the whole top-left half is red.
    assert_eq!(at(&texels, 0, 0), RED, "\n{pic}");
    assert_eq!(at(&texels, 6, 0), RED, "\n{pic}");
    assert_eq!(at(&texels, 0, 6), RED, "\n{pic}");
    assert_eq!(texels.iter().filter(|&&t| t == RED).count(), 28, "\n{pic}");
    // The library's clear under it.
    assert_eq!(at(&texels, 7, 7), 0xFF00_FF00, "\n{pic}");
    assert_eq!(texels.iter().filter(|&&t| t == BLUE).count(), 0, "\n{pic}");
    common::no_validation_errors(&d);
}

#[test]
fn the_handles_reach_the_device_the_crate_made() {
    let Some(d) = common::device() else { return };
    let h = d.handles();
    let gipa = h.get_instance_proc_addr;
    let props: vk::PFN_vkGetPhysicalDeviceProperties = unsafe {
        std::mem::transmute(gipa(h.instance, c"vkGetPhysicalDeviceProperties".as_ptr()).unwrap())
    };
    let mut p = vk::PhysicalDeviceProperties::default();
    unsafe { props(h.physical, &mut p) };
    assert_eq!(p.device_name_as_c_str(), d.props.device_name_as_c_str());
    let gdpa = h.get_device_proc_addr;
    assert!(unsafe { gdpa(h.device, c"vkCmdDispatch".as_ptr()) }.is_some());
    assert!(unsafe { gdpa(h.device, c"vkNotAFunction".as_ptr()) }.is_none());
    // The backend description AMD's runtime is given.
    let backend = ffx::BackendVk::new(&h);
    assert_eq!(backend.header.kind, ffx::CREATE_BACKEND_VK);
    assert_eq!(backend.device, h.device);
    common::no_validation_errors(&d);
}

#[test]
fn extensions_asked_for_are_enabled_where_there_and_spare_queues_are_queues_of_their_own() {
    let Some(probe) = common::device() else {
        return;
    };
    // One extension of each the system has and the crate does not enable, and one it has not.
    let instance_has: Vec<CString> =
        unsafe { probe.entry.enumerate_instance_extension_properties(None) }
            .unwrap()
            .iter()
            .map(|e| e.extension_name_as_c_str().unwrap().to_owned())
            .collect();
    let device_has: Vec<CString> = unsafe {
        probe
            .instance
            .enumerate_device_extension_properties(probe.physical)
    }
    .unwrap()
    .iter()
    .map(|e| e.extension_name_as_c_str().unwrap().to_owned())
    .collect();
    let pick = |has: &[CString], enabled: &[CString], from: &[&str]| {
        from.iter()
            .map(|n| CString::new(*n).unwrap())
            .find(|n| has.contains(n) && !enabled.contains(n))
    };
    let instance_ext = pick(
        &instance_has,
        probe.instance_extensions(),
        &[
            // (none of them needs another)
            "VK_KHR_surface",
            "VK_EXT_debug_report",
            "VK_KHR_portability_enumeration",
        ],
    );
    let device_ext = pick(
        &device_has,
        probe.device_extensions(),
        &[
            "VK_EXT_memory_budget",
            "VK_KHR_shader_clock",
            "VK_EXT_memory_priority",
        ],
    );
    let missing = CString::new("VK_LARP_not_an_extension").unwrap();
    let asked = SpareQueues {
        graphics: 1,
        compute: 1,
    };
    drop(probe);
    let Some(d) = common::device_with(DeviceOptions {
        extra_instance_extensions: instance_ext
            .iter()
            .cloned()
            .chain([missing.clone()])
            .collect(),
        extra_device_extensions: device_ext
            .iter()
            .cloned()
            .chain([missing.clone()])
            .collect(),
        spare_queues: asked,
        ..Default::default()
    }) else {
        return;
    };
    if let Some(e) = &instance_ext {
        assert!(d.instance_extensions().contains(e), "{e:?}");
    }
    if let Some(e) = &device_ext {
        assert!(d.device_extensions().contains(e), "{e:?}");
    }
    assert!(!d.instance_extensions().contains(&missing));
    assert!(!d.device_extensions().contains(&missing));
    eprintln!("enabled beside the crate's own: {instance_ext:?}, {device_ext:?}");
    let families = unsafe {
        d.instance
            .get_physical_device_queue_family_properties(d.physical)
    };
    let mut taken: Vec<(u32, u32)> = [QueueKind::Graphics, QueueKind::Compute, QueueKind::Transfer]
        .iter()
        .map(|&k| (d.queue(k).family, d.queue(k).index))
        .collect();
    taken.dedup();
    for kind in [QueueKind::Graphics, QueueKind::Compute] {
        let spare = d.spare(kind);
        assert!(spare.len() <= 1);
        for q in spare {
            assert!(q.index < families[q.family as usize].queue_count);
            assert!(!taken.contains(&(q.family, q.index)), "{kind:?}");
            taken.push((q.family, q.index));
            // A library submits to it under its lock.
            let _held = q.hold();
            unsafe { d.raw.queue_wait_idle(q.raw) }.unwrap();
        }
        eprintln!("{kind:?}: {} spare", spare.len());
    }
    common::no_validation_errors(&d);
}

#[test]
fn resources_are_described_as_the_libraries_name_them() {
    let Some(d) = common::device() else { return };
    let desc = |format, depth: bool, layers| ImageDesc {
        dim: vk::ImageType::TYPE_2D,
        format,
        width: 64,
        height: 32,
        depth_or_layers: layers,
        mips: 1,
        samples: vk::SampleCountFlags::TYPE_1,
        render_target: false,
        depth_stencil: depth,
        unordered_access: !depth,
        shader_resource: true,
    };
    // An output DLSS or FSR writes: RGBA16F, unordered access.
    let rgba16f = format::resource(10).unwrap();
    let output = Image::committed(&d, desc(rgba16f, false, 1)).unwrap();
    let r = ffx::image(&output, ffx::STATE_UNORDERED_ACCESS);
    assert_eq!(r.resource as u64, vk::Handle::as_raw(output.raw));
    assert_eq!(
        r.description,
        ffx::ResourceDescription {
            kind: 2,
            format: 4,
            width: 64,
            height: 32,
            depth: 1,
            mip_count: 1,
            flags: 0,
            usage: ffx::USAGE_UAV,
        }
    );
    assert_eq!(r.state, ffx::STATE_UNORDERED_ACCESS);
    assert_eq!(
        ffx::state(State::ShaderResource, &output),
        Some(ffx::STATE_PIXEL_COMPUTE_READ)
    );
    // Depth: read in a layout the runtime has no state for.
    let d32 = format::depth(&d, 40).unwrap();
    let depth = Image::committed(&d, desc(d32, true, 1)).unwrap();
    let r = ffx::image(&depth, ffx::STATE_COMMON);
    assert_eq!(r.description.format, 28);
    assert_eq!(r.description.usage, ffx::USAGE_DEPTH_TARGET);
    assert_eq!(ffx::state(State::ShaderResource, &depth), None);
    assert_eq!(ffx::state(State::Common, &depth), Some(ffx::STATE_COMMON));
    // An array: viewed as one.
    let array = Image::committed(&d, desc(rgba16f, false, 4)).unwrap();
    let r = ffx::image(&array, ffx::STATE_COMPUTE_READ);
    assert_eq!(r.description.depth, 4);
    assert_eq!(r.description.usage, ffx::USAGE_UAV | ffx::USAGE_ARRAY_VIEW);
    // NGX: views, the output's a storage one.
    let out_view = ImageView::whole(&output, 0, ViewUse::Storage).unwrap();
    let r = ngx::Resource::image(&out_view, true);
    assert_eq!(r.kind, ngx::KIND_IMAGE_VIEW);
    assert!(r.read_write);
    let info = unsafe { r.info.image };
    assert_eq!(info.view, out_view.raw);
    assert_eq!(info.image, output.raw);
    assert_eq!(info.format, rgba16f);
    assert_eq!((info.width, info.height), (64, 32));
    assert_eq!(info.range.aspect_mask, vk::ImageAspectFlags::COLOR);
    assert_eq!((info.range.level_count, info.range.layer_count), (1, 1));
    let depth_view = ImageView::whole(&depth, 0, ViewUse::Sampled).unwrap();
    let info = unsafe { ngx::Resource::image(&depth_view, false).info.image };
    assert_eq!(info.range.aspect_mask, vk::ImageAspectFlags::DEPTH);
    common::no_validation_errors(&d);
}
