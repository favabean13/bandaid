//! The layer's Dear ImGui drawing: the settings menu over the frame (`cpp/menu.cpp`), with slanted tabs between the
//! shoulder buttons' caps, its rows' light, switches and value pickers, all animated. Dear ImGui (ocornut, MIT) and
//! its DX12 renderer are built from `third-party/imgui-1.93.1`; text is drawn with DirectWrite from Inter (Rasmus
//! Andersson, SIL OFL 1.1, `third-party/inter-4.1`, built in) and Windows' Bahnschrift.
//!
//! [`Ui`] draws on the layer's device into the present's command list; [`preview`] draws pictures on a device of
//! its own, for the tests and for looking at the menu without the title. With the feature `vulkan`, a drawing made
//! by `Ui::new_vulkan` is drawn by `larp_vk::Ui` instead of ImGui's DX12 renderer (`Ui::record_vulkan`,
//! `cpp/draw_data.cpp`).

use std::ffi::{CString, c_char, c_void};
use std::ptr::NonNull;

/// Inter's variable font (every weight).
static INTER: &[u8] = include_bytes!("../../../third-party/inter-4.1/InterVariable.ttf");

#[cfg(feature = "vulkan")]
mod vulkan;

mod ffi {
    use std::ffi::{c_char, c_void};

    #[repr(C)]
    pub struct Row {
        pub label: *const c_char,
        pub value: *const c_char,
        pub index: i32,
        pub count: i32,
        pub flags: u32,
    }

    #[repr(C)]
    pub struct Menu {
        pub title: *const c_char,
        pub tabs: *const *const c_char,
        pub tab_count: i32,
        pub tab_shown: i32,
        pub section: *const c_char,
        pub rows: *const Row,
        pub row_count: i32,
        pub cursor: i32,
        pub about: *const c_char,
        pub effect: *const c_char,
        pub effect_tone: i32,
        pub note: *const c_char,
        pub editing: i32,
    }

    #[repr(C)]
    pub struct Text {
        pub text: *const c_char,
        pub x: f32,
        pub baseline: f32,
        pub cap: f32,
        pub rgba: u32,
        pub font: i32,
        pub align: i32,
    }

    #[repr(C)]
    pub struct Panel {
        pub x0: f32,
        pub y0: f32,
        pub x1: f32,
        pub y1: f32,
        pub rects: *const super::PanelRect,
        pub rect_count: i32,
        pub texts: *const Text,
        pub text_count: i32,
    }

    #[repr(C)]
    pub struct Hint {
        pub keys: [*const c_char; 3],
        pub key_count: i32,
        pub text: *const c_char,
    }

    #[repr(C)]
    pub struct Keys {
        pub corner_key: *const c_char,
        pub corner_text: *const c_char,
        pub hints: *const Hint,
        pub hint_count: i32,
        pub about_lines: i32,
        pub fill: i32,
    }

    #[repr(C)]
    pub struct LarpUi {
        _private: [u8; 0],
    }

    unsafe extern "C" {
        pub fn larp_ui_new(device: *mut c_void, frames: i32, inter: *const u8, inter_len: usize) -> *mut LarpUi;
        pub fn larp_ui_free(ui: *mut LarpUi);
        pub fn larp_ui_frame(
            ui: *mut LarpUi,
            menu: *const Menu,
            panel: *const Panel,
            width: f32,
            height: f32,
            scale: f32,
            now: f64,
            format: u32,
            keys: *const Keys,
        ) -> i32;
        pub fn larp_ui_hit(x: f32, y: f32, index: *mut i32) -> i32;
        pub fn larp_ui_record(ui: *mut LarpUi, list: *mut c_void, target: *mut c_void) -> i32;
        pub fn larp_ui_preview(
            menus: *const *const Menu,
            panels: *const *const Panel,
            times: *const f64,
            keep: *const u8,
            count: i32,
            width: u32,
            height: u32,
            background: *const u8,
            inter: *const u8,
            inter_len: usize,
            out: *mut u8,
            keys: *const Keys,
        ) -> i32;
    }
}

