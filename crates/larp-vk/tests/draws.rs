//! Graphics pipelines drawn into render targets and read back: the orientation D3D12's clip
//! space keeps on Vulkan, winding and culling, depth and stencil, vertex input from several
//! slots with instancing, strips cut by the all-ones index, blending, and mesh programs.
//!
//! The programs are HLSL in `shaders/`, compiled to SPIR-V with DXC:
//! `dxc -spirv -fspv-target-env=vulkan1.3 -T <vs_6_0|ps_6_0|ms_6_5> -E main X.hlsl -Fo X.spv`.

mod common;

use std::sync::Arc;
use std::time::Duration;

use larp_vk::{
    Barrier, Blend, Buffer, DepthStencil, DescriptorHeaps, Device, Fence, Footprint, GraphicsDesc,
    HeapKind, Image, ImageDesc, ImageView, List, Pipeline, QueueKind, RootLayout, RootShape,
    ShaderCode, State, StencilFace, TargetBlend, VertexInput, ViewUse, Viewport, format, vk,
};

const SIZE: u32 = 8;

fn words(bytes: &[u8]) -> Vec<u32> {
    assert_eq!(bytes.len() % 4, 0);
    bytes
        .chunks_exact(4)
        .map(|w| u32::from_le_bytes(w.try_into().unwrap()))
        .collect()
}

fn code(bytes: &'static [u8]) -> ShaderCode<'static> {
    // (the SPIR-V is copied to words: `include_bytes!` keeps no alignment)
    let words: &'static [u32] = Box::leak(words(bytes).into_boxed_slice());
    ShaderCode {
        spirv: words,
        wave_size: None,
    }
}

fn triangle_vs() -> ShaderCode<'static> {
    code(include_bytes!("shaders/triangle.vs.spv"))
}
fn color_ps() -> ShaderCode<'static> {
    code(include_bytes!("shaders/color.ps.spv"))
}

/// An upload buffer holding `bytes`.
fn upload(d: &Arc<Device>, bytes: &[u8]) -> Buffer {
    let b = Buffer::committed(d, HeapKind::Upload, (bytes.len() as u64).max(256)).unwrap();
    // SAFETY: the buffer is new; no queue has it yet.
    let m = unsafe { b.mapped() }.unwrap();
    m.fill(0);
    m[..bytes.len()].copy_from_slice(bytes);
    b
}

/// The user data rows of each draw (`color`, `depth`), 256 bytes apart in one ring.
fn ring(d: &Arc<Device>, draws: &[([f32; 4], f32)]) -> Buffer {
    let mut bytes = vec![0u8; 256 * draws.len()];
    for (i, (color, depth)) in draws.iter().enumerate() {
        let at = &mut bytes[256 * i..];
        for (k, f) in color.iter().chain([depth]).enumerate() {
            at[k * 4..k * 4 + 4].copy_from_slice(&f.to_le_bytes());
        }
    }
    upload(d, &bytes)
}

fn image(d: &Arc<Device>, format: vk::Format, depth: bool) -> Image {
    Image::committed(
        d,
        ImageDesc {
            dim: vk::ImageType::TYPE_2D,
            format,
            width: SIZE,
            height: SIZE,
            depth_or_layers: 1,
            mips: 1,
            samples: vk::SampleCountFlags::TYPE_1,
            render_target: !depth,
            depth_stencil: depth,
            unordered_access: false,
            shader_resource: true,
        },
    )
    .unwrap()
}

/// Everything a test draws with.
struct Setup {
    d: Arc<Device>,
    heaps: DescriptorHeaps,
    root: Arc<RootLayout>,
    target: Image,
    rtv: ImageView,
    readback: Buffer,
    list: List,
}

fn setup() -> Option<Setup> {
    let d = common::device()?;
    let heaps = DescriptorHeaps::new(&d, 64, 16).unwrap();
    let shape = RootShape {
        user_data_bytes: 32,
        ..Default::default()
    };
    let root = Arc::new(RootLayout::new(&d, &heaps, shape).unwrap());
    let rgba8 = format::resource(28).unwrap();
    let target = image(&d, rgba8, false);
    let rtv = ImageView::whole(&target, 0, ViewUse::Target).unwrap();
    let readback = Buffer::committed(&d, HeapKind::Readback, u64::from(SIZE * SIZE * 4)).unwrap();
    let mut list = List::new(&d, QueueKind::Graphics).unwrap();
    list.begin().unwrap();
    list.barrier(&[Barrier::Image {
        image: &target,
        before: State::Undefined,
        after: State::RenderTarget,
        mips: None,
        layers: None,
    }]);
    list.clear_target(
        &rtv,
        vk::ClearColorValue {
            float32: [0.0, 0.0, 1.0, 1.0],
        },
        &[],
    );
    Some(Setup {
        d,
        heaps,
        root,
        target,
        rtv,
        readback,
        list,
    })
}

