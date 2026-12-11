//! The menu's renderer: ImGui's draw lists drawn into a target with their textures (coverage and
//! color), clip rectangles, texture updates between frames, destroyed textures, and a display
//! whose origin is not 0.

mod common;

use common::target::*;
use larp_vk::{Ui, UiCommand, UiFormat, UiFrame, UiList, UiVertex};

/// A quad from `(x0, y0)` to `(x1, y1)` in one color.
fn quad(x0: f32, y0: f32, x1: f32, y1: f32, color: u32) -> ([UiVertex; 4], [u16; 6]) {
    let v = |x, y, u, w| UiVertex {
        pos: [x, y],
        uv: [u, w],
        color,
    };
    (
        [
            v(x0, y0, 0.0, 0.0),
            v(x1, y0, 1.0, 0.0),
            v(x1, y1, 1.0, 1.0),
            v(x0, y1, 0.0, 1.0),
        ],
        [0, 1, 2, 0, 2, 3],
    )
}

fn command(texture: u64, clip: [f32; 4]) -> [UiCommand; 1] {
    [UiCommand {
        clip,
        texture,
        vertex_offset: 0,
        index_offset: 0,
        count: 6,
    }]
}

const WHITE: u32 = 0xFFFF_FFFF;

#[test]
fn draw_lists_draw_with_their_textures_and_clips() {
    let Some(mut s) = setup() else { return };
    let mut ui = Ui::new(&s.d, 2).unwrap();
    ui.begin_frame();
    // a font atlas's coverage (all covered), and a color texture
    let atlas = ui
        .create_texture(&mut s.list, 4, 4, UiFormat::Alpha8, &[0xFF; 16])
        .unwrap();
    let green = GREEN.to_le_bytes();
    let color = ui
        .create_texture(&mut s.list, 1, 1, UiFormat::Rgba8, &green)
        .unwrap();
    assert_ne!(atlas, color);

    // red over the whole display, clipped to its left half; the color texture at the bottom
    // right
    let (v1, i1) = quad(0.0, 0.0, 8.0, 8.0, RED);
    let c1 = command(atlas, [0.0, 0.0, 4.0, 8.0]);
    let (v2, i2) = quad(4.0, 4.0, 8.0, 8.0, WHITE);
    let c2 = command(color, [0.0, 0.0, 8.0, 8.0]);
    let lists = [
        UiList {
            vertices: &v1,
            indices: &i1,
            commands: &c1,
        },
        UiList {
            vertices: &v2,
            indices: &i2,
            commands: &c2,
        },
    ];
    let frame = UiFrame {
        display_pos: [0.0, 0.0],
        display_size: [8.0, 8.0],
        scale: [1.0, 1.0],
        lists: &lists,
    };
    ui.draw(&mut s.list, &s.rtv, &frame).unwrap();

    // the next frame: the color texture made yellow, the atlas destroyed (its draws are left
    // out), and the display's origin at (100, 100): the top right quarter
    ui.begin_frame();
    ui.update_texture(&mut s.list, color, (0, 0, 1, 1), 4, &YELLOW.to_le_bytes())
        .unwrap();
    ui.destroy_texture(atlas);
    let (v3, i3) = quad(104.0, 100.0, 108.0, 104.0, WHITE);
    let c3 = command(color, [100.0, 100.0, 108.0, 108.0]);
    let (v4, i4) = quad(100.0, 100.0, 108.0, 108.0, WHITE);
    let c4 = command(atlas, [100.0, 100.0, 108.0, 108.0]);
    let lists = [
        UiList {
            vertices: &v3,
            indices: &i3,
            commands: &c3,
        },
        UiList {
            vertices: &v4,
            indices: &i4,
            commands: &c4,
        },
    ];
    let frame = UiFrame {
        display_pos: [100.0, 100.0],
        display_size: [8.0, 8.0],
        scale: [1.0, 1.0],
        lists: &lists,
    };
    ui.draw(&mut s.list, &s.rtv, &frame).unwrap();

    let (d, texels) = s.finish();
    let pic = picture(&texels);
    for y in 0..SIZE {
        for x in 0..SIZE {
            let want = match (x < 4, y < 4) {
                (true, _) => RED,
                (false, true) => YELLOW,
                (false, false) => GREEN,
            };
            assert_eq!(at(&texels, x, y), want, "({x}, {y})\n{pic}");
        }
    }
    drop(ui);
    common::no_validation_errors(&d);
}
