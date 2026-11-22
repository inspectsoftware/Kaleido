//! Shared look: colours, fonts and the few painted widgets every surface uses.
//! Each widget paints into a rect it is given and reports the click, so a surface
//! owns its whole layout.
//!
//! The look is concept 07, "Live Wall" (branch `prototype/ui`, chosen 2026-11-20):
//! black, greys and white only. Each step of grey is one level of the surface; white
//! is what matters or what is on. Red is the one colour, for a recording in
//! progress and for what went wrong.
use eframe::egui::{self, *};
use std::sync::Arc;

/// What a widget needs to tell itself apart from its neighbours: a `&str` or `(&str, index)`.
pub trait Salt: std::hash::Hash + std::fmt::Debug + Copy {}
impl<T: std::hash::Hash + std::fmt::Debug + Copy> Salt for T {}

/// The page, under every tile.
pub const BG: Color32 = Color32::from_rgb(6, 6, 7);
/// A tile.
pub const PANEL: Color32 = Color32::from_rgb(18, 18, 19);
/// A group inside a tile.
pub const INSET: Color32 = Color32::from_rgb(13, 13, 14);
/// Hover, selection, chips.
pub const RAISED: Color32 = Color32::from_rgb(34, 34, 37);
/// Wells: things you type or drag in.
pub const SUNK: Color32 = Color32::from_rgb(9, 9, 10);
/// A hovered chip or row, a step above `RAISED`.
pub const LIFTED: Color32 = Color32::from_rgb(40, 40, 43);
/// Popups, menus and tooltips: above every tile.
pub const FLOAT: Color32 = Color32::from_rgb(30, 30, 33);
/// Dialogs over the dimmed window.
pub const MODAL: Color32 = Color32::from_rgb(26, 26, 28);
/// Outlines are white at a low alpha, so one reads the same on the page, a tile or a picture.
pub const BORDER: Color32 = Color32::from_rgba_premultiplied(17, 17, 17, 17);
pub const BORDER_HI: Color32 = Color32::from_rgba_premultiplied(36, 36, 36, 36);
pub const BORDER_HOT: Color32 = Color32::from_rgba_premultiplied(64, 64, 64, 64);
pub const LINE: Color32 = Color32::from_rgba_premultiplied(24, 24, 24, 24);
pub const TEXT: Color32 = Color32::from_rgb(242, 242, 243);
pub const DIM: Color32 = Color32::from_rgb(146, 146, 150);
pub const FAINT: Color32 = Color32::from_rgb(88, 88, 92);
/// On, live, chosen: white.
pub const LIT: Color32 = Color32::from_rgb(244, 244, 245);
/// Dark text on a white fill.
pub const INK: Color32 = Color32::from_rgb(12, 12, 13);
/// The only colour: a recording in progress, and what went wrong.
pub const ACCENT: Color32 = Color32::from_rgb(255, 59, 70);
/// Space between tiles.
pub const GAP: f32 = 3.0;
/// Corner radius of a tile.
pub const R: f32 = 8.0;

/// Segoe MDL2 Assets glyphs: the icon font that ships with Windows 10 and later.
pub mod ico {
    pub const MONITOR: &str = "\u{E7F4}";
    pub const CAMERA: &str = "\u{E722}";
    pub const VIDEO: &str = "\u{E714}";
    pub const FOLDER: &str = "\u{E838}";
    pub const DOWN: &str = "\u{E70D}";
    pub const PLAY: &str = "\u{E768}";
    pub const PAUSE: &str = "\u{E769}";
    pub const SEARCH: &str = "\u{E721}";
    pub const STAR: &str = "\u{E734}";
    pub const STAR_FILL: &str = "\u{E735}";
    pub const DELETE: &str = "\u{E74D}";
    pub const CUT: &str = "\u{E8C6}";
    pub const CHECK: &str = "\u{E73E}";
    pub const PLUS: &str = "\u{E710}";
    pub const CLOSE: &str = "\u{E711}";
    pub const UP: &str = "\u{E70E}";
    pub const MUSIC: &str = "\u{E8D6}";
    pub const TEXT: &str = "\u{E8D2}";
    pub const FILM: &str = "\u{E8B2}";
    pub const SAVE: &str = "\u{E74E}";
    pub const HELP: &str = "\u{E897}";
    /// Not a glyph: `button` paints a red record dot for this.
    pub const DOT: &str = "dot";
}