impl Setup {
    /// Ends the list, runs it, and gives the target's texels as `0xAABBGGRR`, by row.
    fn finish(mut self) -> (Arc<Device>, Vec<u32>) {
        let list = &mut self.list;
        list.barrier(&[Barrier::Image {
            image: &self.target,
            before: State::RenderTarget,
            after: State::CopySource,
            mips: None,
            layers: None,
        }]);
        list.copy_image_to_buffer(
            &self.readback,
            Footprint {
                offset: 0,
                row_pitch: SIZE * 4,
                width: SIZE,
                height: SIZE,
                depth: 1,
            },
            &self.target,
            (0, 0, vk::ImageAspectFlags::COLOR),
            vk::Offset3D::default(),
        )
        .unwrap();
        list.end().unwrap();
        let done = Fence::new(&self.d, 0).unwrap();
        self.d
            .queue(QueueKind::Graphics)
            .submit(&self.d, &[list.raw], &[], &[(&done, 1)])
            .unwrap();
        assert!(done.wait(1, Some(Duration::from_secs(30))).unwrap());
        // SAFETY: the copy is done and nothing else maps the buffer.
        let texels = words(unsafe { self.readback.mapped() }.unwrap());
        (self.d.clone(), texels)
    }

    fn whole_viewport(&mut self) {
        self.list.set_viewports(&[Viewport {
            width: SIZE as f32,
            height: SIZE as f32,
            max_depth: 1.0,
            ..Default::default()
        }]);
        self.list.set_scissors(&[vk::Rect2D {
            offset: vk::Offset2D::default(),
            extent: vk::Extent2D {
                width: SIZE,
                height: SIZE,
            },
        }]);
    }
}

const RED: u32 = 0xFF00_00FF;
const BLUE: u32 = 0xFFFF_0000;
const GREEN: u32 = 0xFF00_FF00;
const YELLOW: u32 = 0xFF00_FFFF;

fn at(texels: &[u32], x: u32, y: u32) -> u32 {
    texels[(y * SIZE + x) as usize]
}

/// Prints the target as letters, for a failing test's message.
fn picture(texels: &[u32]) -> String {
    let mut s = String::new();
    for row in texels.chunks(SIZE as usize) {
        for &t in row {
            s.push(match t {
                RED => 'R',
                BLUE => '.',
                GREEN => 'G',
                YELLOW => 'Y',
                _ => '?',
            });
        }
        s.push('\n');
    }
    s
}

#[test]
fn a_triangle_lands_where_d3d12_puts_it_and_faces_front() {
    let Some(mut s) = setup() else { return };
    let rgba8 = s.target.desc.format;
    let pipeline = Pipeline::graphics(
        &s.d,
        &s.root,
        &GraphicsDesc {
            vertex: Some(triangle_vs()),
            pixel: Some(color_ps()),
            targets: &[rgba8],
            // culls back faces, as D3D12's default: a triangle clockwise on the screen is front
            ..Default::default()
        },
    )
    .unwrap();
    let user = ring(&s.d, &[([1.0, 0.0, 0.0, 1.0], 0.5)]);
    s.list.set_targets(&[Some(&s.rtv)], None);
    s.whole_viewport();
    s.list.bind(&pipeline, &s.heaps);
    s.list.set_root(&user, 0, &[], &[], &[]).unwrap();
    s.list.draw(3, 1, 0, 0);
    let (d, texels) = s.finish();
    let pic = picture(&texels);
    // y is down from the top in D3D12's viewport, up in its clip space: the top-left half
    assert_eq!(at(&texels, 0, 0), RED, "\n{pic}");
    assert_eq!(at(&texels, 6, 0), RED, "\n{pic}");
    assert_eq!(at(&texels, 0, 6), RED, "\n{pic}");
    assert_eq!(at(&texels, 7, 7), BLUE, "\n{pic}");
    assert_eq!(at(&texels, 6, 6), BLUE, "\n{pic}");
    assert_eq!(texels.iter().filter(|&&t| t == RED).count(), 28, "\n{pic}");
    common::no_validation_errors(&d);
}