/// How a row's value reads.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Kind {
    /// The value, its place among the option's values, and arrows.
    #[default]
    Choice,
    /// An off/on option: a switch, on or not.
    Switch(bool),
    /// An action (the launcher's): the value and an arrow, no place among values.
    Action,
}

/// One option of the page shown.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct MenuRow {
    pub label: String,
    pub value: String,
    /// The value's place among the option's values, from 1, and how many there are.
    pub index: u32,
    pub count: u32,
    pub kind: Kind,
    /// Fixed by a variable of the environment.
    pub fixed: bool,
    /// A change takes effect at the next start.
    pub later: bool,
    /// The value is the default (the title's own).
    pub default: bool,
}

/// The colour of the line saying when a change takes effect.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Tone {
    #[default]
    Dim,
    Now,
    Later,
    Fixed,
}

/// The menu as it stands.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct MenuView {
    pub title: String,
    pub tabs: Vec<String>,
    pub tab_shown: usize,
    pub section: String,
    pub rows: Vec<MenuRow>,
    pub cursor: usize,
    /// A value of the cursor's row is being chosen.
    pub editing: bool,
    pub about: String,
    pub effect: String,
    pub effect_tone: Tone,
    pub note: String,
}

fn c(text: &str) -> CString {
    CString::new(text.replace('\0', " ")).unwrap_or_default()
}

/// A rectangle of a [`PanelView`], in pixels; `rgba` red in the low byte.
#[repr(C)]
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct PanelRect {
    pub x0: f32,
    pub y0: f32,
    pub x1: f32,
    pub y1: f32,
    pub rgba: u32,
}

/// The face of a [`PanelText`]: the menu's body text (Inter), its bold, its heads (Bahnschrift), or the panel's
/// font with letters all as wide (Cascadia Mono, else Consolas).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Font {
    #[default]
    Body,
    Bold,
    Head,
    Mono,
}

/// Where a [`PanelText`]'s `x` is: its left, its right, or the gap after the text before it.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Align {
    #[default]
    Left,
    Right,
    After,
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct PanelText {
    pub text: String,
    pub x: f32,
    /// The foot of its capitals.
    pub baseline: f32,
    /// Its capitals' height.
    pub cap: f32,
    pub rgba: u32,
    pub font: Font,
    pub align: Align,
}

/// A panel laid out by the caller (the performance panel), drawn on the menu's plate in its fonts: the plate
/// between `(x0, y0)` and `(x1, y1)`, the rectangles over it, then the text.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct PanelView {
    pub x0: f32,
    pub y0: f32,
    pub x1: f32,
    pub y1: f32,
    pub rects: Vec<PanelRect>,
    pub texts: Vec<PanelText>,
}

/// A [`PanelView`] as the C side reads it.
struct PanelFfi {
    _strings: Vec<CString>,
    _texts: Vec<ffi::Text>,
    panel: ffi::Panel,
}

impl PanelFfi {
    fn new(v: &PanelView) -> Box<Self> {
        let strings: Vec<CString> = v.texts.iter().map(|t| c(&t.text)).collect();
        let texts: Vec<ffi::Text> = v
            .texts
            .iter()
            .zip(&strings)
            .map(|(t, s)| ffi::Text {
                text: s.as_ptr(),
                x: t.x,
                baseline: t.baseline,
                cap: t.cap,
                rgba: t.rgba,
                font: t.font as i32,
                align: t.align as i32,
            })
            .collect();
        let panel = ffi::Panel {
            x0: v.x0,
            y0: v.y0,
            x1: v.x1,
            y1: v.y1,
            rects: v.rects.as_ptr(),
            rect_count: v.rects.len() as i32,
            texts: texts.as_ptr(),
            text_count: texts.len() as i32,
        };
        Box::new(Self { _strings: strings, _texts: texts, panel })
    }
}

/// A [`MenuView`] as the C side reads it, with the strings it points at.
struct Ffi {
    _strings: Vec<CString>,
    _tabs: Vec<*const c_char>,
    _rows: Vec<ffi::Row>,
    menu: ffi::Menu,
}

