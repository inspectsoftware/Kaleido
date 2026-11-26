//! The main window, as concept 07 "Live Wall" lays it out (branch `prototype/ui`,
//! chosen by the owner 2026-11-20): a wall of live tiles of mixed sizes. Every tile
//! shows its settings' current values at a glance and does its job where it can
//! (save a clip, record, take a screenshot, flip a switch); a click on a tile opens
//! it in place to its full options, and the tiles after it flow round it (`pack`).
//!
//! Above the wall, the live status: what is recording, kept, shown to Discord and
//! heard from the microphone, each a click away from turning on or off. The same
//! header switches the window to the library or to every option, page by page.
//!
//! Black, greys and white only: each step of grey is one level of the surface,
//! white is what matters or what is on, red is a recording in progress.
use crate::{
    kit, library,
    settings::{self, Ctl},
    state::{Action, EXTRAS, Extra, FileKind, PROGRAM_TRACKS, RECORD, REPLAY, State},
    studio,
};
use eframe::egui::{
    epaint::{Mesh, Shadow, text::VariationCoords},
    text::LayoutJob,
    *,
};
use kaleido_engine::{Heard, MICROPHONE, SYSTEM, Source, Target};
use std::{hash::Hash, sync::Arc, time::SystemTime};

// ---------------------------------------------------------------- the look

const BG: Color32 = kit::BG;
pub(crate) const BG_TOP: Color32 = Color32::from_rgb(12, 12, 13);
pub(crate) const TILE: Color32 = kit::PANEL;
pub(crate) const EDGE: Color32 = kit::BORDER;
pub(crate) const EDGE_HI: Color32 = kit::BORDER_HI;
pub(crate) const WELL: Color32 = Color32::from_rgb(9, 9, 10);
pub(crate) const CHIP: Color32 = Color32::from_rgb(28, 28, 30);
pub(crate) const CAP: Color32 = Color32::from_rgb(40, 40, 43);
pub(crate) const TXT: Color32 = kit::TEXT;
pub(crate) const DIM: Color32 = kit::DIM;
pub(crate) const FNT: Color32 = kit::FAINT;
/// On, live, chosen: white.
pub(crate) const LIT: Color32 = kit::LIT;
/// A quieter mark: a light grey.
pub(crate) const SOFT: Color32 = Color32::from_rgb(178, 178, 182);
/// A recording in progress, and nothing else.
pub(crate) const RED: Color32 = kit::ACCENT;
/// Dark text on a white fill.
pub(crate) const INK: Color32 = kit::INK;

const R_TILE: f32 = 12.0;
/// The header's height, above the wall.
const HEAD: f32 = 72.0;
/// The wall's margin, the gap between tiles and the height of a row of them.
const M: f32 = 20.0;
const GAP: f32 = 12.0;
const ROW: f32 = 172.0;

pub(crate) mod ico {
    pub const PHOTO: &str = "\u{EB9F}";
    pub const SETTINGS: &str = "\u{E713}";
    pub const POWER: &str = "\u{E7E8}";
    pub const STOP: &str = "\u{E71A}";
    pub const LEFT: &str = "\u{E76B}";
    pub const RIGHT: &str = "\u{E76C}";
    pub const VIDEO: &str = "\u{E714}";
    pub const CAMERA: &str = "\u{E722}";
    pub const MIC: &str = "\u{E720}";
    pub const VOLUME: &str = "\u{E767}";
    pub const KEYBOARD: &str = "\u{E765}";
    pub const FLAG: &str = "\u{E7C1}";
    pub const PAUSE: &str = "\u{E769}";
    pub const PLAY: &str = "\u{E768}";
    pub const REPLAY: &str = "\u{E81C}";
    pub const MONITOR: &str = "\u{E7F4}";
    pub const DOWN: &str = "\u{E70D}";
    pub const UP: &str = "\u{E70E}";
    pub const ADD: &str = "\u{E710}";
    pub const SEARCH: &str = "\u{E721}";
    pub const STAR: &str = "\u{E735}";
    pub const SAVE: &str = "\u{E74E}";
    pub const BELL: &str = "\u{EA8F}";
    pub const PULSE: &str = "\u{E9D9}";
    pub const WINDOW: &str = "\u{E737}";
    pub const GAME: &str = "\u{E7FC}";
    pub const SHARE: &str = "\u{E72D}";
    pub const CUT: &str = "\u{E8C6}";
    pub const LAYERS: &str = "\u{E81E}";
    pub const SOUND: &str = "\u{E995}";
    pub const TILES: &str = "\u{ECA5}";
}

pub(crate) fn al(c: Color32, a: f32) -> Color32 {
    c.gamma_multiply(a)
}

pub(crate) fn mixc(a: Color32, b: Color32, t: f32) -> Color32 {
    let l = |x: u8, y: u8| (x as f32 + (y as f32 - x as f32) * t) as u8;
    Color32::from_rgba_premultiplied(l(a.r(), b.r()), l(a.g(), b.g()), l(a.b(), b.b()), l(a.a(), b.a()))
}

pub(crate) fn f(size: f32) -> FontId {
    kit::f(size)
}
pub(crate) fn sb(size: f32) -> FontId {
    kit::sb(size)
}
pub(crate) fn bold(size: f32) -> FontId {
    kit::bold(size)
}

pub(crate) fn galley(p: &Painter, s: &str, font: FontId, c: Color32, spacing: f32, coords: VariationCoords) -> Arc<Galley> {
    let mut job = LayoutJob::default();
    job.append(s, 0.0, TextFormat { font_id: font, color: c, extra_letter_spacing: spacing, coords, ..Default::default() });
    p.layout_job(job)
}

pub(crate) fn put(p: &Painter, at: Pos2, anchor: Align2, g: Arc<Galley>) -> Rect {
    let r = anchor.anchor_size(at, g.size());
    p.galley(r.min, g, TXT);
    r
}

pub(crate) fn text(p: &Painter, at: Pos2, anchor: Align2, s: &str, font: FontId, c: Color32) -> Rect {
    p.text(at, anchor, s, font, c)
}

/// A small label in spaced capitals.
pub(crate) fn caps(p: &Painter, at: Pos2, anchor: Align2, s: &str, size: f32, c: Color32) -> Rect {
    put(p, at, anchor, galley(p, &s.to_uppercase(), sb(size), c, size * 0.14, VariationCoords::default()))
}

pub(crate) fn caps_w(p: &Painter, s: &str, size: f32) -> f32 {
    galley(p, &s.to_uppercase(), sb(size), TXT, size * 0.14, VariationCoords::default()).size().x
}

/// A number in Bahnschrift at this weight (300 to 700), narrowed a little.
pub(crate) fn num(p: &Painter, at: Pos2, anchor: Align2, s: &str, size: f32, c: Color32, weight: f32) -> Rect {
    let coords = VariationCoords::new([(b"wght", weight), (b"wdth", 85.0)]);
    put(p, at, anchor, galley(p, s, kit::din(size), c, 0.0, coords))
}

/// A number beside an icon or a label: its digits, not its line, are centred on `at.y`.
pub(crate) fn num_mid(p: &Painter, at: Pos2, anchor: Align2, s: &str, size: f32, c: Color32, weight: f32) -> Rect {
    let coords = VariationCoords::new([(b"wght", weight), (b"wdth", 85.0)]);
    ink_mid(p, at, anchor, galley(p, s, kit::din(size), c, 0.0, coords))
}

/// An icon centred on `at` by its drawn shape rather than its font's line.
pub(crate) fn glyph_mid(p: &Painter, at: Pos2, g: &str, size: f32, c: Color32) -> Rect {
    ink_mid(p, at, Align2::CENTER_CENTER, p.layout_no_wrap(g.to_owned(), kit::icon(size), c))
}

fn ink_mid(p: &Painter, at: Pos2, anchor: Align2, g: Arc<Galley>) -> Rect {
    let line = anchor.anchor_size(at, g.size());
    let ink = g.rows.first().map(|row| row.visuals.mesh_bounds.translate(row.pos.to_vec2()));
    let dy = ink.filter(|ink| ink.is_positive()).map_or(0.0, |ink| at.y - (line.top() + ink.center().y));
    put(p, at + vec2(0.0, dy), anchor, g)
}

pub(crate) fn num_w(p: &Painter, s: &str, size: f32, weight: f32) -> f32 {
    let coords = VariationCoords::new([(b"wght", weight), (b"wdth", 85.0)]);
    galley(p, s, kit::din(size), TXT, 0.0, coords).size().x
}

pub(crate) fn wid(p: &Painter, s: &str, font: FontId) -> f32 {
    p.layout_no_wrap(s.to_owned(), font, TXT).size().x
}

/// `s` cut short with an ellipsis to fit `max_w`.
pub(crate) fn elide(p: &Painter, s: &str, font: FontId, max_w: f32) -> String {
    if wid(p, s, font.clone()) <= max_w {
        return s.to_owned();
    }
    let mut out: String = s.to_owned();
    while out.pop().is_some() && wid(p, &format!("{out}…"), font.clone()) > max_w {}
    out + "…"
}

// ---------------------------------------------------------------- shapes

/// A plain rectangle with a colour at each corner: top left, top right, bottom right, bottom left.
pub(crate) fn quad(p: &Painter, r: Rect, c: [Color32; 4]) {
    let mut mesh = Mesh::default();
    for (q, c) in [r.left_top(), r.right_top(), r.right_bottom(), r.left_bottom()].into_iter().zip(c) {
        mesh.colored_vertex(q, c);
    }
    mesh.add_triangle(0, 1, 2);
    mesh.add_triangle(0, 2, 3);
    p.add(Shape::mesh(mesh));
}

pub(crate) fn vquad(p: &Painter, r: Rect, top: Color32, bottom: Color32) {
    quad(p, r, [top, top, bottom, bottom]);
}

pub(crate) fn glow(p: &Painter, r: Rect, rad: f32, c: Color32, blur: u8) {
    p.add(Shadow { offset: [0, 0], blur, spread: 0, color: c }.as_shape(r, rad));
}

pub(crate) fn edge(p: &Painter, r: Rect, rad: f32, c: Color32, w: f32) {
    kit::outline(p, r, rad, w, c);
}

pub(crate) fn rrect(p: &Painter, r: Rect, rad: f32, c: Color32) {
    p.rect_filled(r, rad, c);
}

pub(crate) fn image(p: &Painter, r: Rect, rad: f32, tex: TextureId, uv: Rect) {
    p.add(epaint::RectShape::filled(r, rad, Color32::WHITE).with_texture(tex, uv));
}

/// The part of a picture this wide for its height (`aspect`) that covers `r`.
pub(crate) fn cover_uv(r: Rect, aspect: f32) -> Rect {
    let want = r.width() / r.height();
    if want > aspect {
        let h = aspect / want;
        Rect::from_min_max(pos2(0.0, (1.0 - h) / 2.0), pos2(1.0, (1.0 + h) / 2.0))
    } else {
        let w = want / aspect;
        Rect::from_min_max(pos2((1.0 - w) / 2.0, 0.0), pos2((1.0 + w) / 2.0, 1.0))
    }
}

/// The largest rect of this shape that fits in `r`, in its middle.
pub(crate) fn fit(r: Rect, size: Vec2) -> Rect {
    Rect::from_center_size(r.center(), size * (r.width() / size.x).min(r.height() / size.y))
}

pub(crate) fn dot(p: &Painter, c: Pos2, r: f32, col: Color32) {
    p.circle_filled(c, r, col);
}

pub(crate) fn glyph(p: &Painter, at: Pos2, anchor: Align2, g: &str, size: f32, c: Color32) -> Rect {
    p.text(at, anchor, g, kit::icon(size), c)
}

// ---------------------------------------------------------------- controls

/// A click target. The pointer turns into a hand over it.
fn hit(ui: &Ui, r: Rect, salt: impl Hash + std::fmt::Debug) -> Response {
    let resp = ui.interact(r, Id::NULL.with(("wall", salt)), Sense::click());
    if resp.hovered() {
        ui.ctx().set_cursor_icon(CursorIcon::PointingHand);
    }
    resp
}

/// A key combination as caps: "Alt + R" is two caps with a faint plus between.
pub(crate) fn keys_w(p: &Painter, combo: &str, size: f32) -> f32 {
    let parts: Vec<&str> = combo.split(" + ").collect();
    let caps: f32 = parts.iter().map(|k| (wid(p, k, sb(size)) + size * 0.9).max(size * 1.9)).sum();
    caps + (parts.len() as f32 - 1.0) * size * 0.75
}

pub(crate) fn keys(p: &Painter, at: Pos2, anchor: Align2, combo: &str, size: f32, lit: bool) -> Rect {
    let w = keys_w(p, combo, size);
    let h = size * 1.9;
    let r = anchor.anchor_size(at, vec2(w, h));
    let mut x = r.left();
    for (i, k) in combo.split(" + ").enumerate() {
        if i > 0 {
            text(p, pos2(x + size * 0.375, r.center().y), Align2::CENTER_CENTER, "+", f(size * 0.85), FNT);
            x += size * 0.75;
        }
        let cw = (wid(p, k, sb(size)) + size * 0.9).max(size * 1.9);
        let cap = Rect::from_min_size(pos2(x, r.top()), vec2(cw, h));
        let (fill, fg, under) = if lit { (LIT, INK, al(LIT, 0.35)) } else { (CAP, TXT, Color32::from_rgb(5, 5, 6)) };
        rrect(p, cap.translate(vec2(0.0, 2.0)), 4.0, under);
        rrect(p, cap, 4.0, fill);
        p.line_segment([cap.left_top() + vec2(4.0, 0.5), cap.right_top() + vec2(-4.0, 0.5)], Stroke::new(1.0, al(Color32::WHITE, 0.08)));
        text(p, cap.center(), Align2::CENTER_CENTER, k, sb(size), fg);
        x += cw;
    }
    r
}

#[derive(Clone, Copy, PartialEq)]
enum Ch {
    /// A value as it is.
    Val,
    /// Something on.
    On,
    /// Something off.
    Off,
}

fn chip_w(p: &Painter, k: &str, v: &str, kind: Ch) -> f32 {
    let kw = if k.is_empty() { 0.0 } else { wid(p, k, f(12.0)) + 6.0 };
    kw + wid(p, v, sb(12.0)) + 20.0 + if kind == Ch::Val { 0.0 } else { 14.0 }
}

/// A small value pill, "key value" with the key quieter, that a click acts on.
fn chip(ui: &Ui, at: Pos2, anchor: Align2, k: &str, v: &str, kind: Ch, salt: impl Hash + std::fmt::Debug) -> Response {
    chip_in(ui, ui.clip_rect(), at, anchor, k, v, kind, salt)
}

/// A chip of which only the part inside `clip` shows and takes clicks.
#[allow(clippy::too_many_arguments)]
fn chip_in(ui: &Ui, clip: Rect, at: Pos2, anchor: Align2, k: &str, v: &str, kind: Ch, salt: impl Hash + std::fmt::Debug) -> Response {
    let p = &ui.painter().with_clip_rect(clip.intersect(ui.clip_rect()));
    let r = anchor.anchor_size(at, vec2(chip_w(p, k, v, kind), 24.0));
    let resp = hit(ui, r.intersect(clip), salt);
    let (fill, fg) = match kind {
        Ch::Val => (CHIP, TXT),
        Ch::On => (al(LIT, 0.14), mixc(LIT, TXT, 0.45)),
        Ch::Off => (al(CHIP, 0.6), DIM),
    };
    rrect(p, r, 12.0, if resp.hovered() { mixc(fill, LIT, 0.08) } else { fill });
    if resp.hovered() {
        edge(p, r, 12.0, EDGE_HI, 1.0);
    }
    let mut x = r.left() + 10.0;
    match kind {
        Ch::On => {
            dot(p, pos2(x + 3.0, r.center().y), 3.5, LIT);
            x += 14.0;
        }
        Ch::Off => {
            p.circle_stroke(pos2(x + 3.0, r.center().y), 3.0, Stroke::new(1.2, FNT));
            x += 14.0;
        }
        Ch::Val => {}
    }
    if !k.is_empty() {
        text(p, pos2(x, r.center().y), Align2::LEFT_CENTER, k, f(12.0), DIM);
        x += wid(p, k, f(12.0)) + 6.0;
    }
    text(p, pos2(x, r.center().y), Align2::LEFT_CENTER, v, sb(12.0), fg);
    resp
}