#[test]
fn depth_and_stencil_tests_keep_what_is_nearer_and_marked() {
    let Some(mut s) = setup() else { return };
    let rgba8 = s.target.desc.format;
    let ds_format = format::depth(&s.d, 45).unwrap();
    let ds = image(&s.d, ds_format, true);
    let dsv = ImageView::whole(&ds, 0, ViewUse::Depth).unwrap();
    s.list.barrier(&[Barrier::Image {
        image: &ds,
        before: State::Undefined,
        after: State::DepthWrite,
        mips: None,
        layers: None,
    }]);
    s.list.clear_depth(&dsv, Some(1.0), Some(0), &[]);
    let replace = StencilFace {
        pass: vk::StencilOp::REPLACE,
        ..Default::default()
    };
    let equal = StencilFace {
        compare: vk::CompareOp::EQUAL,
        ..Default::default()
    };
    let targets = [rgba8];
    let desc = |stencil: StencilFace| GraphicsDesc {
        vertex: Some(triangle_vs()),
        pixel: Some(color_ps()),
        targets: &targets,
        depth_format: ds_format,
        depth_stencil: DepthStencil {
            stencil_test: true,
            front: stencil,
            back: stencil,
            ..Default::default()
        },
        ..Default::default()
    };
    let marks = Pipeline::graphics(&s.d, &s.root, &desc(replace)).unwrap();
    let marked_only = Pipeline::graphics(&s.d, &s.root, &desc(equal)).unwrap();
    let user = ring(
        &s.d,
        &[
            ([1.0, 0.0, 0.0, 1.0], 0.25),
            ([0.0, 1.0, 0.0, 1.0], 0.5),
            ([1.0, 1.0, 1.0, 1.0], 0.1),
            ([1.0, 1.0, 0.0, 1.0], 0.1),
        ],
    );
    let l = &mut s.list;
    l.set_targets(&[Some(&s.rtv)], Some((&dsv, false)));
    s.whole_viewport();
    let l = &mut s.list;
    // red at 0.25, marking the stencil 1
    l.bind(&marks, &s.heaps);
    l.set_stencil_ref(1);
    l.set_root(&user, 0, &[], &[], &[]).unwrap();
    l.draw(3, 1, 0, 0);
    // green at 0.5: behind
    l.set_root(&user, 256, &[], &[], &[]).unwrap();
    l.draw(3, 1, 0, 0);
    // white at 0.1 where the stencil is 0: nowhere it would draw
    l.bind(&marked_only, &s.heaps);
    l.set_stencil_ref(0);
    l.set_root(&user, 512, &[], &[], &[]).unwrap();
    l.draw(3, 1, 0, 0);
    // yellow at 0.1 where it is 1, in the left half's viewport only
    l.set_stencil_ref(1);
    l.set_viewports(&[Viewport {
        width: (SIZE / 2) as f32,
        height: SIZE as f32,
        max_depth: 1.0,
        ..Default::default()
    }]);
    l.set_root(&user, 768, &[], &[], &[]).unwrap();
    l.draw(3, 1, 0, 0);
    let (d, texels) = s.finish();
    let pic = picture(&texels);
    assert_eq!(at(&texels, 0, 0), YELLOW, "\n{pic}");
    assert_eq!(at(&texels, 6, 0), RED, "\n{pic}");
    assert_eq!(at(&texels, 7, 7), BLUE, "\n{pic}");
    assert!(
        !texels.iter().any(|&t| t == GREEN || t == 0xFFFF_FFFF),
        "\n{pic}"
    );
    drop(dsv);
    drop(ds);
    common::no_validation_errors(&d);
}