pub fn f(size: f32) -> FontId {
    FontId::proportional(size)
}
pub fn sb(size: f32) -> FontId {
    FontId::new(size, FontFamily::Name("sb".into()))
}
pub fn mono(size: f32) -> FontId {
    FontId::monospace(size)
}
pub fn bold(size: f32) -> FontId {
    FontId::new(size, FontFamily::Name("bold".into()))
}
pub fn din(size: f32) -> FontId {
    FontId::new(size, FontFamily::Name("din".into()))
}
pub fn icon(size: f32) -> FontId {
    FontId::new(size, FontFamily::Name("icons".into()))
}

/// Windows system fonts for text, numbers and icons. A missing font falls back to egui's built-in one instead of failing.
pub fn install(ctx: &Context) {
    let mut fonts = FontDefinitions::default();
    let fallback = fonts.families[&FontFamily::Proportional].clone();
    for (name, file, family) in [
        ("ui", "segoeui.ttf", FontFamily::Proportional),
        ("sb", "seguisb.ttf", FontFamily::Name("sb".into())),
        ("bold", "segoeuib.ttf", FontFamily::Name("bold".into())),
        // Bahnschrift, a DIN, read at any weight and width through its variation axes: the numbers.
        ("din", "bahnschrift.ttf", FontFamily::Name("din".into())),
        ("mono", "CascadiaMono.ttf", FontFamily::Monospace),
        ("icons", "segmdl2.ttf", FontFamily::Name("icons".into())),
    ] {
        let list = fonts.families.entry(family).or_insert_with(|| fallback.clone());
        if let Ok(bytes) = std::fs::read(format!("C:/Windows/Fonts/{file}")) {
            fonts.font_data.insert(name.into(), Arc::new(FontData::from_owned(bytes)));
            list.insert(0, name.into());
        }
    }
    ctx.set_fonts(fonts);
    let mut visuals = Visuals::dark();
    visuals.window_fill = FLOAT;
    visuals.window_stroke = Stroke::new(1.0, BORDER_HI);
    ctx.set_visuals(visuals);
}

pub fn mmss(secs: u32) -> String {
    format!("{}:{:02}", secs / 60, secs % 60)
}

pub fn text_w(ui: &Ui, s: &str, font: FontId) -> f32 {
    ui.painter().layout_no_wrap(s.to_owned(), font, TEXT).size().x
}

pub fn elide(ui: &Ui, s: &str, font: FontId, max_w: f32) -> String {
    if text_w(ui, s, font.clone()) <= max_w {
        return s.to_owned();
    }
    let mut out = s.to_owned();
    while out.pop().is_some() && text_w(ui, &format!("{out}…"), font.clone()) > max_w {}
    out + "…"
}

/// 5x7 dot-matrix shapes: character, width in dots, one row of bits per line.
#[rustfmt::skip]
const DOTS: [(char, u32, [u8; 7]); 14] = [
    ('0', 5, [0b01110, 0b10001, 0b10001, 0b10001, 0b10001, 0b10001, 0b01110]),
    ('1', 5, [0b00100, 0b01100, 0b00100, 0b00100, 0b00100, 0b00100, 0b01110]),
    ('2', 5, [0b01110, 0b10001, 0b00001, 0b00010, 0b00100, 0b01000, 0b11111]),
    ('3', 5, [0b01110, 0b10001, 0b00001, 0b00110, 0b00001, 0b10001, 0b01110]),
    ('4', 5, [0b00010, 0b00110, 0b01010, 0b10010, 0b11111, 0b00010, 0b00010]),
    ('5', 5, [0b11111, 0b10000, 0b11110, 0b00001, 0b00001, 0b10001, 0b01110]),
    ('6', 5, [0b00110, 0b01000, 0b10000, 0b11110, 0b10001, 0b10001, 0b01110]),
    ('7', 5, [0b11111, 0b00001, 0b00010, 0b00100, 0b01000, 0b01000, 0b01000]),
    ('8', 5, [0b01110, 0b10001, 0b10001, 0b01110, 0b10001, 0b10001, 0b01110]),
    ('9', 5, [0b01110, 0b10001, 0b10001, 0b01111, 0b00001, 0b00010, 0b01100]),
    ('.', 1, [0, 0, 0, 0, 0, 0, 1]),
    (':', 1, [0, 0, 1, 0, 1, 0, 0]),
    ('-', 3, [0, 0, 0, 0b111, 0, 0, 0]),
    ('+', 3, [0, 0, 0b010, 0b111, 0b010, 0, 0]),
];