/// Chips in a row from `at`, wrapping at `right`. Returns the bottom and which
/// one was clicked.
fn chips(ui: &Ui, at: Pos2, right: f32, list: &[(&str, String, Ch)], salt: &str) -> (f32, Option<usize>) {
    let (mut x, mut y, mut clicked) = (at.x, at.y, None);
    for (i, (k, v, kind)) in list.iter().enumerate() {
        let w = chip_w(ui.painter(), k, v, *kind);
        if x + w > right && x > at.x {
            x = at.x;
            y += 30.0;
        }
        if chip(ui, pos2(x, y), Align2::LEFT_TOP, k, v, *kind, (salt, i)).clicked() {
            clicked = Some(i);
        }
        x += w + 6.0;
    }
    (y + 24.0, clicked)
}

/// A switch centred on `c`, for the setting `key`; a click flips it.
fn switch(ui: &Ui, c: Pos2, key: &'static str, s: &mut State) {
    let r = Rect::from_center_size(c, vec2(38.0, 20.0));
    let on = s.get(key) == 1;
    let resp = hit(ui, r.expand(4.0), ("switch", key));
    let p = ui.painter();
    if on {
        rrect(p, r, 10.0, if resp.hovered() { Color32::WHITE } else { LIT });
        dot(p, pos2(r.right() - 10.0, c.y), 7.0, INK);
    } else {
        rrect(p, r, 10.0, if resp.hovered() { CAP } else { CHIP });
        edge(p, r, 10.0, EDGE_HI, 1.0);
        dot(p, pos2(r.left() + 10.0, c.y), 6.0, FNT);
    }
    if resp.clicked() {
        s.set(key, 1 - on as usize);
    }
}

/// Options side by side in a well, the chosen one lit. Returns the one clicked.
fn seg(ui: &Ui, r: Rect, opts: &[&str], sel: usize, salt: impl Hash + std::fmt::Debug + Copy) -> Option<usize> {
    let p = ui.painter();
    rrect(p, r, r.height() / 2.0, WELL);
    edge(p, r, r.height() / 2.0, EDGE, 1.0);
    let ws: Vec<f32> = opts.iter().map(|o| wid(p, o, sb(12.5)) + 18.0).collect();
    let extra = (r.width() - 6.0 - ws.iter().sum::<f32>()) / opts.len() as f32;
    let (mut x, mut clicked) = (r.left() + 3.0, None);
    for (i, o) in opts.iter().enumerate() {
        let cell = Rect::from_min_size(pos2(x, r.top() + 3.0), vec2(ws[i] + extra, r.height() - 6.0));
        let resp = hit(ui, cell, (salt, i));
        if i == sel {
            rrect(p, cell, cell.height() / 2.0, al(LIT, 0.13));
            edge(p, cell, cell.height() / 2.0, al(LIT, 0.32), 1.0);
        } else if resp.hovered() {
            rrect(p, cell, cell.height() / 2.0, al(LIT, 0.05));
        }
        text(p, cell.center(), Align2::CENTER_CENTER, o, sb(12.5), if i == sel || resp.hovered() { TXT } else { DIM });
        if resp.clicked() {
            clicked = Some(i);
        }
        x += ws[i] + extra;
    }
    clicked
}

/// `seg` for a setting: the choices this PC can do, the chosen one lit.
fn seg_setting(ui: &Ui, r: Rect, key: &'static str, s: &mut State, labels: Option<&[&str]>) {
    let offered = offered(s, key);
    let all = labels.unwrap_or(options(key));
    let shown: Vec<&str> = offered.iter().map(|&i| all[i]).collect();
    let at = offered.iter().position(|&i| i == s.chosen(key)).unwrap_or(0);
    if let Some(i) = seg(ui, r, &shown, at, ("seg", key)) {
        s.set(key, offered[i]);
    }
}

/// A click on `r` opens the list of a setting's choices; a pick sets it.
fn menu(ui: &Ui, r: Rect, key: &'static str, s: &mut State) -> Response {
    let resp = hit(ui, r, ("menu", key));
    let offered = offered(s, key);
    let shown: Vec<&str> = offered.iter().map(|&i| options(key)[i]).collect();
    let at = offered.iter().position(|&i| i == s.chosen(key)).unwrap_or(0);
    if let Some(i) = kit::popup(ui, &resp, r, &shown, at) {
        s.set(key, offered[i]);
    }
    resp
}

/// The next choice of a setting this PC can do, round to the first again.
fn cycle(s: &mut State, key: &'static str) {
    let offered = offered(s, key);
    let at = offered.iter().position(|&i| i == s.chosen(key)).unwrap_or(0);
    s.set(key, offered[(at + 1) % offered.len()]);
}

/// Loudness as the meters show it: -48 dB to 0 dB across, as the old meter did.
fn loud(level: f32) -> f32 {
    ((20.0 * level.max(1e-6).log10() + 48.0) / 48.0).clamp(0.0, 1.0)
}

/// A vertical meter of lit segments, white near the top.
fn meter_v(p: &Painter, r: Rect, level: f32, col: Color32) {
    rrect(p, r, 3.0, WELL);
    let n = ((r.height() - 4.0) / 5.0) as usize;
    for i in 0..n {
        let t = (i as f32 + 0.5) / n as f32;
        let y = r.bottom() - 2.0 - (i as f32 + 1.0) * 5.0;
        let cell = Rect::from_min_size(pos2(r.left() + 2.0, y + 1.0), vec2(r.width() - 4.0, 3.0));
        let c = if t > 0.97 { RED } else if t > 0.75 { LIT } else { col };
        rrect(p, cell, 1.0, if t <= level { c } else { al(c, 0.07) });
    }
}

fn meter_h(p: &Painter, r: Rect, level: f32, col: Color32) {
    rrect(p, r, 3.0, WELL);
    let n = ((r.width() - 4.0) / 5.0) as usize;
    for i in 0..n {
        let t = (i as f32 + 0.5) / n as f32;
        let cell = Rect::from_min_size(pos2(r.left() + 3.0 + i as f32 * 5.0, r.top() + 2.0), vec2(3.0, r.height() - 4.0));
        let c = if t > 0.97 { RED } else if t > 0.75 { LIT } else { col };
        rrect(p, cell, 1.0, if t <= level { c } else { al(c, 0.07) });
    }
}

/// A short vertical slider for one of a setting's five steps; a drag moves it.
fn vslider(ui: &Ui, r: Rect, key: &'static str, s: &mut State) {
    let steps = options(key).len().max(2) - 1;
    let track = Rect::from_center_size(r.center(), vec2(4.0, r.height()));
    let resp = ui.interact(r.expand2(vec2(10.0, 8.0)), Id::NULL.with(("wall-slider", key)), Sense::click_and_drag());
    if resp.hovered() || resp.dragged() {
        ui.ctx().set_cursor_icon(CursorIcon::ResizeVertical);
    }
    if let Some(at) = resp.interact_pointer_pos() {
        let t = ((track.bottom() - at.y) / track.height()).clamp(0.0, 1.0);
        let step = (t * steps as f32).round() as usize;
        if step != s.get(key) {
            s.set(key, step);
        }
    }
    let t = s.get(key) as f32 / steps as f32;
    let p = ui.painter();
    rrect(p, track, 2.0, WELL);
    let mid = track.center().y;
    let y = track.bottom() - t * track.height();
    rrect(p, Rect::from_min_max(pos2(track.left(), y.min(mid)), pos2(track.right(), y.max(mid))), 2.0, SOFT);
    p.line_segment([pos2(track.left() - 5.0, mid), pos2(track.right() + 5.0, mid)], Stroke::new(1.0, FNT));
    dot(p, pos2(track.center().x, y), if resp.hovered() || resp.dragged() { 7.5 } else { 6.5 }, TXT);
}

/// A program, a display or a channel as a small square picture: a letter on
/// grey for a program, the glyph for the rest.
pub(crate) fn avatar(p: &Painter, r: Rect, name: &str) {
    let s = r.width();
    let c = r.center();
    let lower = name.to_lowercase();
    match lower.as_str() {
        "mix" | "everything" => {
            p.circle_filled(c, s * 0.48, al(LIT, 0.12));
            glyph(p, c, Align2::CENTER_CENTER, ico::SOUND, s * 0.5, LIT);
        }
        "mic" | "microphone" => {
            p.circle_filled(c, s * 0.48, al(LIT, 0.12));
            glyph(p, c, Align2::CENTER_CENTER, ico::MIC, s * 0.5, LIT);
        }
        "what discord sees" => {
            p.circle_filled(c, s * 0.48, al(LIT, 0.12));
            glyph(p, c, Align2::CENTER_CENTER, ico::SHARE, s * 0.48, LIT);
        }
        "free" => {
            p.circle_stroke(c, s * 0.46, Stroke::new(1.0, FNT));
            glyph(p, c, Align2::CENTER_CENTER, ico::ADD, s * 0.38, FNT);
        }
        "" => {
            rrect(p, r, s * 0.22, CHIP);
            glyph(p, c, Align2::CENTER_CENTER, ico::GAME, s * 0.55, DIM);
        }
        _ if lower.starts_with("display") || lower.starts_with("screen") || lower.starts_with("part of") => {
            rrect(p, r, s * 0.22, Color32::from_rgb(58, 58, 62));
            glyph(p, c, Align2::CENTER_CENTER, ico::MONITOR, s * 0.5, TXT);
        }
        _ => {
            rrect(p, r, s * 0.22, Color32::from_rgb(66, 66, 70));
            edge(p, r, s * 0.22, al(Color32::WHITE, 0.08), 1.0);
            let letter: String = name.chars().find(|c| c.is_alphanumeric()).map(|c| c.to_uppercase().collect()).unwrap_or_default();
            text(p, c + vec2(0.0, s * 0.02), Align2::CENTER_CENTER, &letter, bold(s * 0.56), Color32::WHITE);
        }
    }
}

/// Kaleido's own icon, `side` points square: the lens and its rainbow, the one
/// place with every colour.
pub(crate) fn logo(ui: &Ui, c: Pos2, side: f32) {
    let id = Id::NULL.with("wall-logo");
    let texture = ui.ctx().data(|data| data.get_temp::<TextureHandle>(id)).unwrap_or_else(|| {
        let texture = ui.ctx().load_texture("wall-logo", icon_image(64), TextureOptions::LINEAR);
        ui.ctx().data_mut(|data| data.insert_temp(id, texture.clone()));
        texture
    });
    let r = Rect::from_center_size(c, vec2(side, side));
    let p = ui.painter();
    p.add(Shadow { offset: [0, 2], blur: 10, spread: 0, color: al(Color32::BLACK, 0.6) }.as_shape(r, side * 0.22));
    p.image(texture.id(), r, Rect::from_min_max(Pos2::ZERO, pos2(1.0, 1.0)), Color32::WHITE);
}

/// The logo's small master, boxed down to `n` pixels square, so a small logo stays smooth.
fn icon_image(n: usize) -> ColorImage {
    let icon = eframe::icon_data::from_png_bytes(include_bytes!("../assets/icon-small.png")).expect("the bundled small logo is a valid PNG");
    let (w, h) = (icon.width as usize, icon.height as usize);
    let k = (w / n).max(1);
    let mut out = Vec::with_capacity(n * n);
    for y in 0..n {
        for x in 0..n {
            let mut acc = [0u32; 4];
            for dy in 0..k {
                for dx in 0..k {
                    let (sx, sy) = ((x * k + dx).min(w - 1), (y * k + dy).min(h - 1));
                    let i = (sy * w + sx) * 4;
                    let a = icon.rgba[i + 3] as u32;
                    // Premultiplied, so the edges do not go dark.
                    acc[0] += icon.rgba[i] as u32 * a / 255;
                    acc[1] += icon.rgba[i + 1] as u32 * a / 255;
                    acc[2] += icon.rgba[i + 2] as u32 * a / 255;
                    acc[3] += a;
                }
            }
            let d = (k * k) as u32;
            out.push(Color32::from_rgba_premultiplied((acc[0] / d) as u8, (acc[1] / d) as u8, (acc[2] / d) as u8, (acc[3] / d) as u8));
        }
    }
    ColorImage::new([n, n], out)
}

// ---------------------------------------------------------------- settings, read

fn item(key: &str) -> &'static settings::Item {
    settings::items().find(|it| it.key == key).unwrap_or_else(|| panic!("no setting {key}"))
}

/// A setting's current value as its words.
fn val(s: &State, key: &str) -> String {
    match item(key).ctl {
        Ctl::Toggle => if s.get(key) == 1 { "On" } else { "Off" }.into(),
        Ctl::Seg(o) | Ctl::Drop(o) | Ctl::Steps(o) => o[s.chosen(key).min(o.len() - 1)].into(),
        Ctl::Key(_) | Ctl::Letter(_) => s.keys.get(key).cloned().unwrap_or_default(),
        _ => s.words.get(key).cloned().unwrap_or_default(),
    }
}

fn options(key: &str) -> &'static [&'static str] {
    match item(key).ctl {
        Ctl::Seg(o) | Ctl::Drop(o) | Ctl::Steps(o) => o,
        Ctl::Toggle => &["Off", "On"],
        _ => &[],
    }
}

/// The choices of a setting this PC can do.
fn offered(s: &State, key: &str) -> Vec<usize> {
    s.offered(key).unwrap_or_else(|| (0..options(key).len()).collect())
}

fn on(s: &State, key: &str) -> bool {
    s.get(key) == 1
}

fn list(s: &State, key: &str) -> Vec<String> {
    s.words.get(key).map(|w| w.split(',').map(|n| n.trim().to_owned()).filter(|n| !n.is_empty()).collect()).unwrap_or_default()
}

/// A file's name without its folders and its extension.
fn file_stem(s: &State, key: &str) -> Option<String> {
    let w = s.words.get(key)?.trim();
    let name = w.rsplit(['\\', '/']).next().unwrap_or(w);
    (!w.is_empty()).then(|| name.rsplit_once('.').map_or(name, |(stem, _)| stem).to_owned())
}

/// The first of a list and how many more: "discord +11".
fn first(names: &[String]) -> String {
    match names.len() {
        0 => "none".to_owned(),
        1 => names[0].clone(),
        n => format!("{} +{}", names[0], n - 1),
    }
}

/// The programs heard on `to`, as the engine sorted them.
fn heard(s: &State, to: Heard) -> Vec<String> {
    s.snap.audio_apps.iter().filter(|(_, heard)| *heard == to).map(|(name, _)| name.clone()).collect()
}

// ---------------------------------------------------------------- the window

/// The tiles of the wall.
#[derive(Clone, Copy, PartialEq, Eq, Hash, Debug)]
pub enum T {
    Preview,
    Replay,
    Record,
    Shot,
    Audio,
    Mic,
    Video,
    Health,
    Sources,
    Discord,
    Keys,
    Alerts,
    Library,
}

thread_local! {
    /// The mode the wall is drawing: 0 instant replay, 1 recording, 2 the output for Discord.
    static MODE: std::cell::Cell<usize> = const { std::cell::Cell::new(0) };
}

fn mode() -> usize {
    MODE.get()
}

/// A setting's key in the mode on show: instant replay's, or recording's own.
fn k(replay: &'static str, record: &'static str) -> &'static str {
    if mode() == 1 { record } else { replay }
}