#[test]
fn vertex_slots_instances_cut_strips_and_blending() {
    let Some(mut s) = setup() else { return };
    let rgba8 = s.target.desc.format;
    // slot 0: a strip over the left half; slot 1, per instance: a color and a shift
    let corners: [[f32; 2]; 4] = [[-1.0, 1.0], [0.0, 1.0], [-1.0, -1.0], [0.0, -1.0]];
    let vertices: Vec<u8> = corners
        .iter()
        .flatten()
        .flat_map(|f| f.to_le_bytes())
        .collect();
    let mut instances = Vec::new();
    for (color, shift) in [([100u8, 0, 0, 255], 0.0f32), ([0, 100, 0, 255], 1.0)] {
        instances.extend_from_slice(&color);
        instances.extend(shift.to_le_bytes());
        instances.extend(0.0f32.to_le_bytes());
    }
    // drawn twice: the second strip after the cut
    let indices: Vec<u8> = [0u16, 1, 2, 3, 0xFFFF, 0, 1, 2, 3]
        .iter()
        .flat_map(|i| i.to_le_bytes())
        .collect();
    let (vb, ib, inst) = (
        upload(&s.d, &vertices),
        upload(&s.d, &indices),
        upload(&s.d, &instances),
    );
    let inputs = [
        VertexInput {
            location: 0,
            slot: 0,
            format: format::resource(16).unwrap(),
            offset: 0,
            per_instance: false,
            step_rate: 0,
        },
        VertexInput {
            location: 1,
            slot: 1,
            format: format::resource(28).unwrap(),
            offset: 0,
            per_instance: true,
            step_rate: 1,
        },
        VertexInput {
            location: 2,
            slot: 1,
            format: format::resource(16).unwrap(),
            offset: 4,
            per_instance: true,
            step_rate: 1,
        },
    ];
    let add = TargetBlend {
        enable: true,
        src: vk::BlendFactor::ONE,
        dst: vk::BlendFactor::ONE,
        src_alpha: vk::BlendFactor::ONE,
        dst_alpha: vk::BlendFactor::ONE,
        ..Default::default()
    };
    let pipeline = Pipeline::graphics(
        &s.d,
        &s.root,
        &GraphicsDesc {
            vertex: Some(code(include_bytes!("shaders/inputs.vs.spv"))),
            pixel: Some(code(include_bytes!("shaders/inputs.ps.spv"))),
            inputs: &inputs,
            strip_cut: true,
            targets: &[rgba8],
            blend: Blend {
                targets: [add; 8],
                ..Default::default()
            },
            depth_stencil: DepthStencil {
                depth_test: false,
                ..Default::default()
            },
            rasterizer: larp_vk::Rasterizer {
                cull: vk::CullModeFlags::NONE,
                ..Default::default()
            },
            ..Default::default()
        },
    )
    .unwrap();
    let user = ring(&s.d, &[([0.0; 4], 0.0)]);
    s.list.set_targets(&[Some(&s.rtv)], None);
    s.whole_viewport();
    let l = &mut s.list;
    l.bind(&pipeline, &s.heaps);
    l.set_root(&user, 0, &[], &[], &[]).unwrap();
    l.set_vertex_buffers(0, &[Some((&vb, 0, vb.size, 8)), Some((&inst, 0, 24, 12))]);
    l.set_index_buffer(Some((&ib, 0, vk::IndexType::UINT16)));
    l.set_topology(vk::PrimitiveTopology::TRIANGLE_STRIP);
    l.draw_indexed(9, 2, 0, 0, 0);
    let (d, texels) = s.finish();
    let pic = picture(&texels);
    for y in 0..SIZE {
        for x in 0..SIZE {
            let want = if x < SIZE / 2 {
                0xFFFF_00C8 // red 200 over the clear's blue
            } else {
                0xFFFF_C800 // green 200
            };
            assert_eq!(
                at(&texels, x, y),
                want,
                "({x}, {y}): {:#x}\n{pic}",
                at(&texels, x, y)
            );
        }
    }
    common::no_validation_errors(&d);
}

#[test]
fn a_mesh_program_draws_as_the_vertex_one_does() {
    let Some(mut s) = setup() else { return };
    if !s.d.caps.mesh_shader {
        eprintln!("skipped: the device has no mesh programs");
        return;
    }
    let rgba8 = s.target.desc.format;
    let pipeline = Pipeline::graphics(
        &s.d,
        &s.root,
        &GraphicsDesc {
            mesh: Some(code(include_bytes!("shaders/triangle.ms.spv"))),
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
    s.list.draw_mesh(1, 1, 1);
    let (d, texels) = s.finish();
    let pic = picture(&texels);
    assert_eq!(at(&texels, 0, 0), RED, "\n{pic}");
    assert_eq!(at(&texels, 7, 7), BLUE, "\n{pic}");
    assert_eq!(texels.iter().filter(|&&t| t == RED).count(), 28, "\n{pic}");
    assert!(!d.pipeline_cache_data().unwrap().is_empty());
    common::no_validation_errors(&d);
}