/// The reference's dot-matrix readout. `dot` is the distance from one dot to the
/// next; the text is seven dots tall. Draws digits and `. : - +`, skips the rest.
pub fn digits(ui: &Ui, pos: Pos2, anchor: Align2, text: &str, dot: f32, color: Color32) -> Rect {
    // Whole pixels, or the squares blur.
    let snap = |v: f32| (v * ui.pixels_per_point()).round() / ui.pixels_per_point();
    let dot = snap(dot);
    let shape = |ch: char| DOTS.iter().find(|d| d.0 == ch).map_or((1, [0; 7]), |d| (d.1, d.2));
    let width = text.chars().map(|ch| (shape(ch).0 + 1) as f32 * dot).sum::<f32>() - dot;
    let r = anchor.anchor_size(pos, vec2(width, 7.0 * dot));
    let (mut x, top) = (snap(r.left()), snap(r.top()));
    for ch in text.chars() {
        let (w, rows) = shape(ch);
        for (y, bits) in rows.iter().enumerate() {
            for col in (0..w).filter(|col| bits >> (w - 1 - col) & 1 == 1) {
                let at = pos2(x + col as f32 * dot, top + y as f32 * dot);
                ui.painter().rect_filled(Rect::from_min_size(at, Vec2::splat(snap(dot * 0.8))), 0.0, color);
            }
        }
        x += (w + 1) as f32 * dot;
    }
    r
}

/// Hands out rects from either end of a strip, one tile gap apart.
pub struct Row(pub Rect);

impl Row {
    pub fn left(&mut self, w: f32) -> Rect {
        let r = Rect::from_min_size(self.0.min, vec2(w, self.0.height()));
        self.0.min.x += w + GAP;
        r
    }
    pub fn right(&mut self, w: f32) -> Rect {
        let r = Rect::from_min_max(pos2(self.0.max.x - w, self.0.min.y), self.0.max);
        self.0.max.x -= w + GAP;
        r
    }
}

/// An outline inside `r`, never thinner than one pixel of the screen.
pub fn outline(p: &Painter, r: Rect, rad: f32, w: f32, c: Color32) {
    p.rect_stroke(r, rad, Stroke::new(w.max(1.0 / p.pixels_per_point()), c), StrokeKind::Inside);
}

/// A dark wash over a picture, from `alpha` at the `top` (or bottom) edge to
/// nothing, with the corners of the picture it lies on.
pub fn shade(p: &Painter, r: Rect, rad: CornerRadius, top: bool, alpha: f32) {
    let id = Id::NULL.with("kit::shade");
    let ramp = p.ctx().data(|d| d.get_temp::<TextureHandle>(id)).unwrap_or_else(|| {
        let pixels = (0..64).map(|y| Color32::from_black_alpha((255.0 * (1.0 - y as f32 / 63.0)) as u8)).collect();
        let ramp = p.ctx().load_texture("kit::shade", ColorImage::new([1, 64], pixels), TextureOptions::LINEAR);
        p.ctx().data_mut(|d| d.insert_temp(id, ramp.clone()));
        ramp
    });
    let uv = if top { Rect::from_min_max(pos2(0.0, 0.0), pos2(1.0, 1.0)) } else { Rect::from_min_max(pos2(0.0, 1.0), pos2(1.0, 0.0)) };
    p.add(epaint::RectShape::filled(r, rad, Color32::from_white_alpha((alpha * 255.0) as u8)).with_texture(ramp.id(), uv));
}