impl Ffi {
    fn new(v: &MenuView) -> Box<Self> {
        let mut strings = Vec::new();
        let mut keep = |s: &str| {
            let cs = c(s);
            let p = cs.as_ptr();
            strings.push(cs);
            p
        };
        let tabs: Vec<*const c_char> = v.tabs.iter().map(|t| keep(t)).collect();
        let rows: Vec<ffi::Row> = v
            .rows
            .iter()
            .enumerate()
            .map(|(i, r)| {
                let mut flags = 0;
                if i == v.cursor {
                    flags |= 1;
                    if v.editing {
                        flags |= 2;
                    }
                }
                if r.fixed {
                    flags |= 4;
                }
                if let Kind::Switch(on) = r.kind {
                    flags |= 8;
                    if on {
                        flags |= 16;
                    }
                }
                if r.later {
                    flags |= 32;
                }
                if r.kind == Kind::Action {
                    flags |= 128;
                }
                if r.default {
                    flags |= 64;
                }
                ffi::Row { label: keep(&r.label), value: keep(&r.value), index: r.index as i32, count: r.count as i32, flags }
            })
            .collect();
        let menu = ffi::Menu {
            title: keep(&v.title),
            tabs: tabs.as_ptr(),
            tab_count: tabs.len() as i32,
            tab_shown: v.tab_shown as i32,
            section: keep(&v.section),
            rows: rows.as_ptr(),
            row_count: rows.len() as i32,
            cursor: v.cursor as i32,
            about: keep(&v.about),
            effect: keep(&v.effect),
            effect_tone: match v.effect_tone {
                Tone::Dim => 0,
                Tone::Now => 1,
                Tone::Later => 2,
                Tone::Fixed => 3,
            },
            note: keep(&v.note),
            editing: i32::from(v.editing),
        };
        Box::new(Self { _strings: strings, _tabs: tabs, _rows: rows, menu })
    }
}

/// A key of the foot: one to three caps and what they do.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Hint {
    pub keys: Vec<String>,
    pub text: String,
}

/// The keys a menu shows in place of the game's (the launcher's): the key at the title's right and what it does,
/// the foot's keys, and the rows of the description (0: the game's 2).
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Keys {
    pub corner: Option<(String, String)>,
    pub hints: Vec<Hint>,
    pub about_lines: u32,
    /// The panel fills the frame, edge to edge (the launcher's window), instead of centred with a margin.
    pub fill: bool,
}

/// [`Keys`] as the C side reads them.
struct KeysFfi {
    _strings: Vec<CString>,
    _hints: Vec<ffi::Hint>,
    keys: ffi::Keys,
}

impl KeysFfi {
    fn new(v: &Keys) -> Box<Self> {
        let mut strings = Vec::new();
        let mut keep = |s: &str| {
            let cs = c(s);
            let p = cs.as_ptr();
            strings.push(cs);
            p
        };
        let (corner_key, corner_text) =
            v.corner.as_ref().map_or((std::ptr::null(), std::ptr::null()), |(k, t)| (keep(k), keep(t)));
        let hints: Vec<ffi::Hint> = v
            .hints
            .iter()
            .map(|h| {
                let mut keys = [std::ptr::null(); 3];
                for (slot, k) in keys.iter_mut().zip(&h.keys) {
                    *slot = keep(k);
                }
                ffi::Hint { keys, key_count: h.keys.len().min(3) as i32, text: keep(&h.text) }
            })
            .collect();
        let keys = ffi::Keys {
            corner_key,
            corner_text,
            hints: if hints.is_empty() { std::ptr::null() } else { hints.as_ptr() },
            hint_count: hints.len() as i32,
            about_lines: v.about_lines as i32,
            fill: i32::from(v.fill),
        };
        Box::new(Self { _strings: strings, _hints: hints, keys })
    }
}

