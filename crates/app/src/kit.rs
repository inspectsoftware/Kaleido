//! Shared look: colours, fonts and the few painted widgets every variant uses.
//! Each widget paints into a rect it is given and reports the click, so a variant
//! owns its whole layout.
//!
//! The look follows the instrument-panel reference video: flat charcoal tiles a few
//! pixels apart on a near-black page, one red accent, dot-matrix numerals, knobs
//! and a white line chart. Colours are sampled from that video.
use eframe::egui::{self, *};
use std::{f32::consts::PI, sync::Arc};

/// What a widget needs to tell itself apart from its neighbours: a `&str` or `(&str, index)`.
pub trait Salt: std::hash::Hash + std::fmt::Debug + Copy {}
impl<T: std::hash::Hash + std::fmt::Debug + Copy> Salt for T {}

pub const BG: Color32 = Color32::from_rgb(17, 17, 17);
/// A tile.
pub const PANEL: Color32 = Color32::from_rgb(47, 47, 47);
/// A group inside a tile.
pub const INSET: Color32 = Color32::from_rgb(40, 40, 40);
/// Hover, selection, chips.
pub const RAISED: Color32 = Color32::from_rgb(64, 64, 64);
/// Wells: things you type or drag in.
pub const SUNK: Color32 = Color32::from_rgb(30, 30, 30);
pub const LINE: Color32 = Color32::from_rgb(66, 66, 66);
pub const TEXT: Color32 = Color32::from_rgb(242, 242, 242);
pub const DIM: Color32 = Color32::from_rgb(158, 158, 158);
pub const FAINT: Color32 = Color32::from_rgb(112, 112, 112);
/// The only colour: live, recording, selected.
pub const ACCENT: Color32 = Color32::from_rgb(237, 58, 12);
/// Space between tiles.
pub const GAP: f32 = 3.0;
/// Corner radius of a tile.
pub const R: f32 = 5.0;