/// Fades the `side` edge of `r` into `bg` over `depth` points, where content
/// runs on past what is shown.
pub fn fade(p: &Painter, r: Rect, bg: Color32, side: Align2, depth: f32) {
    let clear = Color32::from_rgba_premultiplied(0, 0, 0, 0);
    let (band, c) = match side {
        Align2::RIGHT_CENTER => (Rect::from_min_max(pos2(r.right() - depth, r.top()), r.max), [clear, bg, bg, clear]),
        Align2::LEFT_CENTER => (Rect::from_min_max(r.min, pos2(r.left() + depth, r.bottom())), [bg, clear, clear, bg]),
        Align2::CENTER_TOP => (Rect::from_min_max(r.min, pos2(r.right(), r.top() + depth)), [bg, bg, clear, clear]),
        _ => (Rect::from_min_max(pos2(r.left(), r.bottom() - depth), r.max), [clear, clear, bg, bg]),
    };
    let mut mesh = epaint::Mesh::default();
    for (q, c) in [band.left_top(), band.right_top(), band.right_bottom(), band.left_bottom()].into_iter().zip(c) {
        mesh.colored_vertex(q, c);
    }
    mesh.add_triangle(0, 1, 2);
    mesh.add_triangle(0, 2, 3);
    p.add(Shape::mesh(mesh));
}

/// Fades the top and bottom of a scrolled list where more of it lies beyond.
pub fn fade_scroll<R>(p: &Painter, out: &scroll_area::ScrollAreaOutput<R>, bg: Color32) {
    let (r, offset, overflow) = (out.inner_rect, out.state.clamped_offset().y, out.content_size.y - out.inner_rect.height());
    if offset > 0.5 {
        fade(p, r, bg, Align2::CENTER_TOP, 24.0_f32.min(offset));
    }
    if overflow - offset > 0.5 {
        fade(p, r, bg, Align2::CENTER_BOTTOM, 24.0_f32.min(overflow - offset));
    }
}

pub fn card(ui: &Ui, r: Rect, fill: Color32) {
    ui.painter().rect_filled(r, R, fill);
}

/// A tile as the wall draws one, flatter: its name in spaced capitals on the
/// left, a quiet note on the right. Returns the rect under the header. A `live`
/// tile, one you can operate, lights its edge while the pointer is on it.
pub fn tile(ui: &Ui, r: Rect, name: &str, note: &str, live: bool) -> Rect {
    let p = ui.painter();
    p.rect_filled(r, 12.0, PANEL);
    let hot = live && ui.rect_contains_pointer(r);
    outline(p, r, 12.0, 1.0, if hot { BORDER_HOT } else { BORDER });
    p.text(r.left_top() + vec2(16.0, 22.0), Align2::LEFT_CENTER, name.to_uppercase(), sb(11.5), DIM);
    p.text(r.right_top() + vec2(-16.0, 22.0), Align2::RIGHT_CENTER, note, sb(11.0), FAINT);
    Rect::from_min_max(r.left_top() + vec2(16.0, 42.0), r.max - vec2(16.0, 14.0))
}

#[derive(Clone, Copy, PartialEq)]
pub enum Kind {
    Plain,
    Ghost,
}

pub fn button_w(ui: &Ui, glyph: &str, label: &str, chevron: bool) -> f32 {
    let glyph_w = if glyph.is_empty() { 0.0 } else { 23.0 };
    24.0 + glyph_w + text_w(ui, label, f(13.5)) + if chevron { 20.0 } else { 0.0 }
}

pub fn button(ui: &Ui, r: Rect, salt: impl Salt, glyph: &str, label: &str, chevron: bool, kind: Kind) -> Response {
    let resp = ui.interact(r, ui.scope_id().with(salt), Sense::click());
    let p = ui.painter();
    let fg = TEXT;
    match kind {
        // Outlined, so it reads as a button both on the page and on a tile.
        Kind::Plain => {
            p.rect_filled(r, R, if resp.hovered() { LIFTED } else { RAISED });
            outline(p, r, R, 1.0, BORDER_HI);
        }
        Kind::Ghost if resp.hovered() => drop(p.rect_filled(r, R, RAISED)),
        Kind::Ghost => {}
    }
    let (mut x, cy) = (r.left() + 12.0, r.center().y);
    if glyph == ico::DOT {
        p.circle_filled(pos2(x + 6.0, cy), 5.0, ACCENT);
        x += 23.0;
    } else if !glyph.is_empty() {
        p.text(pos2(x, cy), Align2::LEFT_CENTER, glyph, icon(15.0), fg);
        x += 23.0;
    }
    if glyph.is_empty() && !chevron {
        p.text(pos2(r.center().x, cy - 1.0), Align2::CENTER_CENTER, label, f(13.5), fg);
    } else {
        p.text(pos2(x, cy - 1.0), Align2::LEFT_CENTER, label, f(13.5), fg);
    }
    if chevron {
        p.text(pos2(r.right() - 12.0, cy), Align2::RIGHT_CENTER, ico::DOWN, icon(10.0), DIM);
    }
    resp
}

