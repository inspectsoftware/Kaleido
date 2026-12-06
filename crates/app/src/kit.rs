//! Shared look: colours, fonts and the few painted widgets every surface uses.
//! Each widget paints into a rect it is given and reports the click, so a surface
//! owns its whole layout.
//!
//! The look is a bento grid in Kaleido Suite's greys: rounded cards of a lighter grey,
//! shaded from the top, set 10 points apart on a flat ground, and steps of lighter grey
//! for what sits in a card. One card on a page may glow teal.
//! Teal is what is on or chosen; white is only the one button that matters most. Red
//! is only a recording or a stream in progress and what went wrong; four quiet kind
//! colours tell clips, recordings, screenshots and streams apart.
use eframe::egui::{self, *};
use std::sync::Arc;

/// The corner of a card.
pub const ROUND: f32 = 12.0;

/// What a widget needs to tell itself apart from its neighbours: a `&str` or `(&str, index)`.
pub trait Salt: std::hash::Hash + std::fmt::Debug + Copy {}
impl<T: std::hash::Hash + std::fmt::Debug + Copy> Salt for T {}

/// The ground, under every tray.
pub const GROUND: Color32 = Color32::from_rgb(0x17, 0x17, 0x17);
/// A tray.
pub const SURFACE: Color32 = Color32::from_rgb(0x25, 0x25, 0x25);
/// A button, and a hovered row in a tray.
pub const RAISED: Color32 = Color32::from_rgb(0x30, 0x30, 0x30);
/// What is chosen in a tray, and a hovered button.
pub const NESTED: Color32 = Color32::from_rgb(0x38, 0x38, 0x38);
/// A button held down.
pub const PRESSED: Color32 = Color32::from_rgb(0x42, 0x42, 0x42);
/// Wells: things you type or drag in, and the ground of a segmented choice.
pub const WELL: Color32 = Color32::from_rgb(0x1a, 0x1a, 0x1a);
pub const TEXT: Color32 = Color32::from_rgb(0xe8, 0xe8, 0xe8);
pub const MUTED: Color32 = Color32::from_rgb(0xa0, 0xa0, 0xa0);
pub const FAINT: Color32 = Color32::from_rgb(0x92, 0x92, 0x92);
/// A tray's edge, and the rules inside one: white at a low alpha, so it reads the same on any grey.
pub const STROKE: Color32 = Color32::from_rgba_premultiplied(17, 17, 17, 17);
/// A menu's edge, and the separators between buttons.
pub const STROKE_HI: Color32 = Color32::from_rgba_premultiplied(36, 36, 36, 36);
/// Menus, above every tray.
pub const MENU: Color32 = Color32::from_rgb(0x2b, 0x2b, 0x2b);
/// A recording or a stream in progress, and what went wrong. Nothing else.
pub const RED: Color32 = Color32::from_rgb(255, 59, 70);
/// The kinds of file and what makes them, each shown as a small dot.
pub const CLIP: Color32 = Color32::from_rgb(92, 182, 255);
pub const REC: Color32 = Color32::from_rgb(79, 209, 161);
pub const SHOT: Color32 = Color32::from_rgb(242, 193, 78);
pub const STREAM: Color32 = Color32::from_rgb(255, 143, 179);
/// The fill of an open page's cell in the top bar, and its edge.
pub const TEAL_ON: Color32 = Color32::from_rgb(0x20, 0x32, 0x2f);
pub const TEAL_EDGE: Color32 = Color32::from_rgb(0x2d, 0x6a, 0x61);
/// A chosen row in a list: a teal grey.
pub const ROW_ON: Color32 = Color32::from_rgb(0x27, 0x2e, 0x2d);

pub const CORNER: f32 = 8.0;

/// Type sizes: running text, small print (notes, keys, stats) and a page's heading.
pub const BODY: f32 = 13.0;
pub const SMALL: f32 = 12.0;
pub const HEADING: f32 = 20.0;

pub const SUNK: Color32 = WELL;
pub const LIFTED: Color32 = NESTED;
pub const FLOAT: Color32 = MENU;
/// Dialogs over the dimmed window.
pub const MODAL: Color32 = SURFACE;
pub const BORDER_HI: Color32 = Color32::from_rgba_premultiplied(36, 36, 36, 36);
pub const LINE: Color32 = Color32::from_rgba_premultiplied(24, 24, 24, 24);
pub const DIM: Color32 = MUTED;
/// On, live, chosen: teal.
pub const LIT: Color32 = Color32::from_rgb(0x3f, 0xb8, 0xa5);
/// The one white button: what matters most.
pub const PRIMARY: Color32 = Color32::from_rgb(244, 244, 245);
/// Dark text on a teal or white fill.
pub const INK: Color32 = Color32::from_rgb(12, 12, 13);
pub const ACCENT: Color32 = RED;
/// Space between tiles.
pub const GAP: f32 = 3.0;