/// The tiles of each mode's wall, in order, with their size in cells. In six
/// columns each fills its wall with no hole: the picture 4 by 3 and three
/// tiles beside it; then 4 + 1 + 1; then 2 by 2, 2, 2, and 4 under those.
fn order(mode: usize) -> &'static [(T, usize, usize)] {
    match mode {
        0 => &[(T::Preview, 4, 3), (T::Replay, 2, 1), (T::Video, 2, 1), (T::Sources, 2, 1), (T::Library, 4, 1), (T::Health, 1, 1), (T::Shot, 1, 1), (T::Audio, 2, 2), (T::Mic, 2, 1), (T::Keys, 2, 1), (T::Alerts, 4, 1)],
        1 => &[(T::Preview, 4, 3), (T::Record, 2, 1), (T::Video, 2, 1), (T::Sources, 2, 1), (T::Library, 4, 1), (T::Health, 1, 1), (T::Shot, 1, 1), (T::Audio, 2, 2), (T::Mic, 2, 1), (T::Keys, 2, 1), (T::Alerts, 4, 1)],
        _ => &[(T::Preview, 4, 3), (T::Discord, 2, 1), (T::Audio, 2, 1), (T::Keys, 2, 1)],
    }
}

/// How many columns the wall has at this width.
fn columns(width: f32) -> usize {
    if width >= 1440.0 { 6 } else { 4 }
}

/// A tile's width and height in cells, closed and open.
fn span(t: T, open: Option<T>, cols: usize, mode: usize) -> (usize, usize) {
    let (w, h) = if open == Some(t) {
        match (t, contents(t, mode).len()) {
            (T::Sources, _) | (_, 2) => (4, 2),
            _ => (2, 2),
        }
    } else {
        let (_, w, h) = order(mode).iter().find(|(of, ..)| *of == t).copied().unwrap_or((t, 1, 1));
        // In four columns the picture keeps its shape.
        if t == T::Preview && cols < 6 { (3, 3) } else { (w, h) }
    };
    (w.min(cols), h)
}

/// Each tile's cell, in order: the first place it fits, row by row. A tile that
/// opens takes more cells, and those after it flow round it.
fn pack(open: Option<T>, cols: usize, mode: usize) -> Vec<(T, usize, usize, usize, usize)> {
    let mut taken: Vec<Vec<bool>> = Vec::new();
    let mut out = Vec::new();
    for &(t, ..) in order(mode) {
        let (w, h) = span(t, open, cols, mode);
        'find: for row in 0.. {
            for col in 0..=cols - w {
                while taken.len() < row + h {
                    taken.push(vec![false; cols]);
                }
                if (row..row + h).all(|r| (col..col + w).all(|c| !taken[r][c])) {
                    for line in &mut taken[row..row + h] {
                        line[col..col + w].fill(true);
                    }
                    out.push((t, col, row, w, h));
                    break 'find;
                }
            }
        }
    }
    out
}

/// The size a mode's wall is laid out for, in points: the window scales it to fit.
pub fn design(mode: usize) -> Vec2 {
    let rows = pack(None, 6, mode).iter().map(|(_, _, row, _, h)| row + h).max().unwrap_or(1);
    vec2(1600.0, HEAD + rows as f32 * (ROW + GAP) - GAP + 32.0)
}