pub fn icon_button(ui: &Ui, r: Rect, salt: impl Salt, glyph: &str) -> Response {
    let resp = ui.interact(r, ui.scope_id().with(salt), Sense::click());
    if resp.hovered() {
        ui.painter().rect_filled(r.shrink2(vec2(0.0, (r.height() - 28.0).max(0.0) / 2.0)), R, RAISED);
    }
    ui.painter().text(r.center(), Align2::CENTER_CENTER, glyph, icon(15.0), if resp.hovered() { TEXT } else { DIM });
    resp
}

pub fn chip_w(ui: &Ui, s: &str) -> f32 {
    text_w(ui, s, sb(12.0)) + 18.0
}

pub fn chip(ui: &Ui, r: Rect, s: &str, fg: Color32, fill: Color32) {
    let r = Rect::from_center_size(r.center(), vec2(r.width(), r.height().min(24.0)));
    ui.painter().rect_filled(r, 3.0, fill);
    ui.painter().text(r.center() - vec2(0.0, 1.0), Align2::CENTER_CENTER, s, sb(12.0), fg);
}

/// Returns true when clicked; the caller flips the value.
pub fn toggle(ui: &Ui, r: Rect, salt: impl Salt, on: bool) -> bool {
    let resp = ui.interact(r, ui.scope_id().with(salt), Sense::click());
    let t = ui.ctx().animate_bool(resp.id, on);
    let k = r.height() / 2.0;
    let p = ui.painter();
    // Off: a dark well with a grey knob. On: white, with a dark knob.
    p.rect_filled(r, k, RAISED.lerp_to_gamma(LIT, t));
    if t < 0.5 {
        outline(p, r, k, 1.0, BORDER_HI);
    }
    let x = egui::lerp(r.left() + k..=r.right() - k, t);
    p.circle_filled(pos2(x, r.center().y), k - 4.0, FAINT.lerp_to_gamma(INK, t));
    resp.clicked()
}

pub fn seg_w(ui: &Ui, opts: &[&str]) -> f32 {
    opts.iter().map(|o| text_w(ui, o, f(13.0)) + 22.0).sum::<f32>() + 6.0
}

/// Returns the newly picked option, if any.
pub fn segmented(ui: &Ui, r: Rect, salt: impl Salt, opts: &[&str], sel: usize) -> Option<usize> {
    card(ui, r, SUNK);
    let (mut x, mut hit) = (r.left() + 3.0, None);
    for (i, o) in opts.iter().enumerate() {
        let w = text_w(ui, o, f(13.0)) + 22.0;
        let cell = Rect::from_min_size(pos2(x, r.top() + 3.0), vec2(w, r.height() - 6.0));
        let resp = ui.interact(cell, ui.scope_id().with((salt, i)), Sense::click());
        if resp.clicked() {
            hit = Some(i);
        }
        if i == sel {
            ui.painter().rect_filled(cell, R - 3.0, RAISED);
        }
        let fg = if i == sel || resp.hovered() { TEXT } else { DIM };
        ui.painter().text(cell.center() - vec2(0.0, 1.0), Align2::CENTER_CENTER, o, f(13.0), fg);
        x += w;
    }
    hit
}

/// A well that shows the current option and opens a list of all of them.
/// Returns the newly picked option, if any.
pub fn dropdown(ui: &Ui, r: Rect, salt: impl Salt, opts: &[&str], sel: usize) -> Option<usize> {
    let id = ui.scope_id().with(salt);
    let resp = ui.interact(r, id, Sense::click());
    ui.painter().rect_filled(r, R, if resp.hovered() { Color32::from_rgb(16, 16, 17) } else { SUNK });
    outline(ui.painter(), r, R, 1.0, LINE);
    let label = elide(ui, opts[sel], f(13.5), r.width() - 44.0);
    let p = ui.painter();
    p.text(pos2(r.left() + 14.0, r.center().y - 1.0), Align2::LEFT_CENTER, label, f(13.5), TEXT);
    p.text(pos2(r.right() - 14.0, r.center().y), Align2::RIGHT_CENTER, ico::DOWN, icon(10.0), DIM);
    popup(ui, &resp, r, opts, sel)
}