/// What lies at a point of the menu drawn last ([`hit`]).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Hit {
    None,
    Tab(usize),
    /// The LB cap.
    PrevTab,
    /// The RB cap.
    NextTab,
    Row(usize),
    /// A row's left arrow.
    RowLeft(usize),
    /// A row's right arrow.
    RowRight(usize),
    /// A key of the foot, by its place among [`Keys::hints`].
    Hint(usize),
    /// The key at the title's right.
    Corner,
}

/// What lies at `(x, y)` (pixels of the frame) in the menu drawn last, by any [`Ui`] of the process.
pub fn hit(x: f32, y: f32) -> Hit {
    let mut index = 0i32;
    let kind = unsafe { ffi::larp_ui_hit(x, y, &mut index) };
    let i = index.max(0) as usize;
    match kind {
        1 => Hit::Tab(i),
        2 => Hit::Row(i),
        3 => Hit::RowLeft(i),
        4 => Hit::RowRight(i),
        5 => Hit::Hint(i),
        6 => Hit::Corner,
        7 => Hit::PrevTab,
        8 => Hit::NextTab,
        _ => Hit::None,
    }
}

/// The drawing on the layer's device. Its calls come from one thread at a time.
pub struct Ui(NonNull<ffi::LarpUi>);

// SAFETY: the C side keeps no thread's state; `&mut self` keeps its calls one at a time.
unsafe impl Send for Ui {}

impl Ui {
    /// The drawing for `device` (an `ID3D12Device*`) with `frames` frames in flight at most.
    ///
    /// # Safety
    /// `device` is a live `ID3D12Device`; it outlives the drawing.
    pub unsafe fn new(device: *mut c_void, frames: u32) -> Option<Self> {
        let ui = unsafe { ffi::larp_ui_new(device, frames as i32, INTER.as_ptr(), INTER.len()) };
        NonNull::new(ui).map(Self)
    }

    /// Builds the next frame, `width` x `height` pixels of DXGI format `format`, at `now` seconds (any steady
    /// clock): `menu` `None` while the menu is closed. True if there is something to record (the menu, or its
    /// fade as it closes).
    pub fn frame(
        &mut self,
        menu: Option<&MenuView>,
        panel: Option<&PanelView>,
        width: u32,
        height: u32,
        scale: f32,
        now: f64,
        format: u32,
    ) -> bool {
        self.frame_keyed(menu, None, panel, width, height, scale, now, format)
    }

    /// [`Ui::frame`] with `keys` in place of the game's (`None`: the game's).
    #[allow(clippy::too_many_arguments)]
    pub fn frame_keyed(
        &mut self,
        menu: Option<&MenuView>,
        keys: Option<&Keys>,
        panel: Option<&PanelView>,
        width: u32,
        height: u32,
        scale: f32,
        now: f64,
        format: u32,
    ) -> bool {
        let f = menu.map(Ffi::new);
        let p = f.as_ref().map_or(std::ptr::null(), |f| &f.menu as *const ffi::Menu);
        let g = panel.map(PanelFfi::new);
        let q = g.as_ref().map_or(std::ptr::null(), |g| &g.panel as *const ffi::Panel);
        let h = keys.map(KeysFfi::new);
        let k = h.as_ref().map_or(std::ptr::null(), |h| &h.keys as *const ffi::Keys);
        unsafe { ffi::larp_ui_frame(self.0.as_ptr(), p, q, width as f32, height as f32, scale, now, format, k) != 0 }
    }

    /// Records the frame built last into `list` (an `ID3D12GraphicsCommandList*`) over `target` (an
    /// `ID3D12Resource*` in the render-target state, of the frame's format). Sets the list's render target and
    /// descriptor heaps.
    ///
    /// # Safety
    /// `list` is open for recording and `target` a live texture of the frame's size and format.
    pub unsafe fn record(&mut self, list: *mut c_void, target: *mut c_void) -> bool {
        unsafe { ffi::larp_ui_record(self.0.as_ptr(), list, target) != 0 }
    }
}

impl Drop for Ui {
    fn drop(&mut self) {
        unsafe { ffi::larp_ui_free(self.0.as_ptr()) };
    }
}