/// Segoe MDL2 Assets glyphs: the icon font that ships with Windows 10 and later.
pub mod ico {
    pub const MONITOR: &str = "\u{E7F4}";
    pub const CAMERA: &str = "\u{E722}";
    pub const VIDEO: &str = "\u{E714}";
    pub const FOLDER: &str = "\u{E838}";
    pub const DOWN: &str = "\u{E70D}";
    pub const PLAY: &str = "\u{E768}";
    pub const PAUSE: &str = "\u{E769}";
    pub const VOLUME: &str = "\u{E767}";
    pub const COPY: &str = "\u{E8C8}";
    pub const CROP: &str = "\u{E7A8}";
    pub const SEARCH: &str = "\u{E721}";
    pub const STAR: &str = "\u{E734}";
    pub const STAR_FILL: &str = "\u{E735}";
    pub const DELETE: &str = "\u{E74D}";
    pub const CUT: &str = "\u{E8C6}";
    pub const CHECK: &str = "\u{E73E}";
    pub const CLOSE: &str = "\u{E711}";
    pub const BOOKMARK: &str = "\u{E7C1}";
    pub const SAVE: &str = "\u{E74E}";
    pub const LOCK: &str = "\u{E72E}";
    pub const SHARE: &str = "\u{E72D}";
    pub const GAME: &str = "\u{E7FC}";
    pub const POP_OUT: &str = "\u{E8A7}";
    pub const ON_AIR: &str = "\u{E93E}";
    pub const LAYERS: &str = "\u{E81E}";
    pub const TAG: &str = "\u{E8EC}";
    pub const EDIT: &str = "\u{E70F}";
    pub const ADD: &str = "\u{E710}";
    /// Not a glyph: `button` paints a red record dot for this.
    pub const DOT: &str = "dot";
}

pub fn f(size: f32) -> FontId {
    FontId::proportional(size)
}
pub fn sb(size: f32) -> FontId {
    FontId::new(size, FontFamily::Name("sb".into()))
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
    (visuals.window_corner_radius, visuals.menu_corner_radius) = (CornerRadius::same(CORNER as u8), CornerRadius::same(CORNER as u8));
    let widgets = &mut visuals.widgets;
    for look in [&mut widgets.noninteractive, &mut widgets.inactive, &mut widgets.hovered, &mut widgets.active, &mut widgets.open] {
        look.corner_radius = CornerRadius::same(CORNER as u8);
    }
    ctx.set_visuals(visuals);
}