/// The list a click on `resp` opens under `r` (above it when there is no room
/// below), at least as wide as `r`. A pick closes it, and so does a click
/// anywhere else or Esc. Returns the newly picked option, if any.
pub fn popup(ui: &Ui, resp: &Response, r: Rect, opts: &[&str], sel: usize) -> Option<usize> {
    let id = resp.id;
    let mut open = ui.data(|data| data.get_temp::<bool>(id)).unwrap_or(false) ^ resp.clicked();
    let mut picked = None;
    if open {
        let width = opts.iter().map(|option| text_w(ui, option, f(13.5)) + 30.0).fold(r.width() - 8.0, f32::max);
        let height = opts.len() as f32 * 30.0 + 8.0;
        let below = r.bottom() + 3.0 + height <= ui.ctx().content_rect().bottom();
        let at = if below { r.left_bottom() + vec2(0.0, 3.0) } else { r.left_top() - vec2(0.0, height + 3.0) };
        let list = Area::new(id.with("list")).order(Order::Foreground).fixed_pos(at).show(ui.ctx(), |ui| {
            Frame::new().fill(FLOAT).stroke(Stroke::new(1.0f32.max(1.0 / ui.pixels_per_point()), BORDER_HI)).corner_radius(R).inner_margin(3.0).show(ui, |ui| {
                ui.spacing_mut().item_spacing.y = 0.0;
                for (i, option) in opts.iter().enumerate() {
                    let (row, over) = ui.allocate_exact_size(vec2(width, 30.0), Sense::click());
                    if over.hovered() || i == sel {
                        ui.painter().rect_filled(row, R - 4.0, if over.hovered() { LIFTED } else { RAISED });
                    }
                    if i == sel {
                        ui.painter().circle_filled(row.left_center() + vec2(11.0, 0.0), 3.0, LIT);
                    }
                    ui.painter().text(row.left_center() + vec2(22.0, -1.0), Align2::LEFT_CENTER, *option, f(13.5), TEXT);
                    if over.clicked() {
                        picked = Some(i);
                    }
                }
            });
        });
        let elsewhere = ui.input(|i| i.pointer.any_click()) && !resp.clicked() && !list.response.contains_pointer();
        open = picked.is_none() && !elsewhere && !ui.input(|i| i.key_pressed(Key::Escape));
    }
    ui.data_mut(|data| data.insert_temp(id, open));
    picked
}
/// A slider along `opts`, in order: a drag or a click anywhere on it picks the
/// nearest; the arrow keys step while it is hovered. The chosen one's words are
/// on the handle's left. Returns the newly picked option, if any.
pub fn steps(ui: &Ui, r: Rect, salt: impl Salt, opts: &[&str], sel: usize) -> Option<usize> {
    let resp = ui.interact(r, ui.scope_id().with(salt), Sense::click_and_drag());
    let last = opts.len().saturating_sub(1).max(1);
    let label_w = opts.iter().map(|o| text_w(ui, o, sb(13.0))).fold(0.0, f32::max) + 12.0;
    let track = Rect::from_min_max(pos2(r.left() + label_w + 8.0, r.center().y - 2.0), pos2(r.right() - 8.0, r.center().y + 2.0));
    let mut picked = sel;
    if let Some(at) = resp.interact_pointer_pos() {
        picked = (((at.x - track.left()) / track.width()).clamp(0.0, 1.0) * last as f32).round() as usize;
    }
    if resp.hovered() {
        let step = ui.input(|i| i.key_pressed(Key::ArrowRight) as i32 - i.key_pressed(Key::ArrowLeft) as i32);
        picked = (picked as i32 + step).clamp(0, last as i32) as usize;
        ui.ctx().set_cursor_icon(CursorIcon::PointingHand);
    }
    let p = ui.painter();
    p.text(pos2(r.left(), r.center().y), Align2::LEFT_CENTER, opts.get(picked).copied().unwrap_or_default(), sb(13.0), TEXT);
    let x = lerp(track.left()..=track.right(), picked as f32 / last as f32);
    p.rect_filled(track, 2.0, RAISED);
    p.rect_filled(Rect::from_min_max(track.min, pos2(x, track.max.y)), 2.0, LIT);
    let hot = resp.hovered() || resp.dragged();
    p.circle_filled(pos2(x, track.center().y), if hot { 8.0 } else { 7.0 }, LIT);
    p.circle_filled(pos2(x, track.center().y), 2.5, INK);
    (picked != sel).then_some(picked)
}

