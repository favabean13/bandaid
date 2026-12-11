//! Immediate writes and debug markers: values written in command order, read back; labelled
//! regions around draws, nested, left open at the list's end and ended once too often, all
//! accepted by validation.

mod common;

use larp_vk::{Barrier, Buffer, GraphicsDesc, HeapKind, Pipeline, State};

use common::target::*;

#[test]
fn immediate_writes_land_in_command_order() {
    let Some(mut s) = setup() else { return };
    let buffer = Buffer::committed(&s.d, HeapKind::Default, 64).unwrap();
    s.d.set_name(buffer.raw, "immediate writes");
    let readback = Buffer::committed(&s.d, HeapKind::Readback, 64).unwrap();
    let list = &mut s.list;
    list.fill(&buffer, 0, 64, 0xEEEE_EEEE);
    list.barrier(&[Barrier::Buffer {
        buffer: &buffer,
        before: State::CopyDest,
        after: State::CopyDest,
    }]);
    list.write_immediate(&[(&buffer, 0, 1), (&buffer, 8, 2), (&buffer, 0, 3)])
        .unwrap();
    list.write_immediate(&[(&buffer, 60, 0xABCD_0123)]).unwrap();
    assert!(list.write_immediate(&[(&buffer, 2, 0)]).is_err());
    assert!(list.write_immediate(&[(&buffer, 64, 0)]).is_err());
    list.barrier(&[Barrier::Buffer {
        buffer: &buffer,
        before: State::CopyDest,
        after: State::CopySource,
    }]);
    list.copy_buffer(&readback, 0, &buffer, 0, 64);
    let (d, _) = s.finish();
    // SAFETY: the list has run.
    let w = words(unsafe { readback.mapped() }.unwrap());
    assert_eq!(w[0], 3, "the later write to the same place wins");
    assert_eq!(w[1], 0xEEEE_EEEE);
    assert_eq!(w[2], 2);
    assert_eq!(w[15], 0xABCD_0123);
    common::no_validation_errors(&d);
}

#[test]
fn markers_and_regions_wrap_draws_in_any_balance() {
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
    s.d.set_name(pipeline.raw, "the triangle's pipeline");
    s.d.set_name(s.target.raw, "target\0with a nul");
    let user = ring(&s.d, &[([1.0, 0.0, 0.0, 1.0], 0.5)]);
    s.list.set_targets(&[Some(&s.rtv)], None);
    s.whole_viewport();
    let list = &mut s.list;
    list.end_event();
    list.begin_event("frame");
    list.marker("before the draw");
    list.bind(&pipeline, &s.heaps);
    list.set_root(&user, 0, &[], &[], &[]).unwrap();
    list.begin_event("triangle");
    list.draw(3, 1, 0, 0);
    list.end_event();
    list.marker("between draws");
    list.draw(3, 1, 0, 0);
    list.begin_event("left open");
    list.draw(3, 1, 0, 0);
    let (d, texels) = s.finish();
    assert_eq!(texels.iter().filter(|&&t| t == RED).count(), 28);
    eprintln!("debug labels: {}", d.caps.debug_labels);
    if d.validating() {
        assert!(
            d.caps.debug_labels,
            "the validation layer brings VK_EXT_debug_utils"
        );
    }
    common::no_validation_errors(&d);
}