/// Segoe MDL2 Assets glyphs: the icon font that ships with Windows 10 and later.
pub mod ico {
    pub const MONITOR: &str = "\u{E7F4}";
    pub const CAMERA: &str = "\u{E722}";
    pub const VIDEO: &str = "\u{E714}";
    pub const FOLDER: &str = "\u{E838}";
    pub const HISTORY: &str = "\u{E81C}";
    pub const REFRESH: &str = "\u{E72C}";
    pub const DOWN: &str = "\u{E70D}";
    pub const PAUSE: &str = "\u{E769}";
    pub const PLAY: &str = "\u{E768}";
    pub const SEARCH: &str = "\u{E721}";
    pub const STAR: &str = "\u{E734}";
    pub const STAR_FILL: &str = "\u{E735}";
    pub const DELETE: &str = "\u{E74D}";
    pub const CUT: &str = "\u{E8C6}";
    pub const FLAG: &str = "\u{E7C1}";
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
pub fn icon(size: f32) -> FontId {
    FontId::new(size, FontFamily::Name("icons".into()))
}

/// Windows system fonts for text and icons. A missing font falls back to egui's built-in one instead of failing.
pub fn install(ctx: &Context) {
    let mut fonts = FontDefinitions::default();
    let fallback = fonts.families[&FontFamily::Proportional].clone();
    for (name, file, family) in [
        ("ui", "segoeui.ttf", FontFamily::Proportional),
        ("sb", "seguisb.ttf", FontFamily::Name("sb".into())),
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
    ctx.set_visuals(Visuals::dark());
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

pub fn card(ui: &Ui, r: Rect, fill: Color32) {
    ui.painter().rect_filled(r, R, fill);
}

/// A tile with the reference's header: its name on the left, a small grey note on the
/// right. Returns the rect under the header. A `live` tile is one you can operate:
/// it shows the red outline while the pointer is on it.
pub fn tile(ui: &Ui, r: Rect, name: &str, note: &str, live: bool) -> Rect {
    card(ui, r, PANEL);
    let p = ui.painter();
    if live && ui.rect_contains_pointer(r) {
        p.rect_stroke(r, R, Stroke::new(1.0, ACCENT), StrokeKind::Inside);
    }
    p.text(r.left_top() + vec2(12.0, 10.0), Align2::LEFT_TOP, name, sb(12.5), TEXT);
    p.text(r.right_top() + vec2(-12.0, 13.0), Align2::RIGHT_TOP, note, sb(10.0), FAINT);
    Rect::from_min_max(r.left_top() + vec2(12.0, 36.0), r.max - vec2(12.0, 12.0))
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
        Kind::Plain => drop(p.rect(r, R, if resp.hovered() { RAISED } else { PANEL }, Stroke::new(1.0, LINE), StrokeKind::Inside)),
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
    p.rect_filled(r, k, Color32::from_rgb(78, 78, 78).lerp_to_gamma(ACCENT, t));
    let x = egui::lerp(r.left() + k..=r.right() - k, t);
    p.circle_filled(pos2(x, r.center().y), k - 4.0, Color32::WHITE);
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
            ui.painter().rect_filled(cell, R - 2.0, RAISED);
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
    card(ui, r, if resp.hovered() { Color32::from_rgb(36, 36, 36) } else { SUNK });
    let label = elide(ui, opts[sel], f(13.5), r.width() - 44.0);
    let p = ui.painter();
    p.text(pos2(r.left() + 14.0, r.center().y - 1.0), Align2::LEFT_CENTER, label, f(13.5), TEXT);
    p.text(pos2(r.right() - 14.0, r.center().y), Align2::RIGHT_CENTER, ico::DOWN, icon(10.0), DIM);

    let mut open = ui.data(|data| data.get_temp::<bool>(id)).unwrap_or(false) ^ resp.clicked();
    let mut picked = None;
    if open {
        // The list opens under the well, or above it when there is no room below.
        let height = opts.len() as f32 * 30.0 + 8.0;
        let below = r.bottom() + 3.0 + height <= ui.ctx().content_rect().bottom();
        let at = if below { r.left_bottom() + vec2(0.0, 3.0) } else { r.left_top() - vec2(0.0, height + 3.0) };
        let list = Area::new(id.with("list")).order(Order::Foreground).fixed_pos(at).show(ui.ctx(), |ui| {
            Frame::new().fill(SUNK).stroke(Stroke::new(1.0, LINE)).corner_radius(R).inner_margin(3.0).show(ui, |ui| {
                ui.spacing_mut().item_spacing.y = 0.0;
                for (i, option) in opts.iter().enumerate() {
                    let (row, over) = ui.allocate_exact_size(vec2(r.width() - 8.0, 30.0), Sense::click());
                    if over.hovered() || i == sel {
                        ui.painter().rect_filled(row, R - 2.0, if over.hovered() { RAISED } else { PANEL });
                    }
                    ui.painter().text(row.left_center() + vec2(11.0, -1.0), Align2::LEFT_CENTER, *option, f(13.5), TEXT);
                    if over.clicked() {
                        picked = Some(i);
                    }
                }
            });
        });
        // A pick closes it, and so does a click anywhere else.
        let elsewhere = ui.input(|i| i.pointer.any_click()) && !resp.clicked() && !list.response.contains_pointer();
        open = picked.is_none() && !elsewhere && !ui.input(|i| i.key_pressed(Key::Escape));
    }
    ui.data_mut(|data| data.insert_temp(id, open));
    picked
}
pub fn tabs(ui: &Ui, r: Rect, salt: impl Salt, names: &[&str], sel: usize) -> Option<usize> {
    // Each tab as wide as its name, the room left over shared out; with too
    // many names for the row, the type gets smaller before any is cut.
    let mut size = 14.0;
    let widths = |size: f32| names.iter().map(|n| text_w(ui, n, f(size))).collect::<Vec<f32>>();
    while size > 11.0 && widths(size).iter().sum::<f32>() + 16.0 * names.len() as f32 > r.width() {
        size -= 0.5;
    }
    let texts = widths(size);
    let spare = ((r.width() - texts.iter().sum::<f32>()) / names.len() as f32).max(0.0);
    let (mut x, mut hit) = (r.left(), None);
    for (i, n) in names.iter().enumerate() {
        let cell = Rect::from_min_size(pos2(x, r.top()), vec2(texts[i] + spare, r.height()));
        x += texts[i] + spare;
        let resp = ui.interact(cell, ui.scope_id().with((salt, i)), Sense::click());
        if resp.clicked() {
            hit = Some(i);
        }
        if i == sel {
            ui.painter().rect_filled(cell.shrink2(vec2(1.5, 0.0)), R, RAISED);
        }
        let fg = if i == sel || resp.hovered() { TEXT } else { DIM };
        ui.painter().text(cell.center() - vec2(0.0, 1.0), Align2::CENTER_CENTER, n, f(size), fg);
    }
    hit
}

/// The reference's rotary knob: a ring of dots, a red tick at the value and a grey
/// pointer on the cap. Drag up or right to turn it. Returns the new value (0 to 1)
/// while it is being turned.
pub fn knob(ui: &Ui, c: Pos2, radius: f32, salt: impl Salt, value: f32) -> Option<f32> {
    let resp = ui.interact(Rect::from_center_size(c, Vec2::splat(radius * 2.0 + 20.0)), ui.scope_id().with(salt), Sense::drag());
    // Three quarters of a turn, from lower left round the top to lower right.
    let dir = |v: f32| Vec2::angled((0.75 + 1.5 * v) * PI);
    let p = ui.painter();
    for i in 0..=30 {
        p.circle_filled(c + (radius + 7.0) * dir(i as f32 / 30.0), 0.6, FAINT);
    }
    let at = dir(value);
    p.line_segment([c + (radius + 4.5) * at, c + (radius + 10.0) * at], Stroke::new(1.5, ACCENT));
    p.circle_filled(c + vec2(0.0, 3.0), radius + 1.0, Color32::from_black_alpha(70));
    p.circle_filled(c, radius, Color32::BLACK);
    p.circle_filled(c, radius - 2.0, Color32::from_rgb(44, 44, 44));
    p.line_segment([c + radius * 0.42 * at, c + radius * 0.7 * at], Stroke::new(3.0, Color32::from_gray(150)));
    let turn = resp.drag_delta().x - resp.drag_delta().y;
    resp.dragged().then(|| (value + turn / 160.0).clamp(0.0, 1.0))
}

/// The reference's line chart: a white line over a faint grid and fill, a dot on the
/// newest value, the range at the right. `values` run oldest to newest.
pub fn chart(ui: &Ui, r: Rect, values: &[f32]) {
    let p = ui.painter();
    let (lo, hi) = values.iter().fold((f32::MAX, f32::MIN), |(lo, hi), &v| (lo.min(v), hi.max(v)));
    // Show at least a tenth of the top value, or a steady line looks like noise.
    let lo = lo.min(hi - (hi.abs() * 0.1).max(1.0));
    let plot = Rect::from_min_max(r.min, pos2(r.right() - 26.0, r.max.y));
    for i in 0..=2 {
        p.hline(r.x_range(), plot.top() + plot.height() * i as f32 / 2.0, Stroke::new(1.0, Color32::from_white_alpha(7)));
    }
    for i in 1..=3 {
        p.vline(plot.left() + plot.width() * i as f32 / 4.0, plot.y_range(), Stroke::new(1.0, Color32::from_white_alpha(5)));
    }
    let span = (hi - lo).max(f32::EPSILON);
    let inner = plot.shrink2(vec2(0.0, 5.0));
    let line: Vec<Pos2> = values
        .iter()
        .enumerate()
        .map(|(i, v)| pos2(plot.left() + plot.width() * i as f32 / (values.len() - 1).max(1) as f32, inner.bottom() - inner.height() * (v - lo) / span))
        .collect();
    let mut fill = Mesh::default();
    for (i, &pt) in line.iter().enumerate() {
        fill.colored_vertex(pt, Color32::from_white_alpha(22));
        fill.colored_vertex(pos2(pt.x, plot.bottom()), Color32::TRANSPARENT);
        if i > 0 {
            let j = 2 * i as u32;
            fill.add_triangle(j - 2, j - 1, j);
            fill.add_triangle(j - 1, j, j + 1);
        }
    }
    p.add(Shape::mesh(fill));
    if let Some(&end) = line.last() {
        p.line(line, Stroke::new(1.5, TEXT));
        p.circle_filled(end, 6.0, Color32::from_white_alpha(28));
        p.circle_filled(end, 2.5, TEXT);
    }
    p.text(r.right_top(), Align2::RIGHT_TOP, format!("{hi:.0}"), f(10.0), FAINT);
    p.text(r.right_bottom(), Align2::RIGHT_BOTTOM, format!("{lo:.0}"), f(10.0), FAINT);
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

/// A picture drawn as large as fits in `r`, keeping its shape. Returns where it went.
pub fn picture(ui: &Ui, r: Rect, texture: &TextureHandle) -> Rect {
    let size = texture.size_vec2();
    let fitted = Rect::from_center_size(r.center(), size * (r.width() / size.x).min(r.height() / size.y));
    ui.painter().image(texture.id(), fitted, Rect::from_min_max(pos2(0.0, 0.0), pos2(1.0, 1.0)), Color32::WHITE);
    fitted
}

/// A level meter: a thin white bar, `level` from 0 to 1.
pub fn meter(ui: &Ui, r: Rect, level: f32) {
    let p = ui.painter();
    p.rect_filled(r, r.height() / 2.0, SUNK);
    // Loudness is heard in decibels: show -48 dB to 0 dB across the bar.
    let shown = ((20.0 * level.max(1e-6).log10() + 48.0) / 48.0).clamp(0.0, 1.0);
    if shown > 0.0 {
        p.rect_filled(Rect::from_min_size(r.min, vec2(r.width() * shown, r.height())), r.height() / 2.0, if level >= 0.99 { ACCENT } else { TEXT });
    }
}

/// A button that looks like a well: for a value you click to change.
pub fn well_button(ui: &Ui, r: Rect, salt: impl Salt, text: &str) -> Response {
    let resp = ui.interact(r, ui.scope_id().with(salt), Sense::click());
    card(ui, r, if resp.hovered() { Color32::from_rgb(36, 36, 36) } else { SUNK });
    ui.painter().text(pos2(r.left() + 14.0, r.center().y - 1.0), Align2::LEFT_CENTER, text, f(13.5), TEXT);
    resp
}

/// A horizontal slider styled as a dark well with an accent fill and white thumb.
/// Returns `Some(new_val)` when dragged or clicked.
pub fn slider(ui: &Ui, r: Rect, salt: impl Salt, value: f32, lo: f32, hi: f32) -> Option<f32> {
    let resp = ui.interact(r, ui.scope_id().with(salt), Sense::click_and_drag());
    let span = (hi - lo).max(f32::EPSILON);
    let t = ((value - lo) / span).clamp(0.0, 1.0);
    let y = r.center().y;
    let p = ui.painter();
    p.hline(r.x_range(), y, Stroke::new(3.0, SUNK));
    let x = lerp(r.left()..=r.right(), t);
    p.hline(r.left()..=x, y, Stroke::new(3.0, ACCENT));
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