pub fn kv(ui: &Ui, r: Rect, k: &str, v: &str) {
    ui.painter().text(r.left_center(), Align2::LEFT_CENTER, k, f(13.0), DIM);
    ui.painter().text(r.right_center(), Align2::RIGHT_CENTER, v, mono(12.0), TEXT);
}

/// Dark tag with a status dot, for overlays on video. Returns its width.
pub fn badge(ui: &Ui, at: Pos2, dot: Color32, s: &str) -> f32 {
    let w = text_w(ui, s, sb(11.5)) + 32.0;
    let r = Rect::from_min_size(at, vec2(w, 24.0));
    let p = ui.painter();
    p.rect_filled(r, 3.0, Color32::from_black_alpha(190));
    p.circle_filled(pos2(r.left() + 12.0, r.center().y), 4.0, dot);
    p.text(pos2(r.left() + 22.0, r.center().y - 0.5), Align2::LEFT_CENTER, s, sb(11.5), TEXT);
    w
}

/// A picture drawn as large as fits in `r`, keeping its shape, with corners
/// of radius `rad`. Returns where it went.
pub fn picture(ui: &Ui, r: Rect, texture: &TextureHandle, rad: f32) -> Rect {
    let size = texture.size_vec2();
    let fitted = Rect::from_center_size(r.center(), size * (r.width() / size.x).min(r.height() / size.y));
    ui.painter().add(epaint::RectShape::filled(fitted, rad, Color32::WHITE).with_texture(texture.id(), Rect::from_min_max(pos2(0.0, 0.0), pos2(1.0, 1.0))));
    fitted
}

/// A button that looks like a well: for a value you click to change.
pub fn well_button(ui: &Ui, r: Rect, salt: impl Salt, text: &str) -> Response {
    let resp = ui.interact(r, ui.scope_id().with(salt), Sense::click());
    card(ui, r, if resp.hovered() { Color32::from_rgb(36, 36, 36) } else { SUNK });
    ui.painter().text(pos2(r.left() + 14.0, r.center().y - 1.0), Align2::LEFT_CENTER, text, f(13.5), TEXT);
    resp
}

/// A horizontal slider: a dark well with a white fill and thumb.
/// Returns `Some(new_val)` when dragged or clicked.
pub fn slider(ui: &Ui, r: Rect, salt: impl Salt, value: f32, lo: f32, hi: f32) -> Option<f32> {
    let resp = ui.interact(r, ui.scope_id().with(salt), Sense::click_and_drag());
    let span = (hi - lo).max(f32::EPSILON);
    let t = ((value - lo) / span).clamp(0.0, 1.0);
    let y = r.center().y;
    let p = ui.painter();
    p.hline(r.x_range(), y, Stroke::new(3.0, SUNK));
    let x = lerp(r.left()..=r.right(), t);
    p.hline(r.left()..=x, y, Stroke::new(3.0, LIT));
    p.circle_filled(pos2(x, y), if resp.hovered() || resp.dragged() { 6.0 } else { 5.0 }, TEXT);
    resp.interact_pointer_pos().map(|pos| {
        let nt = ((pos.x - r.left()) / r.width().max(1.0)).clamp(0.0, 1.0);
        lo + nt * span
    })
}

/// Like `elide`, but drops the start: the end of a path says more than its drive.
pub fn elide_front(ui: &Ui, s: &str, font: FontId, max_w: f32) -> String {
    if text_w(ui, s, font.clone()) <= max_w {
        return s.to_owned();
    }
    let mut rest: Vec<char> = s.chars().collect();
    while !rest.is_empty() && text_w(ui, &format!("…{}", rest.iter().collect::<String>()), font.clone()) > max_w {
        rest.remove(0);
    }
    format!("…{}", rest.iter().collect::<String>())
}