/// A length as "1:12", or "1:30:12" from an hour up.
pub fn mmss(secs: u32) -> String {
    match secs / 3600 {
        0 => format!("{}:{:02}", secs / 60, secs % 60),
        hours => format!("{hours}:{:02}:{:02}", secs / 60 % 60, secs % 60),
    }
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
pub fn outline(p: &Painter, r: Rect, w: f32, c: Color32) {
    p.rect_stroke(r, CORNER, Stroke::new(w.max(1.0 / p.pixels_per_point()), c), StrokeKind::Inside);
}

/// What is open or chosen: a lighter fill and a teal outline round it.
pub fn framed(p: &Painter, r: Rect) {
    p.rect_filled(r, CORNER, RAISED);
    outline(p, r, 1.5, LIT);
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
    ui.painter().rect_filled(r, CORNER, fill);
}

/// A card of the grid: grey, a shade lighter at the top, with a faint edge.
pub fn panel(p: &Painter, r: Rect) {
    shaded(p, r, Shade::Card);
    p.rect_stroke(r, ROUND, Stroke::new(1.0f32.max(1.0 / p.pixels_per_point()), STROKE_HI), StrokeKind::Inside);
}

/// The one card on a page that glows: teal rising from its lower left into the grey.
pub fn glow_panel(p: &Painter, r: Rect) {
    shaded(p, r, Shade::Glow);
    p.rect_stroke(r, ROUND, Stroke::new(1.0f32.max(1.0 / p.pixels_per_point()), Color32::from_rgba_premultiplied(30, 64, 58, 70)), StrokeKind::Inside);
}

#[derive(Clone, Copy, PartialEq, Eq, Hash, Debug)]
enum Shade {
    Card,
    Glow,
}

fn shaded(p: &Painter, r: Rect, shade: Shade) {
    let (ctx, id) = (p.ctx(), Id::NULL.with(("kit-shade", shade)));
    let texture = ctx.data(|data| data.get_temp::<TextureHandle>(id)).unwrap_or_else(|| {
        let made = ctx.load_texture(format!("{shade:?}"), shade_image(shade), TextureOptions::LINEAR);
        ctx.data_mut(|data| data.insert_temp(id, made.clone()));
        made
    });
    p.add(epaint::RectShape::filled(r, ROUND, Color32::WHITE).with_texture(texture.id(), Rect::from_min_max(Pos2::ZERO, pos2(1.0, 1.0))));
}

fn shade_image(shade: Shade) -> ColorImage {
    let mix = |a: Color32, b: Color32, t: f32| Color32::from_rgb(lerp(a.r() as f32..=b.r() as f32, t) as u8, lerp(a.g() as f32..=b.g() as f32, t) as u8, lerp(a.b() as f32..=b.b() as f32, t) as u8);
    let (top, bottom) = (Color32::from_rgb(0x27, 0x27, 0x27), Color32::from_rgb(0x23, 0x23, 0x23));
    let side = 64;
    let pixels = (0..side * side)
        .map(|i| {
            let (x, y) = ((i % side) as f32 / (side - 1) as f32, (i / side) as f32 / (side - 1) as f32);
            let grey = mix(top, bottom, y);
            match shade {
                Shade::Card => grey,
                Shade::Glow => {
                    let d = (((x - 0.15) * 0.8).powi(2) + (y - 1.05).powi(2)).sqrt();
                    let lit = (1.0 - d / 1.05).clamp(0.0, 1.0).powf(1.6);
                    mix(Color32::from_rgb(0x1d, 0x1f, 0x1f), Color32::from_rgb(0x1f, 0x6e, 0x61), lit)
                }
            }
        })
        .collect();
    ColorImage::new([side, side], pixels)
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
            p.rect_filled(r, CORNER, if resp.hovered() { LIFTED } else { RAISED });
            outline(p, r, 1.0, BORDER_HI);
        }
        Kind::Ghost if resp.hovered() => drop(p.rect_filled(r, CORNER, RAISED)),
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
        ui.painter().rect_filled(r.shrink2(vec2(0.0, (r.height() - 28.0).max(0.0) / 2.0)), CORNER, RAISED);
    }
    ui.painter().text(r.center(), Align2::CENTER_CENTER, glyph, icon(15.0), if resp.hovered() { TEXT } else { DIM });
    resp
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
        p.rect_stroke(r, k, Stroke::new(1.0, BORDER_HI), StrokeKind::Inside);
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
    card(ui, r, WELL);
    let (mut x, mut hit) = (r.left() + 3.0, None);
    for (i, o) in opts.iter().enumerate() {
        let w = text_w(ui, o, f(13.0)) + 22.0;
        let cell = Rect::from_min_size(pos2(x, r.top() + 3.0), vec2(w, r.height() - 6.0));
        let resp = ui.interact(cell, ui.scope_id().with((salt, i)), Sense::click());
        if resp.clicked() {
            hit = Some(i);
        }
        if i == sel {
            framed(ui.painter(), cell);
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
    ui.painter().rect_filled(r, CORNER, if resp.hovered() { RAISED } else { WELL });
    outline(ui.painter(), r, 1.0, STROKE_HI);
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
            Frame::new().fill(FLOAT).stroke(Stroke::new(1.0f32.max(1.0 / ui.pixels_per_point()), BORDER_HI)).corner_radius(CORNER).inner_margin(3.0).show(ui, |ui| {
                ui.spacing_mut().item_spacing.y = 0.0;
                for (i, option) in opts.iter().enumerate() {
                    let (row, over) = ui.allocate_exact_size(vec2(width, 30.0), Sense::click());
                    if over.hovered() || i == sel {
                        ui.painter().rect_filled(row, CORNER, if over.hovered() { LIFTED } else { RAISED });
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
    p.rect_filled(track, CORNER, WELL);
    p.rect_filled(Rect::from_min_max(track.min, pos2(x, track.max.y)), CORNER, LIT);
    let hot = resp.hovered() || resp.dragged();
    p.circle_filled(pos2(x, track.center().y), if hot { 7.0 } else { 6.0 }, TEXT);
    (picked != sel).then_some(picked)
}

/// Dark tag with a status dot, for overlays on video. Returns its width.
pub fn badge(ui: &Ui, at: Pos2, dot: Color32, s: &str) -> f32 {
    let w = text_w(ui, s, sb(11.5)) + 32.0;
    let r = Rect::from_min_size(at, vec2(w, 24.0));
    let p = ui.painter();
    p.rect_filled(r, CORNER, Color32::from_black_alpha(190));
    p.circle_filled(pos2(r.left() + 12.0, r.center().y), 4.0, dot);
    p.text(pos2(r.left() + 22.0, r.center().y - 0.5), Align2::LEFT_CENTER, s, sb(11.5), TEXT);
    w
}

/// A picture drawn as large as fits in `r`, keeping its shape. Returns where it went.
pub fn picture(ui: &Ui, r: Rect, texture: &TextureHandle) -> Rect {
    let size = texture.size_vec2();
    let fitted = Rect::from_center_size(r.center(), size * (r.width() / size.x).min(r.height() / size.y));
    ui.painter().add(epaint::RectShape::filled(fitted, CORNER, Color32::WHITE).with_texture(texture.id(), Rect::from_min_max(pos2(0.0, 0.0), pos2(1.0, 1.0))));
    fitted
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
/// The ground under the trays: flat grey.
pub fn canvas(p: &Painter, r: Rect) {
    p.rect_filled(r, 0.0, GROUND);
}

/// A tray: a panel with its title at the top, after a small dot of `mark` when that is a kind's colour,
/// and `note` quiet at the right of that line ("" for none). Returns the rect
/// under the title line, inset 8 points from the tray's edges.
pub fn tray(p: &Painter, r: Rect, mark: Color32, title: &str, note: &str) -> Rect {
    Head { mark, title, note, ..Head::default() }.draw(p, r).0
}

/// A tray's title line, for a tray with more on it than `tray` draws: the note
/// right after the title (`lead`) instead of at the right, `room` points kept
/// at the right for the tray's own actions, and a lower line (`slim`).
#[derive(Clone, Copy)]
pub struct Head<'a> {
    pub mark: Color32,
    pub title: &'a str,
    pub note: &'a str,
    pub lead: bool,
    pub room: f32,
    pub slim: bool,
}

impl Default for Head<'_> {
    fn default() -> Self {
        Head { mark: TEXT, title: "", note: "", lead: false, room: 0.0, slim: false }
    }
}

impl Head<'_> {
    /// The middle of the title line, from the tray's top.
    pub fn line(&self) -> f32 {
        if self.slim { 19.0 } else { 25.0 }
    }

    /// Draws the tray. Returns the rect under the title line, inset 8 points
    /// from the tray's edges, and where the note went.
    pub fn draw(&self, p: &Painter, r: Rect) -> (Rect, Rect) {
        panel(p, r);
        let y = r.top() + self.line();
        let kind = self.mark != TEXT && self.mark != MUTED;
        if kind {
            p.circle_filled(pos2(r.left() + 17.5, y), 3.5, self.mark);
        }
        let title_at = pos2(r.left() + if kind { 30.0 } else { 16.0 }, y);
        let title = p.text(title_at, Align2::LEFT_CENTER, self.title, sb(14.0), TEXT);
        let end = r.right() - 14.0 - if self.room > 0.0 { self.room + 4.0 } else { 0.0 };
        let mut note_at = Rect::from_min_size(pos2(end, y), Vec2::ZERO);
        if !self.note.is_empty() {
            let note = elide_on(p, self.note, f(SMALL), end - title.right() - 12.0);
            note_at = if self.lead {
                p.text(pos2(title.right() + 10.0, y), Align2::LEFT_CENTER, note, f(SMALL), FAINT)
            } else {
                p.text(pos2(end, y), Align2::RIGHT_CENTER, note, f(SMALL), FAINT)
            };
        }
        let top = if self.slim { 37.0 } else { 42.0 };
        (Rect::from_min_max(pos2(r.left() + 8.0, r.top() + top), r.max - vec2(8.0, 8.0)), note_at)
    }
}

/// A switch, white with a dark knob when on. Returns its click.
pub fn switch(ui: &Ui, r: Rect, salt: impl Salt, on: bool) -> Response {
    let resp = ui.interact(r, ui.scope_id().with(("switch", salt)), Sense::click());
    if resp.hovered() {
        ui.ctx().set_cursor_icon(CursorIcon::PointingHand);
    }
    switch_look(ui.painter(), r, on, resp.hovered());
    resp
}

/// How a switch looks: a teal pill with a dark knob when on, a grey one with a grey knob off.
pub fn switch_look(p: &Painter, r: Rect, on: bool, hot: bool) {
    let k = r.height() / 2.0;
    p.rect_filled(r, k, if on { LIT } else if hot { NESTED } else { RAISED });
    if !on {
        p.rect_stroke(r, k, Stroke::new(1.0f32.max(1.0 / p.pixels_per_point()), STROKE_HI), StrokeKind::Inside);
    }
    let x = if on { r.right() - k } else { r.left() + k };
    p.circle_filled(pos2(x, r.center().y), k - 4.0, if on { INK } else { FAINT });
}

pub const SWITCH: Vec2 = vec2(32.0, 18.0);

/// A slider along `count` steps, `at` the one chosen: a thin track, white up to
/// a square handle. A drag or a click picks the nearest step. Returns it when it changes.
pub fn slider(ui: &Ui, r: Rect, salt: impl Salt, count: usize, at: usize) -> Option<usize> {
    let resp = ui.interact(r, ui.scope_id().with(("slider", salt)), Sense::click_and_drag());
    let last = count.saturating_sub(1).max(1);
    let track = Rect::from_min_max(pos2(r.left() + 7.0, r.center().y - 2.0), pos2(r.right() - 7.0, r.center().y + 2.0));
    let mut picked = at.min(last);
    if let Some(pointer) = resp.interact_pointer_pos() {
        picked = (((pointer.x - track.left()) / track.width()).clamp(0.0, 1.0) * last as f32).round() as usize;
    }
    if resp.hovered() || resp.dragged() {
        ui.ctx().set_cursor_icon(CursorIcon::PointingHand);
    }
    let p = ui.painter();
    let x = lerp(track.left()..=track.right(), picked as f32 / last as f32);
    p.rect_filled(track.expand2(vec2(7.0, 0.0)), CORNER, WELL);
    p.rect_filled(Rect::from_min_max(pos2(r.left(), track.top()), pos2(x, track.bottom())), CORNER, LIT);
    p.circle_filled(pos2(x, track.center().y), if resp.hovered() || resp.dragged() { 7.0 } else { 6.0 }, TEXT);
    (picked != at).then_some(picked)
}

/// A level from 0 to 1 as a bar in a dark well, and a white tick at `mark` (0 to 1) when there is one.
pub fn meter(p: &Painter, r: Rect, level: f32, mark: Option<f32>) {
    p.rect_filled(r, CORNER, WELL);
    if level > 0.0 {
        p.rect_filled(Rect::from_min_size(r.min, vec2(r.width() * level.clamp(0.0, 1.0), r.height())), CORNER, LIT);
    }
    if let Some(mark) = mark {
        let x = r.left() + (r.width() - 2.0) * mark.clamp(0.0, 1.0);
        p.rect_filled(Rect::from_min_size(pos2(x, r.top()), vec2(2.0, r.height())), CORNER, TEXT);
    }
}

/// The width of `choice` with these options, `pad` points either side of each word.
pub fn choice_w(ui: &Ui, opts: &[&str], pad: f32, inset: f32) -> f32 {
    opts.iter().map(|o| text_w(ui, o, f(SMALL)) + 2.0 * pad).sum::<f32>() + 2.0 * (opts.len().saturating_sub(1)) as f32 + 2.0 * inset
}

/// Options side by side in a well, the chosen one raised: `r` as wide as
/// `choice_w`, the options `inset` from its edges. Returns the one clicked.
pub fn choice(ui: &Ui, r: Rect, salt: impl Salt, opts: &[&str], sel: Option<usize>, pad: f32, inset: f32) -> Option<usize> {
    let p = ui.painter();
    let cell_h = r.height() - 2.0 * inset;
    p.rect_filled(r, CORNER, WELL);
    let (mut x, mut clicked) = (r.left() + inset, None);
    for (i, o) in opts.iter().enumerate() {
        let cell = Rect::from_min_size(pos2(x, r.top() + inset), vec2(text_w(ui, o, f(SMALL)) + 2.0 * pad, cell_h));
        let resp = ui.interact(cell, ui.scope_id().with(("choice", salt, i)), Sense::click());
        let on = sel == Some(i);
        if on {
            framed(p, cell);
        } else if resp.hovered() {
            p.rect_filled(cell, CORNER, RAISED);
        }
        if on || resp.hovered() {
            ui.ctx().set_cursor_icon(CursorIcon::PointingHand);
        }
        p.text(cell.center() - vec2(0.0, 1.0), Align2::CENTER_CENTER, *o, f(SMALL), if on || resp.hovered() { TEXT } else { MUTED });
        if resp.clicked() {
            clicked = Some(i);
        }
        x = cell.right() + 2.0;
    }
    clicked
}

/// A raised button: an icon ("" for none) and words, or a ghost one that shows
/// only when hovered. `width` gives the room it needs.
pub fn action(ui: &Ui, r: Rect, salt: impl Salt, glyph: &str, words: &str, ghost: bool) -> Response {
    let resp = ui.interact(r, ui.scope_id().with(("action", salt)), Sense::click());
    let (hot, held) = (resp.hovered(), resp.is_pointer_button_down_on());
    if hot {
        ui.ctx().set_cursor_icon(CursorIcon::PointingHand);
    }
    let p = ui.painter();
    let fill = match (ghost, hot, held) {
        (_, _, true) => PRESSED,
        (false, true, _) => NESTED,
        (false, false, _) => RAISED,
        (true, true, _) => RAISED,
        (true, false, _) => Color32::TRANSPARENT,
    };
    p.rect_filled(r, CORNER, fill);
    if !ghost {
        outline(p, r, 1.0, STROKE_HI);
    }
    let fg = if ghost && !hot { MUTED } else { TEXT };
    let w = action_w(ui, glyph, words) - 24.0;
    let mut x = if words.is_empty() { r.center().x - 7.0 } else { r.center().x - w / 2.0 };
    if !glyph.is_empty() {
        p.text(pos2(x + 7.0, r.center().y), Align2::CENTER_CENTER, glyph, icon(14.0), fg);
        x += 21.0;
    }
    if !words.is_empty() {
        p.text(pos2(x, r.center().y - 1.0), Align2::LEFT_CENTER, words, f(BODY), fg);
    }
    resp
}

pub fn action_w(ui: &Ui, glyph: &str, words: &str) -> f32 {
    let glyph_w = if glyph.is_empty() { 0.0 } else if words.is_empty() { 14.0 } else { 21.0 };
    24.0 + glyph_w + if words.is_empty() { 0.0 } else { text_w(ui, words, f(BODY)) }
}

/// A small chip of a value: quiet words, then the value in white ("" for either).
/// `on` turns it white, for a switch that is on.
pub fn tag(ui: &Ui, r: Rect, salt: impl Salt, quiet: &str, value: &str, on: bool) -> Response {
    let resp = ui.interact(r, ui.scope_id().with(("tag", salt)), Sense::click());
    if resp.hovered() {
        ui.ctx().set_cursor_icon(CursorIcon::PointingHand);
    }
    let p = ui.painter();
    if on {
        framed(p, r);
    } else {
        p.rect_filled(r, CORNER, if resp.hovered() { NESTED } else { RAISED });
    }
    let (soft, strong) = (MUTED, TEXT);
    let mut x = r.left() + (r.width() - tag_w(ui, quiet, value)) / 2.0 + 8.0;
    if !quiet.is_empty() {
        x = p.text(pos2(x, r.center().y - 1.0), Align2::LEFT_CENTER, quiet, f(SMALL), soft).right() + 5.0;
    }
    if !value.is_empty() {
        p.text(pos2(x, r.center().y - 1.0), Align2::LEFT_CENTER, value, sb(SMALL), strong);
    }
    resp
}

pub fn tag_w(ui: &Ui, quiet: &str, value: &str) -> f32 {
    let gap = if quiet.is_empty() || value.is_empty() { 0.0 } else { 5.0 };
    16.0 + text_w(ui, quiet, f(SMALL)) + gap + text_w(ui, value, sb(SMALL))
}

/// A tag on a picture: dark, with a dot, an icon or neither before its words
/// and a number after them. `right` anchors it by its top right corner.
pub fn label(p: &Painter, at: Pos2, right: bool, dot_of: Option<Color32>, glyph: &str, words: &str, number: &str, fg: Color32) -> Rect {
    let w = |s: &str, font: FontId| if s.is_empty() { 0.0 } else { p.layout_no_wrap(s.to_owned(), font, TEXT).size().x + 7.0 };
    let lead = if dot_of.is_some() { 14.0 } else if glyph.is_empty() { 0.0 } else { 21.0 };
    let width = 20.0 + lead + w(words, f(SMALL)) + w(number, din(SMALL)) - 7.0;
    let r = if right { Rect::from_min_size(pos2(at.x - width, at.y), vec2(width, 26.0)) } else { Rect::from_min_size(at, vec2(width, 26.0)) };
    p.rect_filled(r, CORNER, Color32::from_rgba_unmultiplied(6, 6, 7, 200));
    let (mut x, y) = (r.left() + 10.0, r.center().y);
    if let Some(c) = dot_of {
        dot(p, pos2(x + 3.5, y), c);
    } else if !glyph.is_empty() {
        p.text(pos2(x + 7.0, y), Align2::CENTER_CENTER, glyph, icon(13.0), fg);
    }
    x += lead;
    if !words.is_empty() {
        x = p.text(pos2(x, y - 1.0), Align2::LEFT_CENTER, words, f(SMALL), fg).right() + 7.0;
    }
    if !number.is_empty() {
        num(p, pos2(x, y), Align2::LEFT_CENTER, number, SMALL, TEXT);
    }
    r
}

/// A line that holds buttons, sunk into the card it sits in.
pub fn trayline(p: &Painter, r: Rect) {
    p.rect_filled(r, CORNER, WELL);
    outline(p, r, 1.0, STROKE);
}

/// A small action in bold words, its right edge at `right`, such as a tray's "All settings".
pub fn link(ui: &Ui, right: Pos2, salt: impl Salt, label: &str) -> Response {
    let w = text_w(ui, label, sb(SMALL)) + 12.0;
    let r = Rect::from_min_size(pos2(right.x - w, right.y - 12.0), vec2(w, 24.0));
    let resp = ui.interact(r, ui.scope_id().with(salt), Sense::click());
    if resp.hovered() {
        ui.painter().rect_filled(r, CORNER, NESTED);
        ui.ctx().set_cursor_icon(CursorIcon::PointingHand);
    }
    ui.painter().text(r.center(), Align2::CENTER_CENTER, label, sb(SMALL), TEXT);
    resp
}

/// The colour of the dot that marks a kind of file.
pub fn kind_colour(kind: crate::state::FileKind) -> Color32 {
    match kind {
        crate::state::FileKind::Clip => CLIP,
        crate::state::FileKind::Recording => REC,
        crate::state::FileKind::Screenshot => SHOT,
    }
}

/// The small round mark of a kind or a state, 7 points across: the one round thing in the look.
pub fn dot(p: &Painter, c: Pos2, color: Color32) {
    p.circle_filled(c, 3.5, color);
}

/// A plus, or a minus where `plus` is false, in the middle of the button `r`: two
/// lines or one, 1.5 points thick and three sevenths of `r` long, on whole pixels so
/// that it is sharp and exactly centred at every zoom, as a glyph is not.
pub fn sign(p: &Painter, r: Rect, plus: bool, color: Color32) {
    let ppp = p.pixels_per_point();
    let [left, top, right, bottom] = [r.left(), r.top(), r.right(), r.bottom()].map(|edge| (edge * ppp).round());
    let (w, h) = (right - left, bottom - top);
    let like = |points: f32, across: f32| {
        let pixels = (points * ppp).round().max(1.0);
        if (pixels - across).rem_euclid(2.0) == 0.0 { pixels } else { pixels + 1.0 }
    };
    let centre = pos2(left + right, top + bottom) / 2.0;
    let bar = |size: Vec2| Rect::from_center_size(centre, size).min.to_vec2() / ppp;
    let lines = [vec2(like(r.width() * 3.0 / 7.0, w), like(1.5, h))].into_iter().chain(plus.then(|| vec2(like(1.5, w), like(r.height() * 3.0 / 7.0, h))));
    for size in lines {
        p.rect_filled(Rect::from_min_size(bar(size).to_pos2(), size / ppp), 0.0, color);
    }
}

/// The hollow mark of something off.
pub fn ring(p: &Painter, c: Pos2) {
    p.circle_stroke(c, 2.75, Stroke::new(1.5, FAINT));
}

/// A number in Bahnschrift. Anchored at a centre, its digits, not its line, are
/// centred on `at.y`: Bahnschrift's digits sit high in their line.
pub fn num(p: &Painter, at: Pos2, anchor: Align2, s: &str, size: f32, color: Color32) -> Rect {
    let galley = p.layout_no_wrap(s.to_owned(), din(size), color);
    let line = anchor.anchor_size(at, galley.size());
    let ink = galley.rows.first().map(|row| row.visuals.mesh_bounds.translate(row.pos.to_vec2())).filter(|ink| ink.is_positive());
    let dy = ink.filter(|_| anchor.y() == Align::Center).map_or(0.0, |ink| at.y - (line.top() + ink.center().y));
    let r = line.translate(vec2(0.0, dy));
    p.galley(r.min, galley, color);
    r
}

/// "Alt + C" as a small cap for each key, from `left`; `on_white` on a white button.
/// Returns where they went.
pub fn keycaps(p: &Painter, left: Pos2, combo: &str, on_white: bool) -> Rect {
    let (fill, fg) = if on_white { (Color32::from_rgb(214, 214, 216), Color32::from_rgb(17, 17, 17)) } else { (NESTED, MUTED) };
    let mut x = left.x;
    for key in combo.split(" + ").filter(|key| !key.is_empty()) {
        let w = (p.layout_no_wrap(key.to_owned(), din(11.0), fg).size().x + 10.0).max(18.0);
        let cap = Rect::from_min_size(pos2(x, left.y - 8.5), vec2(w, 17.0));
        p.rect_filled(cap, CORNER, fill);
        p.text(cap.center(), Align2::CENTER_CENTER, key, din(11.0), fg);
        x = cap.right() + 3.0;
    }
    Rect::from_min_max(pos2(left.x, left.y - 8.5), pos2((x - 3.0).max(left.x), left.y + 8.5))
}

pub fn keycaps_w(ui: &Ui, combo: &str) -> f32 {
    let caps = combo.split(" + ").filter(|key| !key.is_empty()).map(|key| (text_w(ui, key, din(11.0)) + 10.0).max(18.0) + 3.0);
    (caps.sum::<f32>() - 3.0).max(0.0)
}

/// A menu that a click on `resp` opens beside `r`: under it, or over it when
/// there is no room under it. `title` heads it ("" for none); each item is its
/// words and, on the right, its keys or its state; an item "-" is a rule between
/// two groups. A pick closes it, and so does a click anywhere else or Esc.
/// Returns the item picked.
pub fn menu(ui: &Ui, resp: &Response, r: Rect, title: &str, items: &[(&str, &str)]) -> Option<usize> {
    let id = resp.id.with("menu");
    let mut open = ui.data(|data| data.get_temp::<bool>(id)).unwrap_or(false) ^ resp.clicked();
    let mut picked = None;
    if open {
        let words = |(label, keys): &(&str, &str)| text_w(ui, label, f(BODY)) + if keys.is_empty() { 0.0 } else { text_w(ui, keys, f(SMALL)) + 24.0 };
        let width = (items.iter().map(words).fold(0.0, f32::max) + 20.0).max(218.0);
        let rows: f32 = items.iter().map(|(label, _)| if *label == "-" { 11.0 } else { 32.0 }).sum();
        let height = rows + if title.is_empty() { 0.0 } else { 26.0 } + 14.0;
        let window = ui.ctx().content_rect();
        let below = r.bottom() + 6.0 + height <= window.bottom();
        let x = if r.left() + width + 14.0 > window.right() - 8.0 { r.right() - width - 14.0 } else { r.left() };
        let at = if below { pos2(x, r.bottom() + 6.0) } else { pos2(x, (r.top() - 6.0 - height).max(window.top() + 6.0)) };
        let list = Area::new(id.with("list")).order(Order::Foreground).fixed_pos(at).show(ui.ctx(), |ui| {
            Frame::new()
                .fill(MENU)
                .stroke(Stroke::new(1.0f32.max(1.0 / ui.pixels_per_point()), STROKE_HI))
                .corner_radius(CORNER).inner_margin(6.0)
                .shadow(epaint::Shadow { offset: [0, 16], blur: 40, spread: 0, color: Color32::from_black_alpha(140) })
                .show(ui, |ui| {
                    ui.spacing_mut().item_spacing.y = 0.0;
                    if !title.is_empty() {
                        let (row, _) = ui.allocate_exact_size(vec2(width, 26.0), Sense::hover());
                        ui.painter().text(row.left_center() + vec2(10.0, 0.0), Align2::LEFT_CENTER, title, f(SMALL), FAINT);
                    }
                    for (i, (label, keys)) in items.iter().enumerate() {
                        if *label == "-" {
                            let (row, _) = ui.allocate_exact_size(vec2(width, 11.0), Sense::hover());
                            ui.painter().hline(row.x_range().shrink(6.0), row.center().y, Stroke::new(1.0, STROKE_HI));
                            continue;
                        }
                        let (row, over) = ui.allocate_exact_size(vec2(width, 32.0), Sense::click());
                        if over.hovered() {
                            ui.painter().rect_filled(row, CORNER, NESTED);
                        }
                        ui.painter().text(row.left_center() + vec2(10.0, 0.0), Align2::LEFT_CENTER, *label, f(BODY), TEXT);
                        if !keys.is_empty() {
                            ui.painter().text(row.right_center() - vec2(10.0, 0.0), Align2::RIGHT_CENTER, *keys, f(SMALL), FAINT);
                        }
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

/// How a button is filled: raised grey, the white of what matters most, or bare until hovered.
#[derive(Clone, Copy, PartialEq, Debug)]
pub enum Fill {
    Raised,
    White,
    Bare,
}

/// The width `btn` needs for a glyph ("" for none) and words ("" for none).
pub fn btn_w(ui: &Ui, glyph: &str, label: &str, fill: Fill) -> f32 {
    let pad = if fill == Fill::White { 16.0 } else { 12.0 };
    let glyph_w = if glyph.is_empty() { 0.0 } else if label.is_empty() { 14.0 } else { 21.0 };
    2.0 * pad + glyph_w + text_w(ui, label, if fill == Fill::White { sb(BODY) } else { f(BODY) })
}

/// A button: a glyph and words centred in `r`.
pub fn btn(ui: &Ui, r: Rect, salt: impl Salt, glyph: &str, label: &str, fill: Fill) -> Response {
    let resp = ui.interact(r, ui.scope_id().with(salt), Sense::click());
    let (hot, held) = (resp.hovered(), resp.is_pointer_button_down_on());
    if hot {
        ui.ctx().set_cursor_icon(CursorIcon::PointingHand);
    }
    let (bg, fg, font) = match fill {
        Fill::Raised => (if held { PRESSED } else if hot { NESTED } else { RAISED }, TEXT, f(BODY)),
        Fill::White => (if held { Color32::from_rgb(217, 217, 219) } else if hot { Color32::WHITE } else { PRIMARY }, INK, sb(BODY)),
        Fill::Bare => (if held { NESTED } else if hot { RAISED } else { Color32::TRANSPARENT }, if hot { TEXT } else { MUTED }, f(BODY)),
    };
    let p = ui.painter();
    p.rect_filled(r, CORNER, bg);
    if fill == Fill::Raised {
        outline(p, r, 1.0, STROKE_HI);
    }
    let pad = if fill == Fill::White { 16.0 } else { 12.0 };
    let mut x = r.center().x - (btn_w(ui, glyph, label, fill) - 2.0 * pad) / 2.0;
    if !glyph.is_empty() {
        p.text(pos2(x + 7.0, r.center().y), Align2::CENTER_CENTER, glyph, icon(14.0), fg);
        x += 21.0;
    }
    if !label.is_empty() {
        p.text(pos2(x, r.center().y - 1.0), Align2::LEFT_CENTER, label, font, fg);
    }
    resp
}

/// A well to type in, with a glyph at its start ("" for none) and what it says while empty.
pub fn field(ui: &mut Ui, r: Rect, glyph: &str, text: &mut String, hint: &str, password: bool) -> Response {
    ui.painter().rect_filled(r, CORNER, WELL);
    let mut left = r.left() + 10.0;
    if !glyph.is_empty() {
        ui.painter().text(pos2(left + 7.0, r.center().y), Align2::CENTER_CENTER, glyph, icon(13.0), FAINT);
        left += 22.0;
    }
    let inner = Rect::from_min_max(pos2(left, r.top()), pos2(r.right() - 10.0, r.bottom()));
    let mut line = ui.new_child(UiBuilder::new().max_rect(inner).layout(Layout::left_to_right(Align::Center)));
    line.visuals_mut().selection.bg_fill = NESTED;
    let typed = line.add(TextEdit::singleline(text).password(password).hint_text(RichText::new(hint).color(FAINT)).frame(Frame::NONE).desired_width(inner.width()).font(f(BODY)).text_color(TEXT));
    outline(ui.painter(), r, 1.0, if typed.has_focus() { TEAL_EDGE } else { STROKE_HI });
    typed
}

pub fn select_w(ui: &Ui, label: &str) -> f32 {
    text_w(ui, label, f(BODY)) + 38.0
}

/// A raised button that shows the current option and opens a list of all of
/// them. Returns the newly picked option, if any.
pub fn select(ui: &Ui, r: Rect, salt: impl Salt, opts: &[&str], sel: usize) -> Option<usize> {
    let resp = ui.interact(r, ui.scope_id().with(salt), Sense::click());
    if resp.hovered() {
        ui.ctx().set_cursor_icon(CursorIcon::PointingHand);
    }
    let p = ui.painter();
    p.rect_filled(r, CORNER, if resp.hovered() { NESTED } else { RAISED });
    outline(p, r, 1.0, STROKE_HI);
    let label = elide(ui, opts.get(sel).copied().unwrap_or_default(), f(BODY), r.width() - 38.0);
    p.text(pos2(r.left() + 10.0, r.center().y - 1.0), Align2::LEFT_CENTER, label, f(BODY), TEXT);
    p.text(pos2(r.right() - 12.0, r.center().y), Align2::RIGHT_CENTER, ico::DOWN, icon(10.0), FAINT);
    popup(ui, &resp, r, opts, sel)
}

pub fn segments_w(ui: &Ui, opts: &[&str]) -> f32 {
    opts.iter().map(|o| text_w(ui, o, f(SMALL)) + 20.0).sum::<f32>() + 2.0 * opts.len().saturating_sub(1) as f32 + 6.0
}

/// A choice of a few, side by side in a well; the chosen one raised. Returns the newly picked option, if any.
pub fn segments(ui: &Ui, r: Rect, salt: impl Salt, opts: &[&str], sel: usize) -> Option<usize> {
    ui.painter().rect_filled(r, CORNER, WELL);
    let (mut x, mut hit) = (r.left() + 3.0, None);
    for (i, o) in opts.iter().enumerate() {
        let w = text_w(ui, o, f(SMALL)) + 20.0;
        let cell = Rect::from_min_size(pos2(x, r.top() + 3.0), vec2(w, r.height() - 6.0));
        let resp = ui.interact(cell, ui.scope_id().with((salt, i)), Sense::click());
        if resp.clicked() && i != sel {
            hit = Some(i);
        }
        if i == sel {
            framed(ui.painter(), cell);
        } else if resp.hovered() {
            ui.painter().rect_filled(cell, CORNER, RAISED);
        }
        let fg = if i == sel || resp.hovered() { TEXT } else { MUTED };
        ui.painter().text(cell.center() - vec2(0.0, 1.0), Align2::CENTER_CENTER, *o, f(SMALL), fg);
        x += w + 2.0;
    }
    hit
}

/// A row in a tray: chosen (`on`) or hovered, it is lifted. Returns its response.
pub fn list_row(ui: &Ui, r: Rect, salt: impl Salt, on: bool) -> Response {
    let resp = ui.interact(r, ui.scope_id().with(salt), Sense::click());
    if on || resp.hovered() {
        ui.painter().rect_filled(r, CORNER, if on { ROW_ON } else { RAISED });
    }
    resp
}

fn elide_on(p: &Painter, s: &str, font: FontId, max_w: f32) -> String {
    let w = |s: &str| p.layout_no_wrap(s.to_owned(), font.clone(), TEXT).size().x;
    if w(s) <= max_w {
        return s.to_owned();
    }
    let mut out = s.to_owned();
    while out.pop().is_some() && w(&format!("{out}…")) > max_w {}
    out + "…"
}