/// What a tile shows when open: columns side by side, each a list of a page's
/// groups. Empty for a tile that does not open. The sources have an editor of
/// their own (`sources_editor`), which the one empty column stands for.
fn contents(t: T, mode: usize) -> &'static [&'static [(&'static str, &'static [&'static str])]] {
    match (t, mode) {
        (T::Replay, _) => &[&[("Instant replay", &["", "When a clip is saved"])]],
        (T::Record, _) => &[&[("Recording", &["", "Recording by itself"])]],
        (T::Shot, _) => &[&[("Files", &[""])]],
        (T::Audio, 1) => &[&[("Recording", &["Sound"])], &[("Sound", &["Devices", "Programs"])]],
        (T::Audio, 2) => &[&[("Output", &["Sound for Discord"])]],
        (T::Audio, _) => &[&[("Instant replay", &["Sound"])], &[("Sound", &["Devices", "Programs"])]],
        (T::Mic, _) => &[&[("Sound", &["Microphone"])], &[("Sound", &["Microphone tone"])]],
        (T::Video, 1) => &[&[("Recording", &["Picture"])], &[("Capture", &["", "Webcam overlay", "Text overlay & virtual camera"])]],
        (T::Video, _) => &[&[("Instant replay", &["Picture"])], &[("Capture", &["", "Webcam overlay", "Text overlay & virtual camera"])]],
        (T::Sources, _) => &[&[]],
        (T::Discord, _) => &[&[("Output", &[""])], &[("Output", &["Switching", "Programs on keys"])]],
        (T::Keys, 2) => &[&[("Output", &["Switching"])], &[("Output", &["Programs on keys"])]],
        (T::Keys, _) => &[&[("Hotkeys", &[""])], &[("Sound", &["Microphone"])]],
        (T::Alerts, _) => &[&[("Alerts", &["", "How they show"])], &[("Alerts", &["Sounds"])]],
        (T::Preview | T::Health | T::Library, _) => &[],
    }
}

fn title(t: T) -> (&'static str, &'static str) {
    let m = mode();
    match t {
        T::Preview => (ico::MONITOR, "Preview"),
        T::Replay => (ico::REPLAY, "Instant replay"),
        T::Record => (ico::VIDEO, "Record"),
        T::Shot => (ico::CAMERA, "Screenshot"),
        T::Audio if m == 1 => (ico::VOLUME, "Sound · recording"),
        T::Audio if m == 2 => (ico::VOLUME, "Sound · for Discord"),
        T::Audio => (ico::VOLUME, "Sound · instant replay"),
        T::Mic => (ico::MIC, "Microphone"),
        T::Video if m == 1 => (ico::VIDEO, "Picture · recording"),
        T::Video => (ico::VIDEO, "Picture · instant replay"),
        T::Health => (ico::PULSE, "Performance"),
        T::Sources if m == 1 => (ico::LAYERS, "Sources · recording"),
        T::Sources => (ico::LAYERS, "Sources · instant replay"),
        T::Discord => (ico::SHARE, "Discord output"),
        T::Keys => (ico::KEYBOARD, "Hotkeys"),
        T::Alerts => (ico::BELL, "Alerts · seen only in the video"),
        T::Library => (ico::CUT, "Clips & recordings"),
    }
}

/// The whole main window under the title bar.
pub fn show(ui: &mut Ui, s: &mut State) {
    MODE.set(s.mode.min(2));
    let full = ui.max_rect();
    vquad(ui.painter(), full, BG_TOP, BG);
    glow(ui.painter(), Rect::from_center_size(pos2(full.center().x, full.top() - 200.0), vec2(1200.0, 200.0)), 100.0, al(LIT, 0.03), 200);
    header(ui, Rect::from_min_size(full.min, vec2(full.width(), HEAD)), s);
    let body = Rect::from_min_max(pos2(full.left(), full.top() + HEAD), full.max);
    let inner = Rect::from_min_max(body.min + vec2(M, 0.0), body.max - vec2(M, 16.0));
    match s.side {
        1 => {
            let side_w = (inner.width() * 0.3).clamp(330.0, 430.0);
            let side = Rect::from_min_max(pos2(inner.right() - side_w, inner.top()), inner.max);
            let main = Rect::from_min_max(inner.min, pos2(side.left() - GAP, inner.bottom()));
            library::show(ui, main, side, s);
        }
        2 => every_option(ui, inner, s),
        _ => wall(ui, body, s),
    }
}

#[cfg_attr(not(test), allow(dead_code))]
/// Where the preview's tile is in a window this large, with no tile open
/// before it (none can be: it is the first).
pub fn preview_rect(full: Rect) -> Rect {
    let cols = columns(full.width());
    let cw = (full.width() - 2.0 * M - (cols as f32 - 1.0) * GAP) / cols as f32;
    let (w, h) = span(T::Preview, None, cols, 0);
    Rect::from_min_size(pos2(full.left() + M, full.top() + HEAD), vec2(w as f32 * cw + (w as f32 - 1.0) * GAP, h as f32 * ROW + (h as f32 - 1.0) * GAP))
}

/// The header: the name and the three modes, each with how it is doing, on
/// the left; the views (Studio, Library) in the middle; saving a clip,
/// which works from every view, and every setting on the right.
fn header(ui: &Ui, r: Rect, s: &mut State) {
    let y = r.center().y;
    logo(ui, pos2(r.left() + 36.0, y), 30.0);
    put(ui.painter(), pos2(r.left() + 62.0, y), Align2::LEFT_CENTER, galley(ui.painter(), "KALEIDO", bold(16.0), TXT, 3.2, VariationCoords::default()));
    let p = ui.painter().clone();

    let rec = s.snap.recording.map_or(0, |d| d.as_secs() as u32);
    let modes: [(&str, &str, String, bool); 3] = [
        (ico::REPLAY, "Instant replay", match s.snap.replay {
            Some(_) => kit::mmss(s.kept() as u32),
            None if on(s, "replay.on") => "Starting".into(),
            None => "Off".into(),
        }, false),
        (ico::VIDEO, "Recording", match (s.snap.recording, s.countdown) {
            (Some(_), _) if s.snap.paused => format!("Paused {}", kit::mmss(rec)),
            (Some(_), _) => kit::mmss(rec),
            (None, Some(at)) => format!("in {}", (at - s.t).ceil().max(1.0) as u32),
            (None, None) => "Ready".into(),
        }, s.snap.recording.is_some()),
        (ico::SHARE, "Output", if on(s, "stage.on") { "On air".into() } else { "Off".into() }, false),
    ];
    let mut x = r.left() + 196.0;
    for (i, (g, name, status, recording)) in modes.iter().enumerate() {
        let is_time = status.chars().all(|c| c.is_ascii_digit() || c == ':');
        let status_w = if is_time { num_w(&p, status, 17.0, 600.0) } else { wid(&p, status, sb(13.0)) };
        let pill = Rect::from_min_size(pos2(x, y - 19.0), vec2(status_w + 54.0, 38.0));
        let resp = hit(ui, pill, ("mode", i));
        let picked = s.side == 0 && s.mode == i;
        rrect(&p, pill, 19.0, if picked { kit::LIFTED } else if resp.hovered() { CHIP } else { Color32::from_rgb(20, 20, 22) });
        edge(&p, pill, 19.0, if picked { al(LIT, 0.8) } else if resp.hovered() { kit::BORDER_HOT } else { EDGE_HI }, if picked { 1.5 } else { 1.0 });
        let gc = pos2(pill.left() + 20.0, y);
        if *recording {
            glow(&p, Rect::from_center_size(gc, vec2(8.0, 8.0)), 4.0, al(RED, 0.6), 8);
            dot(&p, gc, 5.0, RED);
        } else {
            glyph_mid(&p, gc, g, 14.0, if picked { LIT } else { DIM });
        }
        let at = pos2(pill.left() + 36.0, y);
        if is_time {
            num_mid(&p, at, Align2::LEFT_CENTER, status, 17.0, TXT, 600.0);
        } else {
            text(&p, at, Align2::LEFT_CENTER, status, sb(13.0), if picked { TXT } else { DIM });
        }
        if resp.on_hover_text(*name).clicked() {
            (s.mode, s.side, s.open) = (i, 0, None);
        }
        x = pill.right() + 8.0;
    }

    let gear = Rect::from_center_size(pos2(r.right() - M - 19.0, y), vec2(38.0, 38.0));
    let resp = hit(ui, gear, ("side", 2));
    let picked = s.side == 2;
    rrect(&p, gear, 19.0, if picked { kit::LIFTED } else if resp.hovered() { CHIP } else { Color32::from_rgb(20, 20, 22) });
    edge(&p, gear, 19.0, if picked { al(LIT, 0.8) } else if resp.hovered() { kit::BORDER_HOT } else { EDGE_HI }, 1.0);
    glyph(&p, gear.center(), Align2::CENTER_CENTER, ico::SETTINGS, 14.0, if picked || resp.hovered() { LIT } else { DIM });
    if resp.on_hover_text("Settings").clicked() {
        (s.side, s.open) = (if picked { 0 } else { 2 }, None);
    }

    let live = s.snap.replay.is_some();
    let clip_key = val(s, "key.clip");
    let save_w = wid(&p, "Save clip", sb(13.0)) + keys_w(&p, &clip_key, 10.5) + 66.0;
    let save = Rect::from_min_size(pos2(gear.left() - 10.0 - save_w, y - 19.0), vec2(save_w, 38.0));
    let resp = hit(ui, save, "head-save-clip");
    if live {
        rrect(&p, save, 19.0, if resp.hovered() { Color32::WHITE } else { LIT });
    } else {
        rrect(&p, save, 19.0, CHIP);
        edge(&p, save, 19.0, EDGE_HI, 1.0);
    }
    let ink = if live { INK } else { DIM };
    glyph(&p, pos2(save.left() + 20.0, y), Align2::CENTER_CENTER, ico::SAVE, 13.0, ink);
    let tr = text(&p, pos2(save.left() + 34.0, y), Align2::LEFT_CENTER, "Save clip", sb(13.0), ink);
    keys(&p, pos2(tr.right() + 10.0, y), Align2::LEFT_CENTER, &clip_key, 10.5, false);
    if resp.clicked() {
        if live {
            s.actions.push(Action::Clip);
        } else {
            s.say("Instant replay is off: turn it on to keep the last minutes", true);
        }
    }

    let views = [(ico::MONITOR, "Studio", 0), (ico::CUT, "Library", 1)];
    let widths: Vec<f32> = views.iter().map(|(_, name, _)| wid(&p, name, sb(13.0)) + 50.0).collect();
    let nav = Rect::from_center_size(pos2(r.center().x, y), vec2(widths.iter().sum::<f32>() + 8.0, 40.0));

    // Quick Go Live / Live timer pill beside the mode switches when there is room.
    let live_label = match s.snap.streaming {
        Some(t) if s.snap.stream_live => kit::mmss(t.as_secs() as u32),
        Some(_) => "Connecting".to_owned(),
        None => "Go live".to_owned(),
    };
    let live_is_time = live_label.chars().all(|c| c.is_ascii_digit() || c == ':');
    let live_tw = if live_is_time { num_w(&p, &live_label, 17.0, 600.0) } else { wid(&p, &live_label, sb(13.0)) };
    let live_w = live_tw + 52.0;
    if x + live_w + 12.0 <= nav.left() {
        let pill = Rect::from_min_size(pos2(x, y - 19.0), vec2(live_w, 38.0));
        let resp = hit(ui, pill, "head-stream");
        let on_air = s.snap.streaming.is_some();
        rrect(&p, pill, 19.0, if on_air { al(RED, 0.22) } else if resp.hovered() { CHIP } else { Color32::from_rgb(20, 20, 22) });
        edge(&p, pill, 19.0, if on_air { RED } else if resp.hovered() { kit::BORDER_HOT } else { EDGE_HI }, if on_air { 1.5 } else { 1.0 });
        let dc = pos2(pill.left() + 20.0, y);
        if on_air {
            glow(&p, Rect::from_center_size(dc, vec2(8.0, 8.0)), 4.0, al(RED, 0.6), 8);
            dot(&p, dc, 5.0, RED);
        } else {
            p.circle_stroke(dc, 4.5, Stroke::new(1.5, if resp.hovered() { LIT } else { DIM }));
        }
        let at = pos2(pill.left() + 34.0, y);
        if live_is_time {
            num_mid(&p, at, Align2::LEFT_CENTER, &live_label, 17.0, TXT, 600.0);
        } else {
            text(&p, at, Align2::LEFT_CENTER, &live_label, sb(13.0), if on_air || resp.hovered() { TXT } else { DIM });
        }
        let tip = if on_air { "Stop live stream" } else { "Start live stream (configure server & key on the Stream page)" };
        if resp.on_hover_text(tip).clicked() {
            if on_air || s.stream_to().is_some() {
                s.actions.push(Action::Stream);
            } else {
                s.side = 2;
                s.tab = settings::page_at("Stream");
                s.open = None;
                s.say("Paste your stream key on the Stream page to go live", false);
            }
        }
    }

    rrect(&p, nav, 20.0, WELL);
    edge(&p, nav, 20.0, EDGE, 1.0);
    let mut at = nav.left() + 4.0;
    for ((g, name, side), w) in views.into_iter().zip(widths) {
        let b = Rect::from_min_size(pos2(at, y - 16.0), vec2(w, 32.0));
        let resp = hit(ui, b, ("side", side));
        let picked = s.side == side;
        if picked {
            rrect(&p, b, 16.0, LIT);
        } else if resp.hovered() {
            rrect(&p, b, 16.0, CHIP);
        }
        let fg = if picked { INK } else if resp.hovered() { TXT } else { DIM };
        glyph(&p, pos2(b.left() + 20.0, y), Align2::CENTER_CENTER, g, 13.0, fg);
        text(&p, pos2(b.left() + 34.0, y), Align2::LEFT_CENTER, name, sb(13.0), fg);
        if resp.clicked() {
            (s.side, s.open) = (side, None);
        }
        at = b.right();
    }

    let overlay = val(s, "key.overlay");
    let kw = keys_w(&p, &overlay, 11.0) + wid(&p, "Overlay", f(12.5)) + 8.0;
    if save.left() - 18.0 - kw > nav.right() + 16.0 {
        let kr = keys(&p, pos2(save.left() - 18.0, y), Align2::RIGHT_CENTER, &overlay, 11.0, false);
        text(&p, pos2(kr.left() - 8.0, y), Align2::RIGHT_CENTER, "Overlay", f(12.5), DIM);
    }
}

/// The wall of tiles, scrolling only when an open tile pushes the rest below.
fn wall(ui: &mut Ui, body: Rect, s: &mut State) {
    let cols = columns(body.width());
    let placed = pack(s.open, cols, s.mode.min(2));
    let rows = placed.iter().map(|(_, _, row, _, h)| row + h).max().unwrap_or(0);
    let height = rows as f32 * (ROW + GAP) - GAP + 16.0;
    let mut child = ui.new_child(UiBuilder::new().max_rect(body));
    let bar = if s.open.is_some() { scroll_area::ScrollBarVisibility::VisibleWhenNeeded } else { scroll_area::ScrollBarVisibility::AlwaysHidden };
    ScrollArea::vertical().id_salt(("wall", s.mode)).auto_shrink(false).scroll_bar_visibility(bar).show(&mut child, |ui| {
        let (area, _) = ui.allocate_exact_size(vec2(body.width(), height), Sense::hover());
        let cw = (body.width() - 2.0 * M - (cols as f32 - 1.0) * GAP) / cols as f32;
        let mut rects: Vec<(T, Rect)> = placed
            .into_iter()
            .map(|(t, col, row, w, h)| {
                (t, Rect::from_min_size(
                    pos2(area.left() + M + col as f32 * (cw + GAP), area.top() + row as f32 * (ROW + GAP)),
                    vec2(w as f32 * cw + (w as f32 - 1.0) * GAP, h as f32 * ROW + (h as f32 - 1.0) * GAP),
                ))
            })
            .collect();
        if let Some(picture) = picture(s, mode()) {
            hug_picture(&mut rects, picture.aspect_ratio());
        }
        for (t, r) in rects {
            if ui.is_rect_visible(r) {
                tile(ui, r, t, s);
            }
        }
    });
}

/// The preview no wider than its picture: the tiles right beside it take the width it gives up.
fn hug_picture(rects: &mut [(T, Rect)], aspect: f32) {
    let Some(at) = rects.iter().position(|(t, _)| *t == T::Preview) else { return };
    let preview = rects[at].1;
    let right = preview.left() + preview.height() * aspect;
    let beside = |r: &Rect| (r.left() - preview.right() - GAP).abs() < 0.5 && r.top() >= preview.top() && r.bottom() <= preview.bottom();
    if right >= preview.right() || !rects.iter().any(|(_, r)| beside(r)) {
        return;
    }
    for (_, r) in rects.iter_mut() {
        if beside(r) {
            r.min.x = right + GAP;
        }
    }
    rects[at].1.max.x = right;
}

/// Each mode's picture: instant replay's capture, recording's (a still of it when it is
/// another source), or what the output window shows.
fn picture(s: &State, m: usize) -> Option<TextureHandle> {
    match m {
        1 if !s.records_main() => s.rec_still.clone(),
        2 => s.on_air.clone().or(s.preview.clone()),
        _ => s.preview.clone(),
    }
}

fn tile(ui: &mut Ui, r: Rect, t: T, s: &mut State) {
    if s.open == Some(t) {
        return open_tile(ui, r, t, s);
    }
    // Under everything on the tile: a click on the tile itself opens it.
    let opens = !contents(t, mode()).is_empty() || t == T::Library;
    let bg = ui.interact(r, Id::NULL.with(("wall-tile", t)), if opens { Sense::click() } else { Sense::hover() });
    let hot = opens && bg.hovered();
    if hot {
        ui.ctx().set_cursor_icon(CursorIcon::PointingHand);
    }
    match t {
        T::Preview => t_preview(ui, r, s),
        T::Replay => t_replay(ui, r, s, hot),
        T::Record => t_record(ui, r, s),
        T::Shot => t_shot(ui, r, s, hot),
        T::Audio if mode() == 2 => t_stage_sound(ui, r, s, hot),
        T::Audio => t_audio(ui, r, s, hot),
        T::Mic => t_mic(ui, r, s, hot),
        T::Video => t_video(ui, r, s, hot),
        T::Health => t_health(ui, r, s),
        T::Sources => t_sources(ui, r, s, hot),
        T::Discord => t_discord(ui, r, s, hot),
        T::Keys => t_keys(ui, r, s, hot),
        T::Alerts => t_alerts(ui, r, s, hot),
        T::Library => t_library(ui, r, s, hot),
    }
    if bg.clicked() {
        if t == T::Library {
            s.side = 1;
        } else {
            s.open = Some(t);
        }
    }
}

fn tile_fill(hot: bool) -> Color32 {
    if hot { Color32::from_rgb(24, 24, 26) } else { TILE }
}

/// A tile's frame: its name, and whether it is live (lit) or open (outlined
/// white, lifted). Returns the body under the header.
fn frame(p: &Painter, r: Rect, t: T, live: bool, open: bool, hot: bool) -> Rect {
    let (glyph_s, label) = title(t);
    if open {
        glow(p, r, R_TILE, al(Color32::BLACK, 0.9), 26);
    }
    rrect(p, r, R_TILE, tile_fill(hot));
    edge(p, r, R_TILE, if open { al(LIT, 0.55) } else if hot { kit::BORDER_HOT } else if live { EDGE_HI } else { EDGE }, 1.0);
    glyph(p, pos2(r.left() + 18.0, r.top() + 25.0), Align2::LEFT_CENTER, glyph_s, 15.0, if live || open { LIT } else { DIM });
    caps(p, pos2(r.left() + 42.0, r.top() + 25.0), Align2::LEFT_CENTER, label, 11.5, if open || hot { TXT } else { DIM });
    Rect::from_min_max(r.min + vec2(18.0, 46.0), r.max - vec2(18.0, 16.0))
}

/// The open-in-place chevron at a tile's top right. Returns the x left of it.
fn chevron(p: &Painter, r: Rect, hot: bool) -> f32 {
    let c = pos2(r.right() - 22.0, r.top() + 25.0);
    glyph(p, c, Align2::CENTER_CENTER, ico::DOWN, 10.0, if hot { TXT } else { FNT });
    c.x - 16.0
}

/// A tile open in place: its full options, in one or two columns, each scrolling.
fn open_tile(ui: &mut Ui, r: Rect, t: T, s: &mut State) {
    // The tile itself takes the clicks that miss its options, so none reach the wall under it.
    ui.interact(r, Id::NULL.with(("wall-tile", t)), Sense::click());
    let p = ui.painter().clone();
    let b = frame(&p, r, t, true, true, false);
    let close = Rect::from_center_size(pos2(r.right() - 52.0, r.top() + 25.0), vec2(84.0, 26.0));
    let resp = hit(ui, close, ("close", t));
    rrect(&p, close, 13.0, if resp.hovered() { CAP } else { CHIP });
    glyph(&p, pos2(close.left() + 16.0, close.center().y), Align2::CENTER_CENTER, ico::UP, 10.0, TXT);
    text(&p, pos2(close.left() + 28.0, close.center().y), Align2::LEFT_CENTER, "Close", sb(12.0), TXT);
    if resp.clicked() {
        s.open = None;
    }
    if t == T::Sources {
        let area = Rect::from_min_size(pos2(b.left(), b.top() - 4.0), vec2(b.width(), b.height() + 8.0));
        let mut child = ui.new_child(UiBuilder::new().max_rect(area).id_salt(("open", t)));
        child.set_clip_rect(area.intersect(ui.clip_rect()));
        let faded = ScrollArea::vertical().id_salt(("open-scroll", t)).auto_shrink(false).show(&mut child, |ui| {
            ui.set_width(area.width().min(760.0) - 14.0);
            ui.add_space(4.0);
            sources_editor(ui, s);
        });
        kit::fade_scroll(child.painter(), &faded, TILE);
        return;
    }
    let columns = contents(t, mode());
    let gap = 32.0;
    let col_w = (b.width() - gap * (columns.len() as f32 - 1.0)) / columns.len() as f32;
    for (i, column) in columns.iter().enumerate() {
        let area = Rect::from_min_size(pos2(b.left() + i as f32 * (col_w + gap), b.top() - 4.0), vec2(col_w, b.height() + 8.0));
        if i > 0 {
            p.vline(area.left() - gap / 2.0, area.y_range(), Stroke::new(1.0, EDGE));
        }
        let mut child = ui.new_child(UiBuilder::new().max_rect(area).id_salt(("open", t, i)));
        child.set_clip_rect(area.intersect(ui.clip_rect()));
        let faded = ScrollArea::vertical().id_salt(("open-scroll", t, i)).auto_shrink(false).show(&mut child, |ui| {
            ui.set_width(col_w - 14.0);
            ui.add_space(4.0);
            for (page, groups) in column.iter() {
                settings::groups(ui, settings::page_at(page), groups, s);
            }
        });
        kit::fade_scroll(child.painter(), &faded, TILE);
    }
}

// ---------------------------------------------------------------- the tiles

fn t_preview(ui: &Ui, r: Rect, s: &mut State) {
    let p = ui.painter().clone();
    rrect(&p, r, R_TILE, Color32::BLACK);
    let marking = s.pick.is_some();
    // The picture covers the tile; while a part of it is being marked, all of it shows.
    let mut shown = None;
    let m = mode();
    let replay_peek = (m == 0 && !marking).then(|| s.replay_preview.as_ref().filter(|(_, _, at)| s.t - *at < 6.0).map(|(tex, back, _)| (tex.clone(), *back))).flatten();
    let picture = replay_peek.as_ref().map(|(tex, _)| tex.clone()).or_else(|| picture(s, m));
    let marking = marking && m == 0;
    match (&s.snap.problem, picture.as_ref()) {
        (Some(problem), _) => {
            let words = p.layout(problem.clone(), f(14.0), DIM, r.width() * 0.7);
            p.galley(r.center() - words.size() / 2.0, words, DIM);
        }
        (None, Some(texture)) => {
            let at = fit(r.shrink(1.0), texture.size_vec2());
            image(&p, at, if marking { 0.0 } else { R_TILE - 1.0 }, texture.id(), Rect::from_min_max(Pos2::ZERO, pos2(1.0, 1.0)));
            if marking {
                shown = Some(at);
            }
        }
        (None, None) => drop(text(&p, r.center(), Align2::CENTER_CENTER, "Starting capture", f(14.0), FNT)),
    }
    // Shade at the top and the bottom for what is written over the picture.
    if !marking {
        let (top, bottom) = (R_TILE as u8, 0);
        kit::shade(&p, Rect::from_min_max(r.min, pos2(r.right(), r.top() + 70.0)), CornerRadius { nw: top, ne: top, sw: bottom, se: bottom }, true, 0.7);
        kit::shade(&p, Rect::from_min_max(pos2(r.left(), r.bottom() - 110.0), r.max), CornerRadius { nw: bottom, ne: bottom, sw: top, se: top }, false, 0.85);
    }
    edge(&p, r, R_TILE, EDGE_HI, 1.0);

    // Top left: what is running, then what Windows is doing to the picture.
    let mut y = r.top() + 14.0;
    let running = match (m, s.snap.recording, s.snap.replay) {
        (2, ..) if on(s, "stage.on") => Some((LIT, "On air", String::new())),
        (2, ..) => None,
        (_, Some(time), _) => Some((if s.snap.paused { DIM } else { RED }, if s.snap.paused { "Paused" } else { "Rec" }, kit::mmss(time.as_secs() as u32))),
        (0, None, Some(_)) => Some((LIT, "Replay", kit::mmss(s.kept() as u32))),
        _ => None,
    };
    if let Some((col, word, time)) = running {
        let w = caps_w(&p, word, 11.0) + num_w(&p, &time, 16.0, 600.0) + 48.0;
        let pill = Rect::from_min_size(pos2(r.left() + 14.0, y), vec2(w, 28.0));
        rrect(&p, pill, 14.0, al(Color32::BLACK, 0.72));
        edge(&p, pill, 14.0, al(Color32::WHITE, 0.16), 1.0);
        glow(&p, Rect::from_center_size(pos2(pill.left() + 14.0, pill.center().y), vec2(8.0, 8.0)), 4.0, al(col, 0.7), 8);
        dot(&p, pos2(pill.left() + 14.0, pill.center().y), 4.5, col);
        let k = caps(&p, pos2(pill.left() + 25.0, pill.center().y), Align2::LEFT_CENTER, word, 11.0, Color32::WHITE);
        if !time.is_empty() {
            num_mid(&p, pos2(k.right() + 9.0, pill.center().y), Align2::LEFT_CENTER, &time, 16.0, Color32::WHITE, 600.0);
        }
        y += 36.0;
    }
    if let Some(time) = s.snap.streaming {
        let words = if s.snap.stream_live { format!("LIVE {}", kit::mmss(time.as_secs() as u32)) } else { "CONNECTING TO THE STREAM".to_owned() };
        kit::badge(ui, pos2(r.left() + 14.0, y), if s.snap.stream_live { RED } else { DIM }, &words);
        y += 30.0;
    }
    if let Some((_, back)) = replay_peek {
        let label = format!("REPLAY -{} · Back to live", kit::mmss(back.as_secs() as u32));
        if chip(ui, pos2(r.left() + 14.0, y), Align2::LEFT_TOP, "", &label, Ch::On, "replay-peek-live").clicked() {
            s.replay_preview = None;
        }
        y += 30.0;
    }
    if s.snap.frozen {
        kit::badge(ui, pos2(r.left() + 14.0, y), LIT, "WINDOWS IS HIDING THE SCREEN");
        y += 30.0;
    }
    // Quiet, for as long as it lasts: the message said it once when it began.
    if let Some(by) = &s.snap.protected {
        kit::badge(ui, pos2(r.left() + 14.0, y), DIM, &format!("{} IS BLACK", crate::state::protected_video(by).to_uppercase()));
    }

    // The countdown, large, over the middle of the picture.
    if let Some(at) = s.countdown {
        p.circle_filled(r.center(), 46.0, al(Color32::BLACK, 0.75));
        num(&p, r.center(), Align2::CENTER_CENTER, &format!("{}", (at - s.t).ceil().max(1.0) as u32), 54.0, Color32::WHITE, 600.0);
    }

    // Bottom: what is captured, and how it is encoded.
    if !marking {
        let name = match m {
            1 => s.picked_for(s.recorded()).map(|source| source.name.split(" · ").next().unwrap_or_default().to_owned()).unwrap_or_default(),
            2 => "What Discord sees".to_owned(),
            _ => s.snap.source.split(" · ").next().unwrap_or_default().to_owned(),
        };
        let name = if name.is_empty() { s.picked().map(|source| source.name).unwrap_or_default() } else { name };
        avatar(&p, Rect::from_min_size(pos2(r.left() + 16.0, r.bottom() - 60.0), vec2(40.0, 40.0)), &name);
        let title = elide(&p, &name, bold(19.0), r.width() * 0.55);
        text(&p, pos2(r.left() + 66.0, r.bottom() - 48.0), Align2::LEFT_CENTER, &title, bold(19.0), Color32::WHITE);
        let about = match m {
            1 => format!("Recorded at {} · {} · {}", val(s, "rec.size"), val(s, "rec.rate"), val(s, "rec.codec")),
            2 if on(s, "stage.on") => format!("Kaleido Output · {} · out of sight", if s.get("stage.show") == 1 { "your picks, or Follow me" } else { "same as recording" }),
            2 => "The output window is off: turn it on in the Discord tile".to_owned(),
            _ if s.snap.output.0 == 0 => "Not encoding: instant replay and recording are off".to_owned(),
            _ => format!("{}×{} · {} fps · {:.1} Mb/s", s.snap.output.0, s.snap.output.1, s.snap.fps, s.snap.megabits),
        };
        text(&p, pos2(r.left() + 66.0, r.bottom() - 27.0), Align2::LEFT_CENTER, &about, f(12.5), al(Color32::WHITE, 0.75));
        // The sources recorded beside it, quietly.
        let mut x = r.right() - 16.0;
        for (slot, state) in s.snap.extras.iter().enumerate().rev() {
            let name = state.name.split(" · ").next().unwrap_or_default();
            if name.is_empty() {
                continue;
            }
            let (word, kind) = if state.problem.is_some() { ("Not recorded", Ch::Off) } else { ("Also", Ch::On) };
            let w = chip_w(&p, word, name, kind);
            if x - w < r.left() + 66.0 + wid(&p, &title, bold(19.0)) + 16.0 {
                break;
            }
            if chip(ui, pos2(x, r.bottom() - 40.0), Align2::RIGHT_CENTER, word, name, kind, ("also", slot)).clicked() {
                s.open = Some(T::Sources);
            }
            x -= w + 6.0;
        }
    }

    // Top right: what this mode captures, picked here, and a part of a display marked on the display itself.
    if m == 2 {
        return;
    }
    let src = Rect::from_min_size(pos2(r.right() - 14.0 - (r.width() * 0.48).min(250.0), r.top() + 12.0), vec2((r.width() * 0.48).min(250.0), 32.0));
    studio::source_picker(ui, src, s, m);
    let target = if m == 1 { s.recorded() } else { s.target };
    let display = match target {
        Target::Display(display) | Target::Region(display, _) => Some(display),
        Target::Window(_) | Target::Camera(_) => None,
    };
    if let Some(display) = display {
        let words = if matches!(target, Target::Region(..)) { "Change the part" } else { "Record a part of the screen" };
        if chip(ui, pos2(src.right(), src.bottom() + 8.0), Align2::RIGHT_TOP, "", words, Ch::Val, ("mark-part", m)).clicked() {
            s.actions.push(Action::MarkPart(display, m));
        }
    }
    if let Some(shown) = shown {
        studio::mark_part(ui, shown, s);
    }
}

fn t_replay(ui: &Ui, r: Rect, s: &mut State, hot: bool) {
    let p = ui.painter().clone();
    let live = s.snap.replay.is_some();
    let b = frame(&p, r, T::Replay, live, false, hot);
    let x = chevron(&p, r, hot);
    switch(ui, pos2(x - 18.0, r.top() + 25.0), "replay.on", s);

    let (kept, bytes) = s.snap.replay.map(|(d, b)| (d.as_secs(), b)).unwrap_or((0, 0));
    let len = s.replay_length().as_secs().max(1);
    let n = num(&p, pos2(b.left(), b.top() + 22.0), Align2::LEFT_CENTER, &kit::mmss(kept as u32), 46.0, if live { TXT } else { FNT }, 600.0);
    // How much it keeps: a slider from 15 seconds to an hour.
    let save_w = (b.width() * 0.36).clamp(120.0, 150.0);
    text(&p, pos2(n.right() + 12.0, n.center().y - 12.0), Align2::LEFT_CENTER, "kept · it keeps the last", f(12.0), DIM);
    let slider = Rect::from_min_max(pos2(n.right() + 12.0, n.center().y + 1.0), pos2(b.right() - save_w - 18.0, n.center().y + 25.0));
    if let Some(i) = kit::steps(ui, slider, "replay-length", &crate::state::REPLAY_WORDS, s.get("replay.length").min(crate::state::REPLAY_WORDS.len() - 1)) {
        s.set("replay.length", i);
    }

    // The buffer's level: how full of its length it is. Click or drag to preview that point in the buffer.
    let bar = Rect::from_min_size(pos2(b.left(), b.top() + 56.0), vec2(b.width() - save_w - 18.0, 12.0));
    let bar_resp = ui.interact(bar.expand2(vec2(0.0, 5.0)), Id::NULL.with("replay-bar-peek"), Sense::click_and_drag());
    if live && (bar_resp.hovered() || bar_resp.dragged()) {
        ui.ctx().set_cursor_icon(CursorIcon::PointingHand);
    }
    if live && kept >= 2 && (bar_resp.clicked() || bar_resp.dragged()) {
        if let Some(pos) = bar_resp.interact_pointer_pos() {
            let frac = ((pos.x - bar.left()) / bar.width()).clamp(0.0, 1.0);
            let back_secs = ((1.0 - frac) * kept as f32).round().clamp(1.0, kept as f32) as u64;
            if bar_resp.clicked() || s.t - s.replay_preview_asked > 0.25 {
                s.replay_preview_asked = s.t;
                s.actions.push(Action::PreviewReplay(std::time::Duration::from_secs(back_secs)));
            }
        }
    }
    if live {
        bar_resp.on_hover_text("Click or drag to preview a moment in the instant-replay buffer");
    }
    let cells = ((bar.width() / 8.0) as usize).max(8);
    let fill = (kept as f32 / len as f32).min(1.0);
    for i in 0..cells {
        let c = Rect::from_min_size(pos2(bar.left() + i as f32 * bar.width() / cells as f32, bar.top()), vec2(bar.width() / cells as f32 - 2.0, bar.height()));
        let lit = (i as f32 + 0.5) / cells as f32 <= fill;
        rrect(&p, c, 2.0, if lit { mixc(Color32::from_rgb(90, 90, 94), LIT, i as f32 / cells as f32) } else { al(LIT, 0.07) });
    }
    let held = if live { format!("{} MB · {}", bytes >> 20, if s.snap.replay_on_disk { "on disk" } else { "in memory" }) } else { "Nothing kept: instant replay is off".to_owned() };
    text(&p, pos2(bar.left(), bar.bottom() + 12.0), Align2::LEFT_CENTER, &held, f(11.5), DIM);
    if live {
        text(&p, pos2(bar.right(), bar.bottom() + 12.0), Align2::RIGHT_CENTER, if fill >= 1.0 { "Full".to_owned() } else { format!("{:.0} %", fill * 100.0) }.as_str(), sb(11.5), TXT);
    }

    // Save: the big button, with its key.
    let save = Rect::from_min_max(pos2(b.right() - save_w, b.top()), pos2(b.right(), b.top() + 72.0));
    let resp = hit(ui, save, "save-clip");
    if live {
        rrect(&p, save, 10.0, if resp.hovered() { Color32::WHITE } else { Color32::from_rgb(250, 250, 251) });
    } else {
        rrect(&p, save, 10.0, CHIP);
        edge(&p, save, 10.0, EDGE_HI, 1.0);
    }
    let ink = if live { INK } else { DIM };
    glyph(&p, pos2(save.left() + 22.0, save.top() + 26.0), Align2::CENTER_CENTER, ico::SAVE, 16.0, ink);
    text(&p, pos2(save.left() + 38.0, save.top() + 26.0), Align2::LEFT_CENTER, "Save clip", bold(15.0), ink);
    keys(&p, pos2(save.left() + 13.0, save.bottom() - 18.0), Align2::LEFT_CENTER, &val(s, "key.clip"), 10.5, false);
    if resp.clicked() {
        if live {
            s.actions.push(Action::Clip);
        } else {
            s.say("Instant replay is off: turn it on to keep the last minutes", true);
        }
    }

    let saves = val(s, "replay.hotkey").replace("The last ", "Last ").replace("Everything kept", "All kept");
    let peeking = s.replay_preview.as_ref().is_some_and(|(_, _, at)| s.t - *at < 6.0);
    let (_, clicked) = chips(ui, pos2(b.left(), b.bottom() - 24.0), b.right(), &[
        ("Key saves", saves, Ch::Val),
        ("", if peeking { "Live".into() } else { "Peek".into() }, if peeking { Ch::On } else { Ch::Val }),
        ("", "Sound".into(), if on(s, "replay.sound") { Ch::On } else { Ch::Off }),
        ("Then", val(s, "replay.after"), Ch::Val),
    ], "replay");
    match clicked {
        Some(0) => s.open = Some(T::Replay),
        Some(1) => {
            if peeking {
                s.replay_preview = None;
            } else if live && kept >= 2 {
                s.replay_preview_asked = s.t;
                s.actions.push(Action::PreviewReplay(std::time::Duration::from_secs((kept / 2).clamp(2, 15))));
            } else {
                s.say("Instant replay needs at least 2 seconds buffered to preview", true);
            }
        }
        Some(2) => s.set("replay.sound", 1 - s.get("replay.sound")),
        Some(3) => cycle(s, "replay.after"),
        _ => {}
    }
}

fn t_record(ui: &Ui, r: Rect, s: &mut State) {
    let p = ui.painter().clone();
    let rec = s.snap.recording;
    let b = frame(&p, r, T::Record, rec.is_some(), false, false);
    keys(&p, pos2(r.right() - 16.0, r.top() + 25.0), Align2::RIGHT_CENTER, &val(s, "key.record"), 10.0, false);
    let t = kit::mmss(rec.map_or(0, |d| d.as_secs() as u32));
    let n = num(&p, pos2(b.left(), b.top() + 20.0), Align2::LEFT_CENTER, &t, 44.0, if rec.is_some() { TXT } else { FNT }, 600.0);
    if rec.is_some() && !s.snap.paused {
        glow(&p, Rect::from_center_size(pos2(n.right() + 14.0, n.center().y), vec2(10.0, 10.0)), 5.0, al(RED, 0.9), 12);
        dot(&p, pos2(n.right() + 14.0, n.center().y), 5.0, RED);
    } else if s.snap.paused {
        caps(&p, pos2(n.right() + 10.0, n.center().y), Align2::LEFT_CENTER, "Paused", 10.5, DIM);
    }
    // Start or stop, pause, bookmark.
    let bw = (b.width() - 12.0) / 3.0;
    let can_mark = rec.is_some() || s.snap.replay.is_some();
    for i in 0..3 {
        let c = Rect::from_min_size(pos2(b.left() + i as f32 * (bw + 6.0), b.top() + 46.0), vec2(bw, 34.0));
        let enabled = match i {
            1 => rec.is_some(),
            2 => can_mark,
            _ => true,
        };
        let resp = hit(ui, c, ("record", i));
        match i {
            0 => {
                rrect(&p, c, 8.0, if resp.hovered() { mixc(RED, Color32::WHITE, 0.12) } else { RED });
                if rec.is_some() {
                    rrect(&p, Rect::from_center_size(c.center(), vec2(11.0, 11.0)), 2.0, Color32::WHITE);
                } else {
                    dot(&p, c.center(), 6.0, Color32::WHITE);
                }
            }
            _ => {
                rrect(&p, c, 8.0, if resp.hovered() && enabled { CAP } else { CHIP });
                let (g, k) = if i == 1 { (if s.snap.paused { ico::PLAY } else { ico::PAUSE }, "key.pause") } else { (ico::FLAG, "key.mark") };
                let col = if enabled { TXT } else { FNT };
                glyph(&p, pos2(c.center().x - 9.0, c.center().y), Align2::CENTER_CENTER, g, 12.0, col);
                let key = val(s, k);
                text(&p, pos2(c.center().x + 9.0, c.center().y), Align2::CENTER_CENTER, key.rsplit(" + ").next().unwrap_or(""), sb(11.0), if enabled { DIM } else { FNT });
            }
        }
        if resp.clicked() && enabled {
            s.actions.push(match i {
                0 => Action::Record,
                1 => Action::Pause,
                _ => Action::Bookmark,
            });
        }
    }
    if chip(ui, pos2(b.left(), b.bottom() + 2.0), Align2::LEFT_BOTTOM, "Countdown", &val(s, "rec.countdown"), Ch::Val, "countdown").clicked() {
        cycle(s, "rec.countdown");
    }
}

fn t_shot(ui: &Ui, r: Rect, s: &mut State, hot: bool) {
    let p = ui.painter().clone();
    let b = frame(&p, r, T::Shot, false, false, hot);
    let fmt = Rect::from_min_size(pos2(r.right() - 16.0 - 104.0, r.top() + 13.0), vec2(104.0, 24.0));
    seg_setting(ui, fmt, "shot.format", s, None);
    let bw = (b.width() - 12.0) / 3.0;
    for (i, (g, name, k)) in [(ico::MONITOR, "Display", "key.shot"), (ico::WINDOW, "Window", "key.window"), (kit::ico::CROP, "Region", "key.snip")].into_iter().enumerate() {
        let c = Rect::from_min_size(pos2(b.left() + i as f32 * (bw + 6.0), b.top() + 2.0), vec2(bw, 78.0));
        let resp = hit(ui, c, ("shot", i));
        rrect(&p, c, 10.0, if resp.hovered() { CAP } else { CHIP });
        edge(&p, c, 10.0, if resp.hovered() { al(LIT, 0.5) } else { EDGE_HI }, 1.0);
        glyph(&p, pos2(c.center().x, c.top() + 20.0), Align2::CENTER_CENTER, g, 18.0, TXT);
        text(&p, pos2(c.center().x, c.top() + 42.0), Align2::CENTER_CENTER, name, sb(12.5), TXT);
        let combo = val(s, k);
        if keys_w(&p, &combo, 9.5) < c.width() - 8.0 {
            keys(&p, pos2(c.center().x, c.bottom() - 15.0), Align2::CENTER_CENTER, &combo, 9.5, false);
        } else {
            text(&p, pos2(c.center().x, c.bottom() - 15.0), Align2::CENTER_CENTER, &elide(&p, &combo, sb(10.0), c.width() - 8.0), sb(10.0), DIM);
        }
        if resp.clicked() {
            match i {
                2 => s.actions.push(Action::SnipRegion),
                _ => s.actions.push(Action::Screenshot { window: i == 1 }),
            }
        }
    }
    let last = s.items.iter().filter(|item| item.kind == FileKind::Screenshot).map(|item| item.modified).max();
    let words = last.map_or("None taken yet".to_owned(), |time: SystemTime| format!("Last one {}", library::ago(time).to_lowercase()));
    text(&p, pos2(b.left(), b.bottom() - 10.0), Align2::LEFT_CENTER, &words, f(12.0), DIM);
    if chip(ui, pos2(b.right(), b.bottom() + 2.0), Align2::RIGHT_BOTTOM, "", "Copy text", Ch::Val, "shot-ocr").on_hover_text("Drag over text on screen to copy via Windows OCR").clicked() {
        s.actions.push(Action::OcrRegion);
    }
}

/// The channels of the recording's sound as the tracks setting lays them out:
/// name, track number, loudness, whether anything is on it, and optional program name for per-app gain.
fn channels(s: &State) -> Vec<(String, String, f32, bool, Option<String>)> {
    let system = on(s, k("audio.system", "rec.system"));
    let mic = on(s, k("audio.mic", "rec.mic"));
    let level_at = |track: usize, fallback: f32| s.snap.track_levels.get(track).copied().map(loud).unwrap_or(fallback);
    let mix = ("Mix".to_owned(), "T1".to_owned(), if system { level_at(0, loud(s.snap.levels[SYSTEM])) } else { 0.0 }, system, None);
    let voice_level = if mic { loud(s.snap.levels[MICROPHONE]) } else { 0.0 };
    let held = |track: usize, none: &str| -> (String, String, f32, bool, Option<String>) {
        let names = heard(s, Heard::Track(track));
        let lv = if system { level_at(track, 0.0) } else { 0.0 };
        match names.first() {
            Some(name) => (name.clone(), format!("T{}", track + 1), lv, true, Some(name.to_lowercase())),
            None => (none.to_owned(), format!("T{}", track + 1), lv, false, None),
        }
    };
    match s.get(k("audio.tracks", "rec.tracks")) {
        // One track: the microphone goes into the mix.
        0 => vec![mix, ("Mic".to_owned(), "in T1".into(), voice_level, mic, None)],
        1 => vec![mix, held(1, "Games"), ("Mic".to_owned(), "T3".into(), level_at(2, voice_level), mic, None), held(3, "Voice"), held(4, "Music")],
        _ => {
            let mut out = vec![mix, ("Mic".to_owned(), "T2".into(), level_at(1, voice_level), mic, None)];
            out.extend((2..2 + PROGRAM_TRACKS).map(|track| held(track, "Free")));
            out
        }
    }
}

/// The channels side by side, each with its meter. The mix's, microphone's, and
/// any active program's gain is dragged up or down on its strip.
fn strips(ui: &Ui, r: Rect, s: &mut State) {
    let ch = channels(s);
    let w = (r.width() / ch.len() as f32).min(86.0);
    let p = ui.painter().clone();
    for (i, (name, track, level, live, app_key)) in ch.iter().enumerate() {
        let c = Rect::from_min_size(pos2(r.left() + i as f32 * w, r.top()), vec2(w - 6.0, r.height()));
        let gain = match (i, name.as_str()) {
            (0, _) => Some(SYSTEM),
            (_, "Mic") => Some(MICROPHONE),
            _ => None,
        };
        let mut hot = false;
        let mut tick_frac: Option<f32> = None;
        if let Some(which) = gain {
            let resp = ui.interact(c, Id::NULL.with(("wall-gain", which)), Sense::click_and_drag());
            hot = resp.hovered() || resp.dragged();
            if hot {
                ui.ctx().set_cursor_icon(CursorIcon::ResizeVertical);
            }
            if resp.dragged() {
                s.knob[which] = (s.knob[which] - resp.drag_delta().y / 160.0).clamp(0.0, 1.0);
                s.changed = true;
            }
            tick_frac = Some(s.knob[which]);
            resp.on_hover_text(format!("Gain {:+.1} dB: drag up or down", crate::state::decibels(s.knob[which])));
        } else if let Some(key) = app_key {
            let resp = ui.interact(c, Id::NULL.with(("wall-app-gain", key)), Sense::click_and_drag());
            hot = resp.hovered() || resp.dragged();
            if hot {
                ui.ctx().set_cursor_icon(CursorIcon::ResizeVertical);
            }
            let cur = s.app_gains.get(key).copied().unwrap_or(1.0);
            let mut next = cur;
            if resp.double_clicked() {
                next = 1.0;
            } else if resp.dragged() {
                next = (cur - resp.drag_delta().y / 80.0).clamp(0.0, 2.0);
            }
            if (next - cur).abs() > 1e-3 {
                if (next - 1.0).abs() < 0.03 {
                    s.app_gains.remove(key);
                } else {
                    s.app_gains.insert(key.clone(), next);
                }
                s.changed = true;
            }
            tick_frac = Some((next / 2.0).clamp(0.0, 1.0));
            resp.on_hover_text(format!("{name}: {:.0} % (drag up or down, double-click to reset)", next * 100.0));
        }
        rrect(&p, c, 10.0, if hot { CHIP } else if *live { al(WELL, 0.8) } else { al(WELL, 0.4) });
        caps(&p, pos2(c.center().x, c.top() + 14.0), Align2::CENTER_CENTER, track, 10.0, if *live { DIM } else { FNT });
        let m = Rect::from_min_max(pos2(c.center().x - 5.0, c.top() + 26.0), pos2(c.center().x + 5.0, c.bottom() - 58.0));
        if m.height() > 10.0 {
            meter_v(&p, m, *level, if name == "Mic" { SOFT } else { mixc(SOFT, LIT, 0.3) });
            if let Some(frac) = tick_frac {
                let y = m.bottom() - frac * m.height();
                p.line_segment([pos2(m.left() - 6.0, y), pos2(m.left() - 1.0, y)], Stroke::new(2.0, if hot { LIT } else { DIM }));
                p.line_segment([pos2(m.right() + 1.0, y), pos2(m.right() + 6.0, y)], Stroke::new(2.0, if hot { LIT } else { DIM }));
            }
        }
        let ic = Rect::from_center_size(pos2(c.center().x, c.bottom() - 36.0), vec2(26.0, 26.0));
        avatar(&p, ic, if *live || name == "Mix" || name == "Mic" { name } else { "free" });
        let shown = elide(&p, name, sb(11.5), c.width() - 6.0);
        text(&p, pos2(c.center().x, c.bottom() - 12.0), Align2::CENTER_CENTER, &shown, sb(11.5), if *live { TXT } else { FNT });
    }
}

fn t_audio(ui: &Ui, r: Rect, s: &mut State, hot: bool) {
    let p = ui.painter().clone();
    let b = frame(&p, r, T::Audio, on(s, k("audio.system", "rec.system")) || on(s, k("audio.mic", "rec.mic")), false, hot);
    let x = chevron(&p, r, hot);
    let rate = val(s, k("audio.rate", "rec.arate"));
    let rate_label = if rate == "Lossless" { "Lossless PCM".to_owned() } else { format!("{rate} kb/s") };
    if chip(ui, pos2(x, r.top() + 25.0), Align2::RIGHT_CENTER, "", &rate_label, Ch::Val, "audio-rate").clicked() {
        cycle(s, k("audio.rate", "rec.arate"));
    }
    let st = Rect::from_min_max(b.min, pos2(b.right(), b.bottom() - 82.0));
    strips(ui, st, s);
    let sg = Rect::from_min_size(pos2(b.left(), st.bottom() + 10.0), vec2(b.width(), 32.0));
    seg_setting(ui, sg, k("audio.tracks", "rec.tracks"), s, None);
    let mix_only = heard(s, Heard::Mix);
    let (_, clicked) = chips(ui, pos2(b.left(), sg.bottom() + 10.0), b.right(), &[("Voice", first(&list(s, "apps.voice")), Ch::Val), ("Music", first(&list(s, "apps.music")), Ch::Val), ("Left out", first(&list(s, "apps.leave")), Ch::Val), ("Mix only", first(&mix_only), Ch::Val)], "audio");
    if clicked.is_some() {
        s.open = Some(T::Audio);
    }
}

fn t_mic(ui: &Ui, r: Rect, s: &mut State, hot: bool) {
    let p = ui.painter().clone();
    let live = on(s, k("audio.mic", "rec.mic"));
    let b = frame(&p, r, T::Mic, live, false, hot);
    let x = chevron(&p, r, hot);
    switch(ui, pos2(x - 18.0, r.top() + 25.0), k("audio.mic", "rec.mic"), s);
    let eq_w = 132.0;
    let left = Rect::from_min_max(b.min, pos2(b.right() - eq_w - 16.0, b.bottom()));
    meter_h(&p, Rect::from_min_size(left.min, vec2(left.width(), 14.0)), if live { loud(s.snap.levels[MICROPHONE]) } else { 0.0 }, SOFT);
    let talk = val(s, "mic.talk");
    let talking = s.get("mic.talk") != 0;
    let on_off = |yes: bool| if yes { Ch::On } else { Ch::Off };
    let (_, clicked) = chips(ui, pos2(left.left(), left.top() + 26.0), left.right(), &[
        ("", if talking { format!("{talk} · {}", val(s, "mic.key")) } else { format!("Open: {}", talk.to_lowercase()) }, Ch::On),
        ("Noise", val(s, "mic.clean"), on_off(s.get("mic.clean") > 0)),
        ("Gate", val(s, "mic.gate"), on_off(s.get("mic.gate") > 0)),
        ("", "Even out".into(), on_off(on(s, "mic.even"))),
        ("", "Never clip".into(), on_off(on(s, "mic.limit"))),
        ("", "Monitor".into(), on_off(on(s, "mic.monitor"))),
        ("Delay", val(s, "mic.delay"), Ch::Val),
    ], "mic");
    match clicked {
        Some(0) => cycle(s, "mic.talk"),
        Some(1) => cycle(s, "mic.clean"),
        Some(2) => cycle(s, "mic.gate"),
        Some(3) => s.set("mic.even", 1 - s.get("mic.even")),
        Some(4) => s.set("mic.limit", 1 - s.get("mic.limit")),
        Some(5) => s.set("mic.monitor", 1 - s.get("mic.monitor")),
        Some(_) => s.open = Some(T::Mic),
        None => {}
    }
    // Tone: three sliders.
    let eq = Rect::from_min_max(pos2(b.right() - eq_w, b.top() - 4.0), b.max);
    rrect(&p, eq, 10.0, al(WELL, 0.7));
    for (i, (k, name)) in [("mic.bass", "Bass"), ("mic.mid", "Voice"), ("mic.treble", "Treble")].into_iter().enumerate() {
        let cx = eq.left() + eq.width() * (i as f32 + 0.5) / 3.0;
        vslider(ui, Rect::from_center_size(pos2(cx, eq.top() + 44.0), vec2(14.0, 52.0)), k, s);
        let db = val(s, k).replace("As it is", "0").replace(" dB", "");
        text(&p, pos2(cx, eq.bottom() - 26.0), Align2::CENTER_CENTER, &db, sb(11.5), if db == "0" { DIM } else { SOFT });
        text(&p, pos2(cx, eq.bottom() - 11.0), Align2::CENTER_CENTER, name, f(10.5), DIM);
    }
}

fn t_video(ui: &Ui, r: Rect, s: &mut State, hot: bool) {
    let p = ui.painter().clone();
    let b = frame(&p, r, T::Video, !s.snap.encoder.is_empty(), false, hot);
    let x = chevron(&p, r, hot);
    let enc_label = if s.snap.hdr { format!("{} · HDR10", studio::encoder(&s.snap.encoder)) } else { studio::encoder(&s.snap.encoder) };
    if !s.snap.encoder.is_empty() {
        chip(ui, pos2(x, r.top() + 25.0), Align2::RIGHT_CENTER, "", &enc_label, Ch::On, "encoder");
    }
    let stats: [(&str, &'static str); 4] = [("Size", k("video.size", "rec.size")), ("Rate", k("video.rate", "rec.rate")), ("Codec", k("video.codec", "rec.codec")), ("Quality", k("video.quality", "rec.quality"))];
    let w = (b.width() - 18.0) / 4.0;
    for (i, (k, key)) in stats.into_iter().enumerate() {
        let c = Rect::from_min_size(pos2(b.left() + i as f32 * (w + 6.0), b.top()), vec2(w, 64.0));
        let resp = menu(ui, c, key, s);
        rrect(&p, c, 10.0, if resp.hovered() { CHIP } else { al(WELL, 0.8) });
        if resp.hovered() {
            edge(&p, c, 10.0, EDGE_HI, 1.0);
        }
        let v = val(s, key).replace(" fps", "");
        let n = num(&p, pos2(c.left() + 12.0, c.top() + 26.0), Align2::LEFT_CENTER, &v, 26.0, TXT, 600.0);
        if k == "Rate" {
            text(&p, pos2(n.right() + 4.0, n.bottom() - 9.0), Align2::LEFT_CENTER, "fps", f(11.0), DIM);
        }
        caps(&p, pos2(c.left() + 12.0, c.bottom() - 13.0), Align2::LEFT_CENTER, k, 9.5, FNT);
        glyph(&p, pos2(c.right() - 12.0, c.bottom() - 13.0), Align2::CENTER_CENTER, ico::DOWN, 8.0, if resp.hovered() { TXT } else { FNT });
    }
    let on_off = |yes: bool| if yes { Ch::On } else { Ch::Off };
    let (_, clicked) = chips(ui, pos2(b.left(), b.top() + 76.0), b.right(), &[
        ("", val(s, k("video.container", "rec.container")), Ch::Val),
        ("", val(s, k("video.rc", "rec.rc")), Ch::Val),
        ("Bit rate", val(s, k("video.bitrate", "rec.bitrate")), Ch::Val),
        ("Size changes", val(s, "video.resize"), Ch::Val),
        ("", "Cursor".into(), on_off(on(s, "video.cursor"))),
        ("", "Clicks".into(), on_off(on(s, "video.clicks"))),
    ], "video");
    match clicked {
        Some(0) => cycle(s, k("video.container", "rec.container")),
        Some(1) => cycle(s, k("video.rc", "rec.rc")),
        Some(2) => s.open = Some(T::Video),
        Some(3) => cycle(s, "video.resize"),
        Some(4) => s.set("video.cursor", 1 - s.get("video.cursor")),
        Some(5) => s.set("video.clicks", 1 - s.get("video.clicks")),
        _ => {}
    }
}

fn t_health(ui: &Ui, r: Rect, s: &State) {
    let p = ui.painter().clone();
    let running = !s.snap.encoder.is_empty();
    let b = frame(&p, r, T::Health, false, false, false);
    let n = num(&p, pos2(b.left(), b.top() + 16.0), Align2::LEFT_CENTER, &format!("{:.1}", s.snap.encoded_fps), 34.0, if running { TXT } else { FNT }, 600.0);
    text(&p, pos2(n.right() + 6.0, n.center().y + 5.0), Align2::LEFT_CENTER, "fps", f(12.0), DIM);
    // The last minute of the frame rate, against the rate asked for.
    let chart = Rect::from_min_size(pos2(b.left(), b.top() + 40.0), vec2(b.width(), 42.0));
    let hist = &s.snap.fps_history;
    if hist.len() > 1 {
        let target = s.snap.fps.max(1) as f32;
        let lo = hist.iter().copied().fold(target * 0.8, f32::min);
        let hi = hist.iter().copied().fold(target * 1.05, f32::max);
        let pts: Vec<Pos2> = hist.iter().enumerate().map(|(i, v)| pos2(chart.left() + chart.width() * i as f32 / (hist.len() - 1) as f32, chart.bottom() - ((v - lo) / (hi - lo)).clamp(0.0, 1.0) * chart.height())).collect();
        let mut mesh = Mesh::default();
        for q in &pts {
            mesh.colored_vertex(*q, al(LIT, 0.18));
            mesh.colored_vertex(pos2(q.x, chart.bottom()), al(LIT, 0.0));
        }
        for i in 0..pts.len().saturating_sub(1) as u32 {
            mesh.add_triangle(2 * i, 2 * i + 1, 2 * i + 2);
            mesh.add_triangle(2 * i + 1, 2 * i + 3, 2 * i + 2);
        }
        p.add(Shape::mesh(mesh));
        p.add(Shape::line(pts, Stroke::new(1.5, LIT)));
    } else {
        p.hline(chart.x_range(), chart.bottom() - 1.0, Stroke::new(1.0, EDGE));
    }
    let words = if running { format!("{} dropped · {:.1} ms", s.snap.dropped, s.snap.encode_ms) } else { "Nothing is being encoded".to_owned() };
    text(&p, pos2(b.left(), b.bottom() - 8.0), Align2::LEFT_CENTER, &words, f(12.0), DIM);
}

fn t_discord(ui: &Ui, r: Rect, s: &mut State, hot: bool) {
    let p = ui.painter().clone();
    let live = on(s, "stage.on");
    let b = frame(&p, r, T::Discord, live, false, hot);
    let x = chevron(&p, r, hot);
    switch(ui, pos2(x - 18.0, r.top() + 25.0), "stage.on", s);
    // What Discord sees: the output window's own picture, or what is captured until there is one.
    let th = Rect::from_min_size(b.min, vec2((b.width() * 0.34).min(150.0), 84.0));
    match s.on_air.as_ref().filter(|_| live).or(s.preview.as_ref()) {
        Some(texture) => image(&p, th, 8.0, texture.id(), cover_uv(th, texture.aspect_ratio())),
        None => rrect(&p, th, 8.0, WELL),
    }
    edge(&p, th, 8.0, if live { al(LIT, 0.5) } else { EDGE_HI }, 1.0);
    if live {
        let air = Rect::from_min_size(th.min + vec2(6.0, 6.0), vec2(48.0, 18.0));
        rrect(&p, air, 3.0, LIT);
        caps(&p, air.center(), Align2::CENTER_CENTER, "On air", 8.5, INK);
    }
    let shows = if s.get("stage.show") == 1 { "Listed programs" } else { "What is recorded" };
    if chip(ui, pos2(b.left(), b.bottom()), Align2::LEFT_BOTTOM, "Shows", shows, Ch::Val, "stage-show").clicked() {
        cycle(s, "stage.show");
    }

    // Its four programs, each on a key, and the program in front.
    let right = Rect::from_min_max(pos2(th.right() + 16.0, b.top()), b.max);
    let slot_w = (right.width() - 4.0 * 6.0) / 5.0;
    for i in 0..5 {
        let c = Rect::from_min_size(pos2(right.left() + i as f32 * (slot_w + 6.0), right.top()), vec2(slot_w, 56.0));
        rrect(&p, c, 10.0, al(WELL, 0.8));
        let ir = Rect::from_center_size(pos2(c.center().x, c.top() + 19.0), vec2(24.0, 24.0));
        let k = if i < 4 { format!("key.stage{}", i + 1) } else { "key.stage0".into() };
        let name = if i < 4 { list(s, &format!("stage.p{}", i + 1)).into_iter().next().unwrap_or_default() } else { String::new() };
        avatar(&p, ir, &name);
        let kv = val(s, &k).replace("Alt + ", "Alt ");
        text(&p, pos2(c.center().x, c.bottom() - 10.0), Align2::CENTER_CENTER, &kv, sb(10.5), DIM);
    }
    let y = right.top() + 74.0;
    text(&p, pos2(right.left(), y), Align2::LEFT_CENTER, "Switch", f(12.0), DIM);
    let combo = format!("{} + {}", val(s, "switch.hold"), val(s, "key.switch.left"));
    let k = keys(&p, pos2(right.left() + 48.0, y), Align2::LEFT_CENTER, &combo, 10.0, true);
    text(&p, pos2(k.right() + 6.0, y), Align2::LEFT_CENTER, "/", f(12.0), DIM);
    keys(&p, pos2(k.right() + 16.0, y), Align2::LEFT_CENTER, &val(s, "key.switch.right"), 10.0, true);
    let may = elide(&p, &format!("May show  {}", list(s, "apps.stage").join(", ")), f(12.0), right.width());
    text(&p, pos2(right.left(), right.bottom() - 4.0), Align2::LEFT_CENTER, &may, f(12.0), DIM);
}

fn t_alerts(ui: &Ui, r: Rect, s: &mut State, hot: bool) {
    let p = ui.painter().clone();
    let b = frame(&p, r, T::Alerts, false, false, hot);
    let x = chevron(&p, r, hot);
    text(&p, pos2(x, r.top() + 25.0), Align2::RIGHT_CENTER, &format!("Sounds  {}–8", val(s, "key.sound1")), f(11.5), FNT);
    // Pictures on their keys: a click picks the file.
    let pw = 58.0;
    for i in 0..4 {
        let c = Rect::from_min_size(pos2(b.left() + i as f32 * (pw + 8.0), b.top()), vec2(pw, pw));
        let key = crate::state::ALERTS[i];
        let resp = hit(ui, c, ("alert", i));
        match file_stem(s, key) {
            Some(name) => {
                let light = i == 0;
                rrect(&p, c, 8.0, if light { Color32::from_rgb(240, 240, 242) } else { Color32::from_rgb(92 - i as u8 * 20, 92 - i as u8 * 20, 96 - i as u8 * 20) });
                edge(&p, c, 8.0, if resp.hovered() { al(LIT, 0.6) } else { al(Color32::WHITE, 0.1) }, 1.0);
                let word: String = name.chars().filter(|c| c.is_alphanumeric()).take(6).collect::<String>().to_uppercase();
                num(&p, c.center(), Align2::CENTER_CENTER, &word, (pw * 0.3).min(c.width() / word.len().max(1) as f32 * 1.6), if light { INK } else { Color32::WHITE }, 700.0);
            }
            None => {
                rrect(&p, c, 8.0, if resp.hovered() { CHIP } else { al(WELL, 0.8) });
                edge(&p, c.shrink(1.0), 7.0, EDGE_HI, 1.0);
                glyph(&p, c.center(), Align2::CENTER_CENTER, ico::ADD, 13.0, if resp.hovered() { TXT } else { FNT });
            }
        }
        if resp.clicked() {
            s.actions.push(Action::PickFile(key, settings::Media::Picture));
        }
        let k = val(s, &format!("key.alert{}", i + 1)).replace("Alt + ", "Alt ");
        text(&p, pos2(c.center().x, c.bottom() + 12.0), Align2::CENTER_CENTER, &k, sb(10.5), DIM);
    }
    // Sounds on theirs.
    let sx = b.left() + 4.0 * (pw + 8.0) + 8.0;
    let sw = (b.right() - sx - 6.0) / 2.0;
    for i in 0..4 {
        let c = Rect::from_min_size(pos2(sx + (i % 2) as f32 * (sw + 6.0), b.top() + (i / 2) as f32 * 38.0), vec2(sw, 32.0));
        let key = crate::state::SOUNDS[i];
        let resp = hit(ui, c, ("sound", i));
        let name = file_stem(s, key);
        rrect(&p, c, 8.0, if resp.hovered() { CAP } else if name.is_some() { CHIP } else { al(WELL, 0.8) });
        match &name {
            Some(n) => {
                for k in 0..7 {
                    let hgt = [6.0, 12.0, 18.0, 10.0, 14.0, 8.0, 4.0][k];
                    rrect(&p, Rect::from_center_size(pos2(c.left() + 12.0 + k as f32 * 4.0, c.center().y), vec2(2.0, hgt)), 1.0, SOFT);
                }
                let n = elide(&p, n, sb(12.0), c.width() - 50.0);
                text(&p, pos2(c.left() + 44.0, c.center().y), Align2::LEFT_CENTER, &n, sb(12.0), TXT);
            }
            None => {
                glyph(&p, pos2(c.left() + 14.0, c.center().y), Align2::CENTER_CENTER, ico::ADD, 10.0, FNT);
                text(&p, pos2(c.left() + 28.0, c.center().y), Align2::LEFT_CENTER, "Sound", f(12.0), FNT);
            }
        }
        if resp.clicked() {
            s.actions.push(Action::PickFile(key, settings::Media::Sound));
        }
    }
    let (_, clicked) = chips(ui, pos2(b.left(), b.bottom() - 24.0), b.right(), &[("For", val(s, "alert.time"), Ch::Val), ("At", val(s, "alert.place"), Ch::Val), ("Size", val(s, "alert.size"), Ch::Val), ("Volume", val(s, "sound.volume").replace(' ', ""), Ch::Val)], "alerts");
    match clicked {
        Some(0) => cycle(s, "alert.time"),
        Some(1) => cycle(s, "alert.place"),
        Some(2) => cycle(s, "alert.size"),
        Some(3) => cycle(s, "sound.volume"),
        _ => {}
    }
}

fn t_library(ui: &Ui, r: Rect, s: &mut State, hot: bool) {
    s.read_new();
    let p = ui.painter().clone();
    let b = frame(&p, r, T::Library, false, false, hot);
    // Search and filters in the header: the search opens the library, a filter picks what shows here.
    let search_w = (r.width() * 0.22).clamp(150.0, 240.0);
    let search = Rect::from_min_size(pos2(r.left() + 220.0, r.top() + 12.0), vec2(search_w, 28.0));
    let resp = hit(ui, search, "search");
    rrect(&p, search, 14.0, WELL);
    edge(&p, search, 14.0, if resp.hovered() { EDGE_HI } else { EDGE }, 1.0);
    glyph(&p, pos2(search.left() + 15.0, search.center().y), Align2::CENTER_CENTER, ico::SEARCH, 11.0, DIM);
    let hint = if s.search.is_empty() { "Search: game, date, 60 fps, hevc".to_owned() } else { s.search.clone() };
    text(&p, pos2(search.left() + 30.0, search.center().y), Align2::LEFT_CENTER, &elide(&p, &hint, f(12.0), search.width() - 40.0), f(12.0), if s.search.is_empty() { FNT } else { TXT });
    if resp.clicked() {
        s.side = 1;
    }
    let free = s.free.map_or(String::new(), |free| format!(" · {} GB free", free >> 30));
    let count = format!("{} files{free}", s.items.len());
    let count_w = wid(&p, &count, f(12.0));
    text(&p, pos2(r.right() - 18.0, r.top() + 26.0), Align2::RIGHT_CENTER, &count, f(12.0), DIM);
    let mut x = search.right() + 10.0;
    let limit = r.right() - 30.0 - count_w;
    let room = Rect::from_min_max(pos2(r.left(), r.top()), pos2(limit, search.bottom() + 4.0));
    for (i, n) in ["All", "Clips", "Recordings", "Screenshots", "Favourites"].iter().enumerate() {
        let kind = if i == s.filter { Ch::On } else { Ch::Val };
        let w = chip_w(&p, "", n, kind);
        if x + 24.0 > limit {
            break;
        }
        if chip_in(ui, room, pos2(x, search.center().y), Align2::LEFT_CENTER, "", n, kind, ("filter", i)).clicked() {
            s.filter = i;
        }
        if x + w > limit {
            kit::fade(&p, Rect::from_min_max(pos2(limit - 28.0, search.top() - 2.0), pos2(limit, search.bottom() + 2.0)), tile_fill(hot), Align2::RIGHT_CENTER, 28.0);
            break;
        }
        x += w + 6.0;
    }
    let shown = s.shown();
    if shown.is_empty() {
        let why = if s.items.is_empty() { "Nothing saved yet: clips, recordings and screenshots show here" } else { "No file matches" };
        text(&p, b.center(), Align2::CENTER_CENTER, why, f(13.0), FNT);
        return;
    }
    let n = ((b.width() + 12.0) / 172.0).floor().max(1.0) as usize;
    let more = shown.len() > n;
    let peek = if more { 56.0 } else { 0.0 };
    let w = (b.width() - peek - (n as f32 - 1.0 + more as u8 as f32) * 12.0) / n as f32;
    let p = p.with_clip_rect(b.expand2(vec2(0.0, 20.0)).intersect(p.clip_rect()));
    for (k, &i) in shown.iter().take(n + more as usize).enumerate() {
        let it = s.items[i].clone();
        let c = Rect::from_min_size(pos2(b.left() + k as f32 * (w + 12.0), b.top()), vec2(w, b.height() - 20.0));
        let resp = hit(ui, c.expand2(vec2(0.0, 10.0)).intersect(b.expand2(vec2(0.0, 20.0))), ("file", &it.path));
        match s.thumbnail(&it.path) {
            Some(texture) => image(&p, c, 8.0, texture.id(), cover_uv(c, texture.aspect_ratio())),
            None => {
                rrect(&p, c, 8.0, WELL);
                glyph(&p, c.center(), Align2::CENTER_CENTER, if it.kind == FileKind::Screenshot { ico::CAMERA } else { ico::VIDEO }, 20.0, FNT);
            }
        }
        edge(&p, c, 8.0, if resp.hovered() { al(LIT, 0.6) } else { al(Color32::WHITE, 0.08) }, 1.0);
        let kind = match it.kind {
            FileKind::Clip => ("Clip", TXT),
            FileKind::Recording => ("Rec", TXT),
            _ => ("Shot", SOFT),
        };
        let k = Rect::from_min_size(c.min + vec2(6.0, 6.0), vec2(caps_w(&p, kind.0, 8.5) + 12.0, 16.0));
        rrect(&p, k, 3.0, al(Color32::BLACK, 0.6));
        caps(&p, k.center(), Align2::CENTER_CENTER, kind.0, 8.5, kind.1);
        let secs = s.details.get(&it.path).and_then(|d| d.info.as_ref()).map_or(0, |i| i.length.as_secs());
        if secs > 0 && it.kind != FileKind::Screenshot {
            let d = kit::mmss(secs as u32);
            let dw = num_w(&p, &d, 12.0, 600.0) + 10.0;
            let dr = Rect::from_min_size(pos2(c.right() - 6.0 - dw, c.bottom() - 22.0), vec2(dw, 16.0));
            rrect(&p, dr, 3.0, al(Color32::BLACK, 0.65));
            num_mid(&p, dr.center(), Align2::CENTER_CENTER, &d, 12.0, TXT, 600.0);
        }
        if s.favorites.contains(&it.path) {
            glyph(&p, pos2(c.right() - 14.0, c.top() + 14.0), Align2::CENTER_CENTER, ico::STAR, 11.0, SOFT);
        }
        let app = if it.app.is_empty() { "Desktop" } else { it.app.as_str() };
        let app_w = wid(&p, app, f(11.0));
        text(&p, pos2(c.left() + 2.0, c.bottom() + 11.0), Align2::LEFT_CENTER, &elide(&p, &it.title(), sb(12.0), c.width() - app_w - 12.0), sb(12.0), TXT);
        text(&p, pos2(c.right() - 2.0, c.bottom() + 11.0), Align2::RIGHT_CENTER, app, f(11.0), DIM);
        if resp.double_clicked() {
            s.actions.push(Action::Open(it.path.clone()));
        } else if resp.clicked() {
            s.selected = Some(it.path.clone());
            s.also.clear();
            s.side = 1;
        }
    }
    if more {
        let band = Rect::from_min_max(pos2(b.right() - peek - 12.0, b.top()), pos2(b.right(), b.bottom() + 20.0));
        kit::fade(&p, band, tile_fill(hot), Align2::RIGHT_CENTER, band.width());
    }
}

/// The output window's sound, for Discord: whose sound, and where it is played.
fn t_stage_sound(ui: &Ui, r: Rect, s: &mut State, hot: bool) {
    let p = ui.painter().clone();
    let live = on(s, "stage.sound") && on(s, "stage.on");
    let b = frame(&p, r, T::Audio, live, false, hot);
    let x = chevron(&p, r, hot);
    switch(ui, pos2(x - 18.0, r.top() + 25.0), "stage.sound", s);
    let output = s.stage_output.as_ref().and_then(|id| s.outputs.iter().find(|output| &output.id == id)).or_else(|| kaleido_engine::quiet_output(&s.outputs));
    let words = match output {
        Some(output) => format!("Played on {}, which you do not hear", output.name),
        None => "No quiet output: install VB-Audio Virtual Cable, or pick one".to_owned(),
    };
    text(&p, pos2(b.left(), b.top() + 8.0), Align2::LEFT_CENTER, &elide(&p, &words, f(12.5), b.width()), f(12.5), if output.is_some() { DIM } else { RED });
    let also = list(s, "apps.stage.sound");
    let (_, clicked) = chips(ui, pos2(b.left(), b.top() + 26.0), b.right(), &[
        ("", "The program on show".into(), if on(s, "stage.sound.shown") { Ch::On } else { Ch::Off }),
        ("Also", if also.is_empty() { "nothing".into() } else { also.join(", ") }, Ch::Val),
        ("Muted", first(&list(s, "apps.stage.mute")), Ch::Val),
    ], "stage-sound");
    match clicked {
        Some(0) => s.set("stage.sound.shown", 1 - s.get("stage.sound.shown")),
        Some(_) => s.open = Some(T::Audio),
        None => {}
    }
    text(&p, pos2(b.left(), b.bottom() - 8.0), Align2::LEFT_CENTER, "In Discord: share Kaleido Output, with sound", f(12.0), FNT);
}

/// The sources of the mode on show: what it captures first, then the ones
/// beside it. A click opens the editor.
fn t_sources(ui: &Ui, r: Rect, s: &mut State, hot: bool) {
    let p = ui.painter().clone();
    let role = if mode() == 1 { RECORD } else { REPLAY };
    let b = frame(&p, r, T::Sources, s.extras.iter().flatten().any(|also| also.roles & role != 0), false, hot);
    let x = chevron(&p, r, hot);
    let first = match (mode(), s.rec_target) {
        (1, None) => "Same as instant replay".to_owned(),
        (1, Some(target)) => s.picked_for(target).map_or("Not there".into(), |source| source.name),
        _ => s.picked().map_or_else(|| s.snap.source.clone(), |source| source.name),
    };
    let mut rows: Vec<(String, String, bool)> = vec![(first.split(" · ").next().unwrap_or_default().to_owned(), "first".into(), true)];
    for also in s.extras.iter().flatten().filter(|also| also.roles & role != 0) {
        let name = s.sources.iter().find(|source| source.target == also.target).map_or("Not there".into(), |source| source.name.clone());
        rows.push((name.split(" · ").next().unwrap_or_default().to_owned(), "beside".into(), true));
    }
    if s.extras.iter().any(Option::is_none) {
        rows.push(("Add a display, camera or window".into(), String::new(), false));
    }
    let shown = rows.len().min(3);
    for (i, (name, note, lit)) in rows.iter().take(shown).enumerate() {
        let y = b.top() + 2.0 + i as f32 * 27.0;
        let n = Rect::from_center_size(pos2(b.left() + 10.0, y + 10.0), vec2(20.0, 20.0));
        rrect(&p, n, 5.0, if *lit { al(SOFT, 0.2) } else { CHIP });
        if *lit {
            text(&p, n.center(), Align2::CENTER_CENTER, &format!("{}", i + 1), sb(11.0), SOFT);
        } else {
            glyph(&p, n.center(), Align2::CENTER_CENTER, ico::ADD, 9.0, DIM);
        }
        let shown_name = elide(&p, name, sb(12.5), b.width() - 40.0 - wid(&p, note, f(11.5)));
        text(&p, pos2(b.left() + 28.0, y + 10.0), Align2::LEFT_CENTER, &shown_name, sb(12.5), if *lit { TXT } else { DIM });
        text(&p, pos2(b.right(), y + 10.0), Align2::RIGHT_CENTER, note, f(11.5), DIM);
    }
    if rows.len() > shown {
        text(&p, pos2(x, r.top() + 25.0), Align2::RIGHT_CENTER, &format!("+{}", rows.len() - shown), sb(11.5), DIM);
    }
}

/// The open Sources tile: what the mode captures first (a display, a part of
/// one, a window), and up to four more beside it, each in this mode, the
/// other, or both.
fn sources_editor(ui: &mut Ui, s: &mut State) {
    let m = mode();
    let role = if m == 1 { RECORD } else { REPLAY };
    let w = ui.available_width();
    let label = |ui: &mut Ui, words: &str, note: &str| {
        let (head, _) = ui.allocate_exact_size(vec2(w, 22.0), Sense::hover());
        caps(ui.painter(), head.left_center(), Align2::LEFT_CENTER, words, 10.5, FNT);
        if !note.is_empty() {
            let galley = ui.painter().layout(note.to_owned(), f(12.0), DIM, w);
            let (at, _) = ui.allocate_exact_size(galley.size() + vec2(0.0, 6.0), Sense::hover());
            ui.painter().galley(at.min, galley, DIM);
        }
    };
    label(ui, if m == 1 { "Recording captures" } else { "Instant replay captures" }, if m == 1 { "A recording can capture another source than instant replay, or another part of the same screen, at its own size, rate and quality." } else { "This is also the preview, the screenshots and the sound." });
    let (line, _) = ui.allocate_exact_size(vec2(w, 40.0), Sense::hover());
    studio::source_picker(ui, Rect::from_min_size(line.min + vec2(0.0, 2.0), vec2(w * 0.62, 36.0)), s, m);
    let display = match if m == 1 { s.recorded() } else { s.target } {
        Target::Display(display) | Target::Region(display, _) => Some(display),
        Target::Window(_) | Target::Camera(_) => None,
    };
    if let Some(display) = display {
        let b = Rect::from_min_max(pos2(line.left() + w * 0.62 + 8.0, line.top() + 2.0), pos2(line.right(), line.bottom() - 2.0));
        if kit::button(ui, b, ("mark", m), "", "Mark a part on the screen", false, kit::Kind::Plain).clicked() {
            s.actions.push(Action::MarkPart(display, m));
        }
    }
    ui.add_space(14.0);
    label(ui, "Also captured", if m == 1 { "Each records to a file of its own beside the first, with the same sound. Each takes an encoder of the graphics card's." } else { "Each keeps its own instant replay; a clip saves the same moments of all of them. Each takes an encoder of the graphics card's." });
    let options = |key: &str| match settings::items().find(|item| item.key == key).map(|item| &item.ctl) {
        Some(Ctl::Drop(options)) => *options,
        _ => &[],
    };
    let (sizes, rates) = (options("video.size"), options("video.rate"));
    for slot in 0..EXTRAS {
        let Some(also) = s.extras[slot].filter(|also| also.roles & role != 0) else { continue };
        let (line, _) = ui.allocate_exact_size(vec2(w, 40.0), Sense::hover());
        let name = s.sources.iter().find(|source| source.target == also.target).map_or("Not there".into(), |source| source.name.clone());
        let both = also.roles == (REPLAY | RECORD);
        let words = if both { format!("{name} · in both") } else { name };
        let room = w - 2.0 * 120.0 - 96.0 - 24.0;
        text(ui.painter(), pos2(line.left(), line.center().y), Align2::LEFT_CENTER, &elide(ui.painter(), &words, sb(13.5), room), sb(13.5), TXT);
        let (offered_sizes, offered_rates) = s.extra_offered(slot);
        let shown = |offered: &[usize], labels: &[&'static str]| offered.iter().map(|&i| labels[i]).collect::<Vec<&str>>();
        let nearest = |offered: &[usize], value: usize| offered.iter().position(|&i| i == value).or_else(|| offered.iter().rposition(|&i| i < value)).unwrap_or(0);
        let remove = Rect::from_min_max(pos2(line.right() - 96.0, line.top() + 4.0), pos2(line.right(), line.bottom() - 4.0));
        let rate_at = Rect::from_min_size(pos2(remove.left() - 8.0 - 120.0, remove.top()), vec2(120.0, remove.height()));
        let size_at = rate_at.translate(vec2(-128.0, 0.0));
        if let Some(i) = kit::dropdown(ui, size_at, ("also-size", slot), &shown(&offered_sizes, sizes), nearest(&offered_sizes, also.size)) {
            s.extras[slot] = Some(Extra { size: offered_sizes[i], ..also });
            s.changed = true;
        }
        if let Some(i) = kit::dropdown(ui, rate_at, ("also-rate", slot), &shown(&offered_rates, rates), nearest(&offered_rates, also.rate)) {
            s.extras[slot] = Some(Extra { rate: offered_rates[i], ..also });
            s.changed = true;
        }
        if kit::button(ui, remove, ("also-remove", slot), "", "Remove", false, kit::Kind::Ghost).clicked() {
            s.remove_from(slot, role);
        }
    }
    // One more: any display or window not captured first, nor in this mode already.
    if s.extras.iter().any(Option::is_none) || s.extras.iter().flatten().any(|also| also.roles & role == 0) {
        let main = match s.target {
            Target::Region(display, _) => Target::Display(display),
            target => target,
        };
        let taken = |target: Target| target == main || s.extras.iter().flatten().any(|also| also.target == target && also.roles & role != 0);
        let choices: Vec<Source> = s.sources.iter().filter(|source| !taken(source.target)).cloned().collect();
        let mut names: Vec<String> = vec!["Add a display, camera or window…".into()];
        names.extend(choices.iter().map(|source| match source.target {
            Target::Window(_) => format!("Window · {}", source.name),
            Target::Camera(_) => format!("Camera · {}", source.name),
            _ => source.name.clone(),
        }));
        let names: Vec<String> = names.iter().map(|name| kit::elide(ui, name, kit::f(13.5), w * 0.62 - 46.0)).collect();
        let names: Vec<&str> = names.iter().map(String::as_str).collect();
        let (line, _) = ui.allocate_exact_size(vec2(w, 44.0), Sense::hover());
        if let Some(i) = kit::dropdown(ui, Rect::from_min_size(line.min + vec2(0.0, 4.0), vec2(w * 0.62, 36.0)), ("also-add", m), &names, 0) {
            if i > 0 && !s.add_to(choices[i - 1].target, role) {
                s.say("Every slot is taken: four sources can be captured beside the first", true);
            }
        }
    }
}

/// The hotkeys that matter in the mode on show; a click on one opens the
/// tile, waiting for its new keys.
fn t_keys(ui: &Ui, r: Rect, s: &mut State, hot: bool) {
    let p = ui.painter().clone();
    let b = frame(&p, r, T::Keys, false, false, hot);
    text(&p, pos2(r.right() - 18.0, r.top() + 25.0), Align2::RIGHT_CENTER, "Click a key, press the new one", f(11.5), FNT);
    let hold = val(s, "switch.hold");
    let cells: Vec<(&str, &str, &'static str, String)> = match mode() {
        2 => vec![
            (ico::LEFT, "Switch, left", "key.switch.left", format!("{hold} + {}", val(s, "key.switch.left"))),
            (ico::RIGHT, "Switch, right", "key.switch.right", format!("{hold} + {}", val(s, "key.switch.right"))),
            (ico::GAME, "Program 1", "key.stage1", val(s, "key.stage1")),
            (ico::GAME, "Program 2", "key.stage2", val(s, "key.stage2")),
            (ico::GAME, "Program 3", "key.stage3", val(s, "key.stage3")),
            (ico::GAME, "Program 4", "key.stage4", val(s, "key.stage4")),
            (ico::WINDOW, "Follow me", "key.stage0", val(s, "key.stage0")),
            (ico::TILES, "Overlay", "key.overlay", val(s, "key.overlay")),
        ],
        1 => [(ico::VIDEO, "Record", "key.record"), (ico::PAUSE, "Pause", "key.pause"), (ico::FLAG, "Bookmark", "key.mark"), (ico::CAMERA, "Screenshot", "key.shot"), (ico::WINDOW, "Window shot", "key.window"), (ico::TILES, "Overlay", "key.overlay"), (ico::SAVE, "Clip", "key.clip"), (ico::MIC, "Talk", "mic.key")].map(|(g, n, k)| (g, n, k, val(s, k))).to_vec(),
        _ => [(ico::SAVE, "Clip", "key.clip"), (ico::FLAG, "Bookmark", "key.mark"), (ico::CAMERA, "Screenshot", "key.shot"), (ico::WINDOW, "Window shot", "key.window"), (ico::TILES, "Overlay", "key.overlay"), (ico::VIDEO, "Record", "key.record"), (ico::PAUSE, "Pause", "key.pause"), (ico::MIC, "Talk", "mic.key")].map(|(g, n, k)| (g, n, k, val(s, k))).to_vec(),
    };
    let w = (b.width() - 3.0 * 8.0) / 4.0;
    let h = (b.height() - 8.0) / 2.0;
    for (i, (g, name, k, v)) in cells.into_iter().enumerate() {
        let c = Rect::from_min_size(pos2(b.left() + (i % 4) as f32 * (w + 8.0), b.top() + (i / 4) as f32 * (h + 8.0)), vec2(w, h));
        let resp = hit(ui, c, ("key", k));
        rrect(&p, c, 10.0, if resp.hovered() { CHIP } else { al(WELL, 0.8) });
        glyph(&p, pos2(c.left() + 14.0, c.top() + 16.0), Align2::CENTER_CENTER, g, 12.0, SOFT);
        text(&p, pos2(c.left() + 26.0, c.top() + 16.0), Align2::LEFT_CENTER, &elide(&p, name, f(12.0), c.width() - 32.0), f(12.0), DIM);
        let v = v.replace("Mouse button ", "Mouse ");
        if k == "mic.key" {
            text(&p, pos2(c.left() + 12.0, c.bottom() - 15.0), Align2::LEFT_CENTER, &v, sb(13.0), TXT);
        } else if keys_w(&p, &v, 10.5) < c.width() - 20.0 {
            keys(&p, pos2(c.left() + 12.0, c.bottom() - 15.0), Align2::LEFT_CENTER, &v, 10.5, false);
        } else {
            text(&p, pos2(c.left() + 12.0, c.bottom() - 15.0), Align2::LEFT_CENTER, &elide(&p, &v, sb(12.0), c.width() - 20.0), sb(12.0), TXT);
        }
        // The key waits for its new keys where its full row is: in the open tile.
        if resp.clicked() {
            if k == "mic.key" {
                s.open = Some(T::Mic);
            } else {
                s.binding = Some(k);
                s.open = Some(T::Keys);
            }
        }
    }
}

// ---------------------------------------------------------------- every option

/// Every setting, a page at a time: the pages down the left, the one picked on the right.
fn every_option(ui: &mut Ui, r: Rect, s: &mut State) {
    let p = ui.painter().clone();
    let shown = settings::shown_pages();
    if !shown.contains(&s.tab) {
        s.tab = shown[0];
    }
    let list = Rect::from_min_size(r.min, vec2(220.0, r.height()));
    rrect(&p, list, R_TILE, TILE);
    edge(&p, list, R_TILE, EDGE, 1.0);
    caps(&p, list.left_top() + vec2(18.0, 22.0), Align2::LEFT_CENTER, "Settings", 11.0, FNT);
    for (i, &page) in shown.iter().enumerate() {
        let row = Rect::from_min_size(list.min + vec2(8.0, 42.0 + i as f32 * 40.0), vec2(list.width() - 16.0, 36.0));
        let resp = hit(ui, row, ("page", page));
        let picked = page == s.tab;
        if picked || resp.hovered() {
            rrect(&p, row, R_TILE - 8.0, if picked { CHIP } else { al(CHIP, 0.6) });
        }
        text(&p, row.left_center() + vec2(16.0, 0.0), Align2::LEFT_CENTER, settings::PAGES[page].0, sb(14.0), if picked { TXT } else { DIM });
        if resp.clicked() {
            s.tab = page;
        }
    }

    let panel = Rect::from_min_max(pos2(list.right() + GAP, r.top()), r.max);
    rrect(&p, panel, R_TILE, TILE);
    edge(&p, panel, R_TILE, EDGE, 1.0);
    let tab = s.tab;
    caps(&p, panel.left_top() + vec2(24.0, 24.0), Align2::LEFT_CENTER, settings::PAGES[tab].0, 11.5, TXT);
    let reset = Rect::from_min_size(pos2(panel.right() - 24.0 - 130.0, panel.top() + 11.0), vec2(130.0, 26.0));
    let resp = hit(ui, reset, "reset");
    rrect(&p, reset, 13.0, if resp.hovered() { CAP } else { CHIP });
    text(&p, reset.center(), Align2::CENTER_CENTER, "Reset this page", sb(12.0), TXT);
    if resp.clicked() {
        settings::reset(s, tab);
    }
    // One column, as wide as reads well.
    let width = (panel.width() - 48.0).min(760.0);
    let area = Rect::from_min_size(pos2(panel.left() + 24.0, panel.top() + 50.0), vec2(width + 14.0, panel.height() - 60.0));
    let mut child = ui.new_child(UiBuilder::new().max_rect(area).id_salt(("every", tab)));
    let faded = ScrollArea::vertical().id_salt(("every-scroll", tab)).auto_shrink(false).show(&mut child, |ui| {
        ui.set_width(width);
        settings::page(ui, tab, s);
    });
    kit::fade_scroll(child.painter(), &faded, TILE);
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_preview_is_no_wider_than_its_picture() {
        let preview = Rect::from_min_size(pos2(0.0, 0.0), vec2(1600.0, 540.0));
        let beside = Rect::from_min_max(pos2(1612.0, 0.0), pos2(2000.0, 172.0));
        let below = Rect::from_min_max(pos2(0.0, 552.0), pos2(1000.0, 724.0));
        let mut rects = [(T::Preview, preview), (T::Replay, beside), (T::Library, below)];
        hug_picture(&mut rects, 16.0 / 9.0);
        assert_eq!(rects[0].1.right(), 960.0);
        assert_eq!(rects[1].1.left(), 972.0);
        assert_eq!(rects[2].1, below);

        let mut alone = [(T::Preview, preview)];
        hug_picture(&mut alone, 16.0 / 9.0);
        assert_eq!(alone[0].1, preview, "with nothing beside it to take the width, the preview keeps it");
    }
}