/// Pictures of the menu (and `panel` at every step) on a device of its own (RGBA, `width` x `height` each): `steps` the menus (`None`:
/// closed) at their times in seconds, the steps marked kept read back, in order. Over `background` (RGBA), else a
/// plain gradient.
pub fn preview(
    steps: &[(Option<&MenuView>, f64, bool)],
    panel: Option<&PanelView>,
    width: u32,
    height: u32,
    background: Option<&[u8]>,
) -> Vec<Vec<u8>> {
    preview_keyed(steps, None, panel, width, height, background)
}

/// [`preview`] with `keys` in place of the game's.
pub fn preview_keyed(
    steps: &[(Option<&MenuView>, f64, bool)],
    keys: Option<&Keys>,
    panel: Option<&PanelView>,
    width: u32,
    height: u32,
    background: Option<&[u8]>,
) -> Vec<Vec<u8>> {
    let keys = keys.map(KeysFfi::new);
    let k = keys.as_ref().map_or(std::ptr::null(), |h| &h.keys as *const ffi::Keys);
    let panel = panel.map(PanelFfi::new);
    let panels: Vec<*const ffi::Panel> =
        steps.iter().map(|_| panel.as_ref().map_or(std::ptr::null(), |p| &p.panel as *const ffi::Panel)).collect();
    let ffis: Vec<Option<Box<Ffi>>> = steps.iter().map(|s| s.0.map(Ffi::new)).collect();
    let menus: Vec<*const ffi::Menu> =
        ffis.iter().map(|f| f.as_ref().map_or(std::ptr::null(), |f| &f.menu as *const ffi::Menu)).collect();
    let times: Vec<f64> = steps.iter().map(|s| s.1).collect();
    let keep: Vec<u8> = steps.iter().map(|s| u8::from(s.2)).collect();
    let kept = keep.iter().filter(|&&k| k != 0).count();
    let size = width as usize * height as usize * 4;
    let mut out = vec![0u8; size * kept];
    let back = background.filter(|b| b.len() == size).map_or(std::ptr::null(), <[u8]>::as_ptr);
    let n = unsafe {
        ffi::larp_ui_preview(
            menus.as_ptr(),
            panels.as_ptr(),
            times.as_ptr(),
            keep.as_ptr(),
            steps.len() as i32,
            width,
            height,
            back,
            INTER.as_ptr(),
            INTER.len(),
            out.as_mut_ptr(),
            k,
        )
    };
    out.chunks(size).take(n.max(0) as usize).map(<[u8]>::to_vec).collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn row(label: &str, value: &str, index: u32, count: u32) -> MenuRow {
        MenuRow { label: label.into(), value: value.into(), index, count, default: index == 1, ..MenuRow::default() }
    }

    fn sample(page: usize, cursor: usize, editing: bool) -> MenuView {
        let mut rows = vec![
            row("Resolution", "2560x1440", 3, 9),
            row("Frame-rate cap", "60", 4, 4),
            row("Upscaler", "DLSS", 3, 5),
            row("Upscaler mode", "Quality", 2, 5),
            row("Upscaler sharpening", "Default", 1, 12),
            row("Frame generation", "Off", 2, 5),
            row("Frame generator", "Default", 1, 3),
            row("Reflex", "On", 3, 4),
            row("Texture detail", "Full", 2, 4),
            MenuRow { label: "First person".into(), value: "Off".into(), index: 2, count: 3, kind: Kind::Switch(false), ..MenuRow::default() },
            MenuRow { label: "Motion blur".into(), value: "On".into(), index: 3, count: 3, kind: Kind::Switch(true), later: true, ..MenuRow::default() },
            row("Gamma", "Default", 1, 8),
        ];
        rows[3].later = true;
        rows[7].fixed = true;
        MenuView {
            title: "SETTINGS".into(),
            tabs: vec!["PICTURE".into(), "UNTESTED".into()],
            tab_shown: page,
            section: if page == 0 { "PICTURE".into() } else { "UNTESTED".into() },
            rows,
            cursor,
            editing,
            about: "What upscales the title's picture to the output's size: the title's own, NVIDIA DLSS (RTX cards) or AMD FSR (any card). DLSS on an AMD or Intel card gives FSR.".into(),
            effect: "Takes effect at the title's frame reset, which the layer asks for.".into(),
            effect_tone: Tone::Now,
            note: String::new(),
        }
    }

    fn bmp(path: &std::path::Path, w: u32, h: u32, rgba: &[u8]) {
        let row = (w * 3).div_ceil(4) * 4;
        let mut b = Vec::new();
        b.extend_from_slice(b"BM");
        b.extend_from_slice(&(54 + row * h).to_le_bytes());
        b.extend_from_slice(&[0; 4]);
        b.extend_from_slice(&54u32.to_le_bytes());
        b.extend_from_slice(&40u32.to_le_bytes());
        b.extend_from_slice(&(w as i32).to_le_bytes());
        b.extend_from_slice(&(h as i32).to_le_bytes());
        b.extend_from_slice(&1u16.to_le_bytes());
        b.extend_from_slice(&24u16.to_le_bytes());
        b.extend_from_slice(&[0; 24]);
        for y in (0..h).rev() {
            let start = b.len();
            for x in 0..w {
                let p = &rgba[((y * w + x) * 4) as usize..][..3];
                b.extend_from_slice(&[p[2], p[1], p[0]]);
            }
            b.resize(start + row as usize, 0);
        }
        std::fs::write(path, b).unwrap();
    }

    /// Pictures of the menu in `LARP_IMGUI_PREVIEW=<folder>` (a game picture `background.rgba` of the size there
    /// is drawn under it): settled, mid-way through opening, a tab change, a cursor move and a value being chosen.
    #[test]
    fn menu_preview() {
        let Some(dir) = std::env::var_os("LARP_IMGUI_PREVIEW").map(std::path::PathBuf::from) else { return };
        let (w, h) = std::env::var("LARP_IMGUI_SIZE")
            .ok()
            .and_then(|s| s.split_once('x').and_then(|(a, b)| Some((a.parse().ok()?, b.parse().ok()?))))
            .unwrap_or((2560u32, 1440u32));
        let background = std::fs::read(dir.join("background.rgba")).ok();
        let a = sample(0, 2, false);
        let b = sample(1, 0, false);
        let c = sample(0, 5, false);
        let mut d = sample(0, 5, true);
        let mut e = d.clone();
        e.rows[5].value = "2x".into();
        e.rows[5].index = 3;
        d.rows[5].index = 2;
        let mut f = sample(0, 9, false);
        let mut g = f.clone();
        g.rows[9].kind = Kind::Switch(true);
        g.rows[9].value = "On".into();
        f.rows[9].kind = Kind::Switch(false);
        let fps = 60.0;
        let mut steps: Vec<(Option<&MenuView>, f64, bool)> = Vec::new();
        let mut t = 0.0;
        let mut run = |steps: &mut Vec<(Option<&MenuView>, f64, bool)>, m: Option<&'static MenuView>, frames: u32, keep_at: &[u32]| {
            for i in 0..frames {
                t += 1.0 / fps;
                steps.push((m, t, keep_at.contains(&i)));
            }
        };
        let leak = |m: MenuView| -> &'static MenuView { Box::leak(Box::new(m)) };
        let (a, b, c, d, e, f, g) = (leak(a), leak(b), leak(c), leak(d), leak(e), leak(f), leak(g));
        run(&mut steps, Some(a), 40, &[4, 39]); // opening, settled
        run(&mut steps, Some(b), 30, &[3, 29]); // the tab light on its way, settled on the second page
        run(&mut steps, Some(a), 30, &[]);
        run(&mut steps, Some(c), 30, &[2, 29]); // the row light on its way, settled
        run(&mut steps, Some(d), 20, &[19]); // a value being chosen
        run(&mut steps, Some(e), 20, &[3, 19]); // the value changes
        run(&mut steps, Some(f), 20, &[]);
        run(&mut steps, Some(g), 20, &[3, 19]); // a switch turned on
        run(&mut steps, None, 20, &[3]); // closing
        let names = ["01-opening", "02-open", "03-tab-moving", "04-page-2", "05-row-moving", "06-row", "07-editing", "08-value-sliding", "09-value-set", "10-knob-moving", "11-switch-on", "12-closing"];
        let pictures = preview(&steps, None, w, h, background.as_deref());
        assert_eq!(pictures.len(), names.len(), "the preview drew {} pictures", pictures.len());
        std::fs::create_dir_all(&dir).unwrap();
        for (p, name) in pictures.iter().zip(names) {
            bmp(&dir.join(format!("{name}.bmp")), w, h, p);
        }
    }
    /// Text trials for the performance panel's size (capitals 10 pixels, the rate 20) in
    /// `LARP_IMGUI_PREVIEW=<folder>`: `text-<variant>.bmp`, the default (Segoe UI, hinted) and the ways of rasterizing `VARIANTS` names.
    #[test]
    fn text_trials() {
        let Some(dir) = std::env::var_os("LARP_IMGUI_PREVIEW").map(std::path::PathBuf::from) else { return };
        const VARIANTS: &[(&str, &[(&str, &str)])] = &[
            ("default", &[]),
            ("natural", &[("LARP_UI_TEXT", "natural")]),
            ("no-contrast", &[("LARP_UI_TEXT_CONTRAST", "1")]),
        ];
        let (w, h) = (300u32, 200u32);
        let blue = 146 | 210 << 8 | 255 << 16 | 0xFF << 24;
        let dim = 128 | 138 << 8 | 152 << 16 | 0xFF << 24;
        let white = 238 | 241 << 8 | 246 << 16 | 0xFF << 24;
        let mut texts = vec![
            PanelText { text: "58".into(), x: 12.0, baseline: 40.0, cap: 20.0, rgba: white, font: Font::Head, align: Align::Left },
            PanelText { text: "fps".into(), x: 5.0, baseline: 40.0, cap: 10.0, rgba: dim, font: Font::Bold, align: Align::After },
            PanelText { text: "17.2 ms".into(), x: 288.0, baseline: 40.0, cap: 10.0, rgba: blue, font: Font::Bold, align: Align::Right },
        ];
        for (i, (label, value)) in
            [("1% low", "44 fps   22.7 ms"), ("0.1% low", "31 fps   32.3 ms"), ("GPU", "71%  3 MB/frame  0.6 ms"), ("CPU", "16.1 ms"), ("GPU idle", "15.6 ms"), ("VRAM", "7.1 / 9.0 / 9.4 GB"), ("pipelines", "14858")]
                .iter()
                .enumerate()
        {
            let base = 64.0 + i as f32 * 17.0;
            texts.push(PanelText { text: (*label).into(), x: 12.0, baseline: base, cap: 10.0, rgba: dim, font: Font::Bold, align: Align::Left });
            texts.push(PanelText { text: (*value).into(), x: 288.0, baseline: base, cap: 10.0, rgba: blue, font: Font::Bold, align: Align::Right });
        }
        let view = PanelView { x0: 0.0, y0: 0.0, x1: 300.0, y1: 200.0, rects: Vec::new(), texts };
        std::fs::create_dir_all(&dir).unwrap();
        for (name, vars) in VARIANTS {
            for key in ["LARP_UI_TEXT", "LARP_UI_TEXT_CONTRAST"] {
                // SAFETY: this test alone sets these, before the drawing it makes reads them.
                unsafe { std::env::remove_var(key) };
            }
            for (k, v) in *vars {
                unsafe { std::env::set_var(k, v) };
            }
            let pictures = preview(&[(None, 0.0, true)], Some(&view), w, h, None);
            match pictures.first() {
                Some(p) => bmp(&dir.join(format!("text-{name}.bmp")), w, h, p),
                None => eprintln!("text trial {name}: nothing drawn"),
            }
        }
    }
}
