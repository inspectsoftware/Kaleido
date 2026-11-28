//! The Studio page, and the drawing helpers the overlay, the switcher and the
//! older pages share.
//!
//! Studio: the scenes, the layers of the one on air and the sound tracks down
//! the left; the program with the light of its own colours behind it, its tools
//! and the microphone's chain in the centre; instant replay, recording and
//! screenshots down the right.
use crate::{
    kit, library,
    settings::{self, Ctl},
    layout::Body,
    state::{Action, EXTRAS, Extra, FileKind, PROGRAM_TRACKS, Page, RECORD, REPLAY, State},
    studio,
};
use eframe::egui::{
    epaint::{Mesh, Shadow, text::VariationCoords},
    text::LayoutJob,
    *,
};
use kaleido_engine::{Heard, LayerKind, MICROPHONE, SYSTEM, SceneLayer, Source, Target};
use std::{hash::Hash, sync::Arc};

// ---------------------------------------------------------------- the look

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


pub(crate) mod ico {
    pub const PHOTO: &str = "\u{EB9F}";
    pub const SETTINGS: &str = "\u{E713}";
    pub const POWER: &str = "\u{E7E8}";
    pub const STOP: &str = "\u{E71A}";
    pub const VIDEO: &str = "\u{E714}";
    pub const CAMERA: &str = "\u{E722}";
    pub const MIC: &str = "\u{E720}";
    pub const VOLUME: &str = "\u{E767}";
    pub const FLAG: &str = "\u{E7C1}";
    pub const PAUSE: &str = "\u{E769}";
    pub const PLAY: &str = "\u{E768}";
    pub const REPLAY: &str = "\u{E81C}";
    pub const MONITOR: &str = "\u{E7F4}";
    pub const DOWN: &str = "\u{E70D}";
    pub const ADD: &str = "\u{E710}";
    pub const SAVE: &str = "\u{E74E}";
    pub const WINDOW: &str = "\u{E737}";
    pub const GAME: &str = "\u{E7FC}";
    pub const SHARE: &str = "\u{E72D}";
    pub const SOUND: &str = "\u{E995}";
    pub const TILES: &str = "\u{ECA5}";
    pub const VIEW: &str = "\u{E890}";
    pub const COLOUR: &str = "\u{E790}";
    pub const FONT: &str = "\u{E8D2}";
    pub const GLOBE: &str = "\u{E774}";
    pub const MUTED: &str = "\u{E74F}";
    pub const INFO: &str = "\u{E946}";
    pub const LOCK: &str = "\u{E72E}";
    pub const FIT: &str = "\u{E740}";
    pub const MORE: &str = "\u{E712}";
}

pub(crate) fn al(c: Color32, a: f32) -> Color32 {
    c.gamma_multiply(a)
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

pub(crate) fn glow(p: &Painter, r: Rect, c: Color32, blur: u8) {
    p.add(Shadow { offset: [0, 0], blur, spread: 0, color: c }.as_shape(r, kit::CORNER));
}

pub(crate) fn edge(p: &Painter, r: Rect, c: Color32, w: f32) {
    kit::outline(p, r, w, c);
}

pub(crate) fn rrect(p: &Painter, r: Rect, c: Color32) {
    p.rect_filled(r, kit::CORNER, c);
}

pub(crate) fn image(p: &Painter, r: Rect, tex: TextureId, uv: Rect) {
    p.add(epaint::RectShape::filled(r, kit::CORNER, Color32::WHITE).with_texture(tex, uv));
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
pub(crate) fn hit(ui: &Ui, r: Rect, salt: impl Hash + std::fmt::Debug) -> Response {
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
        rrect(p, cap.translate(vec2(0.0, 2.0)), under);
        rrect(p, cap, fill);
        p.line_segment([cap.left_top() + vec2(4.0, 0.5), cap.right_top() + vec2(-4.0, 0.5)], Stroke::new(1.0, al(Color32::WHITE, 0.08)));
        text(p, cap.center(), Align2::CENTER_CENTER, k, sb(size), fg);
        x += cw;
    }
    r
}

/// A program, a display or a channel as a small square picture: a letter on
/// grey for a program, the glyph for the rest.
pub(crate) fn avatar(p: &Painter, r: Rect, name: &str) {
    let s = r.width();
    let c = r.center();
    let lower = name.to_lowercase();
    match lower.as_str() {
        "mix" | "everything" => {
            p.rect_filled(Rect::from_center_size(c, Vec2::splat(2.0 * (s * 0.48))), kit::CORNER, al(LIT, 0.12));
            glyph(p, c, Align2::CENTER_CENTER, ico::SOUND, s * 0.5, LIT);
        }
        "mic" | "microphone" => {
            p.rect_filled(Rect::from_center_size(c, Vec2::splat(2.0 * (s * 0.48))), kit::CORNER, al(LIT, 0.12));
            glyph(p, c, Align2::CENTER_CENTER, ico::MIC, s * 0.5, LIT);
        }
        "what discord sees" => {
            p.rect_filled(Rect::from_center_size(c, Vec2::splat(2.0 * (s * 0.48))), kit::CORNER, al(LIT, 0.12));
            glyph(p, c, Align2::CENTER_CENTER, ico::SHARE, s * 0.48, LIT);
        }
        "free" => {
            let well = Rect::from_center_size(c, Vec2::splat(s * 0.92));
            p.rect_stroke(well, kit::CORNER, Stroke::new(1.0, FNT), StrokeKind::Middle);
            kit::sign(p, well, true, FNT);
        }
        "" => {
            rrect(p, r, CHIP);
            glyph(p, c, Align2::CENTER_CENTER, ico::GAME, s * 0.55, DIM);
        }
        _ if lower.starts_with("display") || lower.starts_with("screen") || lower.starts_with("part of") => {
            rrect(p, r, Color32::from_rgb(58, 58, 62));
            glyph(p, c, Align2::CENTER_CENTER, ico::MONITOR, s * 0.5, TXT);
        }
        _ => {
            rrect(p, r, Color32::from_rgb(66, 66, 70));
            edge(p, r, al(Color32::WHITE, 0.08), 1.0);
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
    p.add(Shadow { offset: [0, 2], blur: 10, spread: 0, color: al(Color32::BLACK, 0.6) }.as_shape(r, kit::CORNER));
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

/// The next choice of a setting this PC can do, round to the first again.
fn cycle(s: &mut State, key: &'static str) {
    let offered = offered(s, key);
    let at = offered.iter().position(|&i| i == s.chosen(key)).unwrap_or(0);
    s.set(key, offered[(at + 1) % offered.len()]);
}

/// Loudness as the meters show it: -48 dB to 0 dB across.
fn loud(level: f32) -> f32 {
    ((20.0 * level.max(1e-6).log10() + 48.0) / 48.0).clamp(0.0, 1.0)
}

/// The programs heard on `to`, as the engine sorted them.
fn heard(s: &State, to: Heard) -> Vec<String> {
    s.snap.audio_apps.iter().filter(|(_, heard)| *heard == to).map(|(name, _)| name.clone()).collect()
}

/// A step of the microphone's chain, in the order its sound goes through them.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Step {
    Input,
    Noise,
    Eq,
    Levels,
    Plugin,
    Track,
}

/// The Studio page, as variant F lays it out: the scenes, the layers of the one
/// on air and the sound down the left; the program, the tools under it and the
/// microphone's chain in the centre; instant replay, recording and screenshots
/// down the right.
pub fn show(ui: &mut Ui, body: Body, s: &mut State) {
    left(ui, body.left, s);
    centre(ui, body.centre, s);
    right(ui, body.right, s);
    also_panel(ui, body.centre, s);
}

/// Opens a section of the settings.
pub(crate) fn to_settings(s: &mut State, section: &str) {
    (s.page, s.tab, s.open) = (Page::Settings, settings::section_at(section), None);
}

/// A menu of a setting's choices this PC can do, opened by a click on `resp`; a pick sets it.
pub(crate) fn setting_menu(ui: &Ui, resp: &Response, r: Rect, title: &str, key: &'static str, s: &mut State) {
    let offered = offered(s, key);
    let all = options(key);
    let chosen = s.chosen(key);
    let items: Vec<(&str, &str)> = offered.iter().map(|&i| (all[i], if i == chosen { "In use" } else { "" })).collect();
    if let Some(i) = kit::menu(ui, resp, r, title, &items) {
        s.set(key, offered[i]);
    }
}

fn flip(s: &mut State, key: &'static str) {
    s.set(key, 1 - s.get(key).min(1));
}

fn plural(n: usize, one: &str, many: &str) -> String {
    format!("{n} {}", if n == 1 { one } else { many })
}

/// A level in decibels, for the number font; a dash for silence.
fn db(level: f32) -> String {
    if level < 0.0005 { "–".to_owned() } else { format!("{:.1}", 20.0 * level.log10()) }
}

/// A row in a tray, lit while hovered or `on`.
fn row(ui: &Ui, r: Rect, salt: impl Hash + std::fmt::Debug, on: bool) -> Response {
    let resp = hit(ui, r, salt);
    if on || resp.hovered() {
        ui.painter().rect_filled(r, kit::CORNER, if on { kit::NESTED } else { kit::RAISED });
    }
    resp
}

fn left(ui: &mut Ui, r: Rect, s: &mut State) {
    let scenes = Rect::from_min_size(r.min, vec2(r.width(), scenes_height(s)));
    scenes_tray(ui, scenes, s, false);
    let layer_rows = s.scenes.get(s.active_scene).map_or(0, |scene| scene.layers.len()) + 1;
    let sound_h = 50.0 + 32.0 * tracks(s).len().min(4) as f32;
    let room = r.bottom() - scenes.bottom() - 24.0 - sound_h;
    let layers_h = (50.0 + 32.0 * layer_rows as f32).min(room).max(50.0 + 32.0 * 2.0);
    let layers = Rect::from_min_size(pos2(r.left(), scenes.bottom() + 12.0), vec2(r.width(), layers_h));
    layers_tray(ui, layers, s);
    sound_tray(ui, Rect::from_min_max(pos2(r.left(), layers.bottom() + 12.0), r.max), s);
}

/// The most scenes the tray shows at once; more scroll inside it.
const SCENE_ROWS: usize = 4;

/// The height of the scenes' tray: a row for each up to `SCENE_ROWS`, and the transition under them.
pub(crate) fn scenes_height(s: &State) -> f32 {
    42.0 + 32.0 * s.scenes.len().min(SCENE_ROWS) as f32 + 31.0 + 36.0 + 8.0
}

/// The scenes, the one on air marked: a click puts one on air. Under them, how
/// one scene gives way to the next.
pub(crate) fn scenes_tray(ui: &mut Ui, r: Rect, s: &mut State, live: bool) {
    let p = ui.painter().clone();
    let count = plural(s.scenes.len(), "scene", "scenes");
    let note = if live { "Click one to put it on air" } else { count.as_str() };
    let (inner, _) = kit::Head { title: "Scenes", note, room: 30.0, ..Default::default() }.draw(&p, r);
    let add = Rect::from_center_size(pos2(r.right() - 29.0, r.top() + 25.0), vec2(30.0, 30.0));
    if kit::action(ui, add, "scene-add", ico::ADD, "", true).on_hover_text("A new scene: name it on the Scenes page").clicked() {
        to_settings(s, "Scenes");
    }
    let held = s.snap.recording.is_some() || s.snap.streaming.is_some();
    let mut put_on_air = None;
    let list = Rect::from_min_size(inner.min, vec2(inner.width(), 32.0 * s.scenes.len().min(SCENE_ROWS) as f32));
    let mut child = ui.new_child(UiBuilder::new().max_rect(list).id_salt(("scenes", live)));
    let faded = ScrollArea::vertical().id_salt(("scenes-scroll", live)).auto_shrink(false).show(&mut child, |ui| {
        ui.spacing_mut().item_spacing.y = 0.0;
        for (i, scene) in s.scenes.iter().enumerate() {
            let (r, _) = ui.allocate_exact_size(vec2(list.width(), 32.0), Sense::hover());
            let p = ui.painter();
            let on = i == s.active_scene;
            let resp = row(ui, r, ("scene", i), on);
            let c = pos2(r.left() + 11.5, r.center().y);
            if on {
                kit::dot(p, c, if held { RED } else { TXT });
            } else {
                kit::ring(p, c);
            }
            let layers = p.text(pos2(r.right() - 8.0, r.center().y - 1.0), Align2::RIGHT_CENTER, plural(scene.layers.len(), "layer", "layers"), f(12.0), kit::MUTED);
            let name = elide(p, &scene.name, f(13.0), layers.left() - r.left() - 34.0);
            p.text(pos2(r.left() + 25.0, r.center().y - 1.0), Align2::LEFT_CENTER, name, f(13.0), TXT);
            if resp.clicked() && !on {
                put_on_air = Some(i);
            }
            if !on {
                resp.on_hover_text("Put it on air");
            }
        }
    });
    kit::fade_scroll(child.painter(), &faded, kit::SURFACE);
    if let Some(i) = put_on_air {
        s.actions.push(Action::SwitchScene(i));
    }
    let y = list.bottom();
    p.text(pos2(inner.left() + 8.0, y + 18.5), Align2::LEFT_CENTER, "Transition", f(12.0), FNT);
    let kinds = ["Cut", "Fade", "Slide", "Wipe"];
    let seg = Rect::from_min_size(pos2(inner.left() + 8.0, y + 31.0), vec2(kit::choice_w(ui, &kinds, 7.0, 3.0), 32.0));
    if let Some(i) = kit::choice(ui, seg, "transition", &kinds, Some(s.get("scene.transition")), 7.0, 3.0) {
        s.set("scene.transition", i);
    }
    let ms = val(s, "scene.duration");
    let ms_w = kit::text_w(ui, &ms, kit::din(13.0)) + 12.0;
    let ms_at = Rect::from_min_max(pos2(inner.right() - ms_w, seg.top()), pos2(inner.right(), seg.bottom()));
    let resp = hit(ui, ms_at, "transition-ms");
    if resp.hovered() {
        p.rect_filled(ms_at, kit::CORNER, kit::RAISED);
    }
    kit::num(&p, ms_at.center(), Align2::CENTER_CENTER, &ms, 13.0, kit::MUTED);
    setting_menu(ui, &resp.on_hover_text("How long the transition takes"), ms_at, "Between scenes", "scene.duration", s);
}

fn layer_glyph(s: &State, kind: &LayerKind) -> &'static str {
    match kind {
        LayerKind::MainCapture => match s.target {
            Target::Window(_) => ico::WINDOW,
            Target::Camera(_) => ico::VIDEO,
            _ => ico::MONITOR,
        },
        LayerKind::Color(_) => ico::COLOUR,
        LayerKind::Image(_) => ico::PHOTO,
        LayerKind::Text(_) => ico::FONT,
        LayerKind::Web { .. } => ico::GLOBE,
    }
}

/// A layer's name and what it holds, in a few words.
fn layer_words(s: &State, layer: &SceneLayer) -> (String, String) {
    match &layer.kind {
        LayerKind::MainCapture => {
            let name = s.snap.source.split(" · ").next().filter(|name| !name.is_empty()).unwrap_or("The capture").to_owned();
            let (w, h) = s.snap.input;
            (name, if w > 0 { format!("{w}×{h}") } else { String::new() })
        }
        LayerKind::Color([r, g, b, _]) => (layer.name.clone(), format!("#{r:02X}{g:02X}{b:02X}, {:.0} %", layer.opacity * 100.0)),
        LayerKind::Image(path) => (layer.name.clone(), path.file_name().map(|name| name.to_string_lossy().into_owned()).unwrap_or_default()),
        LayerKind::Text(text) => (layer.name.clone(), text.clone()),
        LayerKind::Web { url, .. } => (layer.name.clone(), url.split("://").last().unwrap_or(url).to_owned()),
    }
}

/// The layers of the scene on air, bottom first: each shown or hidden by its eye,
/// moved or removed from its menu; and a new one added.
fn layers_tray(ui: &Ui, r: Rect, s: &mut State) {
    let p = ui.painter().clone();
    let Some(scene) = s.scenes.get(s.active_scene).cloned() else {
        kit::tray(&p, r, TXT, "Layers", "");
        return;
    };
    let title = format!("Layers in {}", scene.name);
    let note = format!("{} of {} shown", scene.layers.iter().filter(|layer| layer.visible).count(), scene.layers.len());
    let (inner, _) = kit::Head { title: &title, note: &note, ..Default::default() }.draw(&p, r);
    let fit = ((inner.height() + 0.5) / 32.0).floor() as usize;
    let listed = scene.layers.len().min(fit.saturating_sub(1));
    let (mut change, count) = (None, scene.layers.len());
    for (i, layer) in scene.layers.iter().enumerate().take(listed) {
        let r = Rect::from_min_size(pos2(inner.left(), inner.top() + 32.0 * i as f32), vec2(inner.width(), 32.0));
        let eye = Rect::from_center_size(pos2(r.right() - 8.0 - 15.0, r.center().y), vec2(30.0, 24.0));
        let resp = row(ui, Rect::from_min_max(r.min, pos2(eye.left(), r.bottom())), ("layer", i), false);
        let eye_resp = hit(ui, eye, ("eye", i));
        if resp.hovered() || eye_resp.hovered() {
            p.rect_filled(r, kit::CORNER, kit::RAISED);
        }
        p.text(pos2(r.left() + 15.0, r.center().y), Align2::CENTER_CENTER, layer_glyph(s, &layer.kind), kit::icon(14.0), FNT);
        let (name, detail) = layer_words(s, layer);
        let name_r = p.text(pos2(r.left() + 32.0, r.center().y - 1.0), Align2::LEFT_CENTER, elide(&p, &name, f(13.0), eye.left() - r.left() - 40.0), f(13.0), if layer.visible { TXT } else { FNT });
        let room = eye.left() - name_r.right() - 14.0;
        if room > 20.0 && !detail.is_empty() {
            p.text(pos2(name_r.right() + 8.0, r.center().y - 1.0), Align2::LEFT_CENTER, elide(&p, &detail, f(12.0), room), f(12.0), FNT);
        }
        if eye_resp.hovered() {
            p.rect_filled(eye, kit::CORNER, kit::NESTED);
        }
        let eye_c = if layer.visible { if eye_resp.hovered() { TXT } else { kit::MUTED } } else { al(kit::MUTED, 0.35) };
        p.text(eye.center(), Align2::CENTER_CENTER, ico::VIEW, kit::icon(14.0), eye_c);
        if eye_resp.on_hover_text(if layer.visible { "Hide it" } else { "Show it" }).clicked() {
            change = Some((i, 0));
        }
        let items = [("Move up", ""), ("Move down", ""), (if layer.visible { "Hide" } else { "Show" }, ""), ("-", ""), ("Remove", "")];
        match kit::menu(ui, &resp, r, &name, &items) {
            Some(0) if i > 0 => change = Some((i, 1)),
            Some(1) if i + 1 < count => change = Some((i, 2)),
            Some(2) => change = Some((i, 0)),
            Some(4) => change = Some((i, 3)),
            _ => {}
        }
    }
    let layers = &mut s.scenes[s.active_scene].layers;
    match change {
        Some((i, 0)) => layers[i].visible = !layers[i].visible,
        Some((i, 1)) => layers.swap(i, i - 1),
        Some((i, 2)) => layers.swap(i, i + 1),
        Some((i, _)) => drop(layers.remove(i)),
        None => {}
    }
    s.changed |= change.is_some();
    let add = Rect::from_min_size(pos2(inner.left(), inner.top() + 32.0 * listed as f32), vec2(inner.width(), 32.0));
    let resp = row(ui, add, "layer-add", false);
    p.text(pos2(add.left() + 15.0, add.center().y), Align2::CENTER_CENTER, ico::ADD, kit::icon(14.0), FNT);
    p.text(pos2(add.left() + 32.0, add.center().y - 1.0), Align2::LEFT_CENTER, "Add a source", f(13.0), FNT);
    let items = [("The capture", ""), ("A colour behind it", ""), ("A picture…", ""), ("-", ""), ("Text or a web page", "Scenes page")];
    let at = s.active_scene;
    match kit::menu(ui, &resp, add, "Add to this scene", &items) {
        Some(0) => s.scenes[at].layers.push(SceneLayer::main_capture()),
        Some(1) => s.scenes[at].layers.push(SceneLayer { name: "Dark backdrop".into(), visible: true, rect: [0.0, 0.0, 1.0, 1.0], opacity: 0.85, kind: LayerKind::Color([16, 16, 22, 255]) }),
        Some(2) => s.actions.push(Action::PickLayerImage(at)),
        Some(_) => to_settings(s, "Scenes"),
        None => return,
    }
    s.changed = true;
}

/// Where a track's sound comes from, which says what turns it off and what sets its level.
#[derive(Clone, PartialEq, Debug)]
pub(crate) enum Feed {
    Mix,
    Mic,
    Program(String),
    /// Several programs, by the setting that lists them: games, voice chat, music.
    Group,
}

pub(crate) struct Track {
    pub id: String,
    pub name: String,
    pub level: f32,
    pub feed: Feed,
}

/// Instant replay's sound as its tracks setting lays it out, each with its loudness now.
pub(crate) fn tracks(s: &State) -> Vec<Track> {
    let system = on(s, "audio.system");
    let mic = on(s, "audio.mic");
    let level_at = |track: usize, fallback: f32| if system { s.snap.track_levels.get(track).copied().unwrap_or(fallback) } else { 0.0 };
    let voice = if mic { s.snap.levels[MICROPHONE] } else { 0.0 };
    let mix = Track { id: "T1".into(), name: "Mix".into(), level: level_at(0, s.snap.levels[SYSTEM]), feed: Feed::Mix };
    let mic_on = |id: &str, level: f32| Track { id: id.into(), name: "Mic".into(), level: if mic { level } else { 0.0 }, feed: Feed::Mic };
    let group = |track: usize, name: &str| Track { id: format!("T{}", track + 1), name: name.into(), level: level_at(track, 0.0), feed: Feed::Group };
    match s.get("audio.tracks") {
        0 => vec![mix, mic_on("in T1", voice)],
        1 => vec![mix, group(1, "Games"), mic_on("T3", s.snap.track_levels.get(2).copied().unwrap_or(voice)), group(3, "Voice"), group(4, "Music")],
        _ => {
            let mut out = vec![mix, mic_on("T2", s.snap.track_levels.get(1).copied().unwrap_or(voice))];
            out.extend((2..2 + PROGRAM_TRACKS).map(|track| match heard(s, Heard::Track(track)).into_iter().next() {
                Some(name) => Track { id: format!("T{}", track + 1), name: name.clone(), level: level_at(track, 0.0), feed: Feed::Program(name.to_lowercase()) },
                None => group(track, "Free"),
            }));
            out
        }
    }
}

/// Where a track's level is set, 0 to 1, for those that have one.
fn gain_of(s: &State, feed: &Feed) -> Option<f32> {
    match feed {
        Feed::Mix => Some(s.knob[SYSTEM]),
        Feed::Mic => Some(s.knob[MICROPHONE]),
        Feed::Program(name) => Some(s.app_gains.get(name).copied().unwrap_or(1.0) / 2.0),
        Feed::Group => None,
    }
}

fn set_gain(s: &mut State, feed: &Feed, at: f32) {
    let at = at.clamp(0.0, 1.0);
    match feed {
        Feed::Mix => s.knob[SYSTEM] = at,
        Feed::Mic => s.knob[MICROPHONE] = at,
        Feed::Program(name) if (at * 2.0 - 1.0).abs() < 0.03 => drop(s.app_gains.remove(name)),
        Feed::Program(name) => drop(s.app_gains.insert(name.clone(), at * 2.0)),
        Feed::Group => return,
    }
    s.changed = true;
}

/// The settings that let a track into instant replay (and so the stream) and into recordings.
fn switches(feed: &Feed) -> Option<[&'static str; 2]> {
    match feed {
        Feed::Mix => Some(["audio.system", "rec.system"]),
        Feed::Mic => Some(["audio.mic", "rec.mic"]),
        Feed::Program(_) | Feed::Group => None,
    }
}

/// Muted is silent everywhere: in instant replay, on the stream and in recordings.
fn muted(s: &State, feed: &Feed) -> Option<bool> {
    match feed {
        Feed::Program(name) => Some(s.app_gains.get(name).is_some_and(|gain| *gain < 0.001)),
        Feed::Group => None,
        _ => switches(feed).map(|keys| keys.iter().all(|key| !on(s, key))),
    }
}

fn mute(s: &mut State, feed: &Feed) {
    let heard = !muted(s, feed).unwrap_or(true);
    match feed {
        Feed::Mix | Feed::Mic => switches(feed).into_iter().flatten().for_each(|key| s.set(key, usize::from(!heard))),
        Feed::Program(name) if s.app_gains.get(name).is_some_and(|gain| *gain < 0.001) => drop(s.app_gains.remove(name)),
        Feed::Program(name) => drop(s.app_gains.insert(name.clone(), 0.0)),
        Feed::Group => return,
    }
    s.changed = true;
}

/// Each track: its loudness, its level (the white tick, dragged), and its mute.
fn sound_tray(ui: &Ui, r: Rect, s: &mut State) {
    let p = ui.painter().clone();
    let list = tracks(s);
    let real = list.iter().filter(|track| track.id.starts_with('T')).count();
    let note = format!("{}, {}", plural(real, "track", "tracks"), ["mixed", "mix and separate", "per program"][s.get("audio.tracks").min(2)]);
    let (inner, note_at) = kit::Head { title: "Sound", note: &note, ..Default::default() }.draw(&p, r);
    let resp = hit(ui, note_at.expand2(vec2(4.0, 6.0)), "tracks").on_hover_text("How the sound is split into tracks");
    setting_menu(ui, &resp, note_at, "Tracks", "audio.tracks", s);
    for (i, track) in list.iter().enumerate() {
        let r = Rect::from_min_size(pos2(inner.left(), inner.top() + 32.0 * i as f32), vec2(inner.width(), 32.0));
        if r.bottom() > inner.bottom() + 8.5 {
            break;
        }
        let (y, x) = (r.center().y, r.left() + 8.0);
        p.text(pos2(x, y), Align2::LEFT_CENTER, &track.id, kit::din(12.0), FNT);
        p.text(pos2(x + 28.0, y - 1.0), Align2::LEFT_CENTER, elide(&p, &track.name, f(13.0), 60.0), f(13.0), if track.feed == Feed::Group && track.name == "Free" { FNT } else { TXT });
        let button = Rect::from_center_size(pos2(r.right() - 8.0 - 12.0, y), vec2(24.0, 24.0));
        let level_x = button.left() - 10.0;
        let bar = Rect::from_min_max(pos2(x + 100.0, y - 3.0), pos2(level_x - 50.0, y + 3.0));
        let gain = gain_of(s, &track.feed);
        if gain.is_some() {
            let drag = ui.interact(bar.expand2(vec2(4.0, 10.0)), Id::NULL.with(("wall-gain", i, &track.name)), Sense::click_and_drag());
            if drag.hovered() || drag.dragged() {
                ui.ctx().set_cursor_icon(CursorIcon::ResizeHorizontal);
            }
            if let Some(at) = drag.interact_pointer_pos().filter(|_| drag.dragged() || drag.clicked()) {
                set_gain(s, &track.feed, (at.x - bar.left()) / bar.width());
            }
            let words = match &track.feed {
                Feed::Program(_) => format!("{}: {:.0} %. Drag to change", track.name, gain.unwrap_or(0.5) * 200.0),
                _ => format!("{}: {:+.1} dB. Drag to change", track.name, crate::state::decibels(gain.unwrap_or(0.0))),
            };
            drag.on_hover_text(words);
        }
        kit::meter(&p, bar, loud(track.level), gain_of(s, &track.feed));
        kit::num(&p, pos2(level_x, y), Align2::RIGHT_CENTER, &db(track.level), 12.0, FNT);
        if let Some(is_muted) = muted(s, &track.feed) {
            let words = if is_muted { format!("Turn {} on", track.name) } else { format!("Mute {}", track.name) };
            if kit::action(ui, button, ("mute", i), if is_muted { ico::MUTED } else { ico::VOLUME }, "", true).on_hover_text(words).clicked() {
                mute(s, &track.feed);
            }
        }
    }
}

fn centre(ui: &Ui, r: Rect, s: &mut State) {
    let chain = Rect::from_min_max(pos2(r.left(), r.bottom() - chain_height(s)), r.max);
    let tools = Rect::from_min_max(pos2(r.left(), chain.top() - 52.0), pos2(r.right(), chain.top() - 12.0));
    let p = ui.painter().clone();
    let scene = s.scenes.get(s.active_scene).map_or_else(|| "No".to_owned(), |scene| scene.name.clone());
    let title = p.text(pos2(r.left() + 4.0, r.top() + 10.0), Align2::LEFT_CENTER, format!("{scene} scene"), sb(14.0), TXT);
    let kept: Vec<&str> = [(s.snap.streaming.is_some(), "on the stream"), (s.snap.recording.is_some(), "in the recording"), (s.snap.replay.is_some(), "in instant replay")].into_iter().filter(|(yes, _)| *yes).map(|(_, words)| words).collect();
    let about = match kept.as_slice() {
        [] => "Not kept: nothing is recording".to_owned(),
        [one] => (*one).to_owned(),
        [rest @ .., last] => format!("{} and {last}", rest.join(", ")),
    };
    let about = about[..1].to_uppercase() + &about[1..];
    let (w, h) = s.snap.output;
    let shape = if w > 0 { format!("{}, {w}×{h}, {} fps", s.snap.source.split(" · ").next().unwrap_or_default(), s.snap.fps) } else { String::new() };
    let shape_r = p.text(pos2(r.right() - 4.0, r.top() + 10.0), Align2::RIGHT_CENTER, &shape, f(12.0), FNT);
    p.text(pos2(title.right() + 12.0, r.top() + 10.0), Align2::LEFT_CENTER, elide(&p, &about, f(12.0), shape_r.left() - title.right() - 24.0), f(12.0), FNT);
    let area = Rect::from_min_max(pos2(r.left(), r.top() + 32.0), pos2(r.right(), tools.top() - 12.0));
    let pic = program(ui, area, s, true);
    if s.pick.is_none() {
        outlines(&p, pic, s);
        badges(ui, pic, s);
    }
    tools_tray(ui, tools, s);
    mic_chain(ui, chain, s);
}

#[cfg_attr(not(test), allow(dead_code))]
/// Where the program's picture is on the Studio page in a window this large.
pub fn preview_rect(full: Rect, s: &State) -> Rect {
    let r = crate::layout::body(full, Page::Studio, false).centre;
    let chain_top = r.bottom() - chain_height(s);
    picture_in(Rect::from_min_max(pos2(r.left(), r.top() + 32.0), pos2(r.right(), chain_top - 64.0)), s.preview.as_ref())
}

/// The picture as large as fits in `area`, in its middle.
fn picture_in(area: Rect, texture: Option<&TextureHandle>) -> Rect {
    let aspect = texture.map_or(16.0 / 9.0, |texture| texture.aspect_ratio());
    fit(area, vec2(aspect, 1.0))
}

/// The program as large as fits in `area`, with the soft light of its own colours
/// behind it. Instant replay's picture of a moment back stands in for it while
/// one is being looked at (`peek`). Returns where the picture went.
pub(crate) fn program(ui: &Ui, area: Rect, s: &mut State, peek: bool) -> Rect {
    let p = ui.painter().clone();
    let marking = s.pick.is_some();
    let peeked = peeking(s).filter(|_| peek && !marking).map(|(texture, _)| texture);
    let texture = peeked.or_else(|| s.preview.clone());
    let pic = picture_in(area, texture.as_ref());
    p.rect_filled(pic, kit::CORNER, kit::WELL);
    match (&s.snap.problem, &texture) {
        (Some(problem), _) => {
            let words = p.layout(problem.clone(), f(14.0), DIM, pic.width() * 0.7);
            p.galley(pic.center() - words.size() / 2.0, words, DIM);
        }
        (None, Some(texture)) => image(&p, pic, texture.id(), Rect::from_min_max(Pos2::ZERO, pos2(1.0, 1.0))),
        (None, None) => drop(p.text(pic.center(), Align2::CENTER_CENTER, "Starting capture", f(14.0), FNT)),
    }
    kit::outline(&p, pic, 1.0, kit::STROKE_HI);
    if let Some(at) = s.countdown {
        p.rect_filled(Rect::from_center_size(pic.center(), Vec2::splat(92.0)), kit::CORNER, al(Color32::BLACK, 0.75));
        kit::num(&p, pic.center(), Align2::CENTER_CENTER, &format!("{}", (at - s.t).ceil().max(1.0) as u32), 54.0, Color32::WHITE);
    }
    if marking {
        studio::mark_part(ui, pic, s);
    }
    pic
}

/// Instant replay's picture of a moment back, while one is being looked at, and how far back.
fn peeking(s: &State) -> Option<(TextureHandle, std::time::Duration)> {
    s.replay_preview.as_ref().filter(|(_, _, at)| s.t - *at < 6.0).map(|(texture, back, _)| (texture.clone(), *back))
}

fn dashed(p: &Painter, r: Rect, c: Color32) {
    let corners = [r.left_top(), r.right_top(), r.right_bottom(), r.left_bottom(), r.left_top()];
    p.extend(Shape::dashed_line(&corners, Stroke::new(1.0, c), 4.0, 3.0));
}

/// Where the scene's layers lie on the picture, and where alerts show.
fn outlines(p: &Painter, pic: Rect, s: &State) {
    let at = |[x, y, w, h]: [f32; 4]| Rect::from_min_size(pic.min + vec2(x * pic.width(), y * pic.height()), vec2(w * pic.width(), h * pic.height()));
    let full = |rect: [f32; 4]| rect[0] < 0.01 && rect[1] < 0.01 && rect[2] > 0.99 && rect[3] > 0.99;
    for layer in s.scenes.get(s.active_scene).into_iter().flat_map(|scene| &scene.layers) {
        if layer.visible && !full(layer.rect) {
            dashed(p, at(layer.rect).shrink(0.5), al(Color32::WHITE, 0.55));
        }
    }
    if s.alerts().iter().any(Option::is_some) {
        let h = [0.2, 0.34, 0.6][s.get("alert.size").min(2)];
        let w = (h * 16.0 / 9.0 * pic.height() / pic.width()).min(1.0);
        let m = 0.03;
        let (x, y) = match s.get("alert.place") {
            0 => ((1.0 - w) / 2.0, (1.0 - h) / 2.0),
            1 => (m, m),
            2 => (1.0 - w - m, m),
            3 => (m, 1.0 - h - m),
            _ => (1.0 - w - m, 1.0 - h - m),
        };
        let r = at([x, y, w, h]);
        dashed(p, r, al(Color32::WHITE, 0.55));
        kit::label(p, r.left_bottom() + vec2(6.0, -32.0), false, Some(kit::STREAM), "", "Alerts show here", "", kit::MUTED);
    }
}

/// What is happening to the picture, written over its corners.
fn badges(ui: &Ui, pic: Rect, s: &mut State) {
    let p = ui.painter().clone();
    let mut y = pic.top() + 12.0;
    if let Some(time) = s.snap.recording {
        let (c, words) = if s.snap.paused { (kit::MUTED, "Paused") } else { (RED, "Recording") };
        y = kit::label(&p, pos2(pic.left() + 12.0, y), false, Some(c), "", words, &kit::mmss(time.as_secs() as u32), TXT).bottom() + 6.0;
    }
    if let Some((_, back)) = peeking(s) {
        let r = kit::label(&p, pos2(pic.left() + 12.0, y), false, Some(kit::CLIP), "", "Replay, back to live", &format!("−{}", kit::mmss(back.as_secs() as u32)), TXT);
        if hit(ui, r, "peek-live").on_hover_text("Show the live picture again").clicked() {
            s.replay_preview = None;
        }
        y = r.bottom() + 6.0;
    }
    if s.snap.frozen {
        y = kit::label(&p, pos2(pic.left() + 12.0, y), false, None, ico::INFO, "Windows is hiding the screen", "", TXT).bottom() + 6.0;
    }
    if s.snap.privacy_active {
        y = kit::label(&p, pos2(pic.left() + 12.0, y), false, None, ico::LOCK, "The shield holds the last safe frame", "", TXT).bottom() + 6.0;
    }
    if let Some(by) = &s.snap.protected {
        let words = format!("{} shows black", crate::state::protected_video(by));
        kit::label(&p, pos2(pic.left() + 12.0, y), false, None, ico::INFO, &words, "", kit::MUTED);
    }
    if let Some(time) = s.snap.streaming {
        let (words, time) = if s.snap.stream_live { ("Live", kit::mmss(time.as_secs() as u32)) } else { ("Connecting", String::new()) };
        kit::label(&p, pos2(pic.right() - 12.0, pic.top() + 12.0), true, Some(RED), "", words, &time, TXT);
    }
    let mut x = pic.right() - 12.0;
    for (slot, state) in s.snap.extras.iter().enumerate().rev() {
        let name = state.name.split(" · ").next().unwrap_or_default();
        if name.is_empty() {
            continue;
        }
        let (c, words) = if state.problem.is_some() { (kit::FAINT, "Not recorded") } else { (kit::REC, "Also") };
        let r = kit::label(&p, pos2(x, pic.bottom() - 38.0), true, Some(c), "", &format!("{words} {name}"), "", TXT);
        if hit(ui, r, ("also", slot)).on_hover_text(state.problem.clone().unwrap_or_else(|| "Recorded beside it, to a file of its own".into())).clicked() {
            let role = s.extras[slot].map_or(RECORD, |also| also.roles);
            open_also(ui, if role & REPLAY != 0 { 0 } else { 1 });
        }
        x = r.left() - 6.0;
    }
}

/// A button along a tray line: what it shows, left to right, and its click.
fn line_button(ui: &Ui, r: Rect, salt: impl Hash + std::fmt::Debug, glyph: &str, words: &str, chevron: bool, switch: Option<bool>) -> Response {
    let resp = hit(ui, r, salt);
    let p = ui.painter();
    if resp.hovered() {
        p.rect_filled(r, kit::CORNER, kit::RAISED);
    }
    let fg = if resp.hovered() { TXT } else { kit::MUTED };
    let (mut x, y) = (r.left() + 14.0, r.center().y);
    if let Some(on) = switch {
        let k = Rect::from_min_size(pos2(x, y - 9.0), kit::SWITCH);
        p.rect_filled(k, kit::CORNER, if on { TXT } else if resp.hovered() { kit::PRESSED } else { kit::NESTED });
        p.rect_filled(Rect::from_center_size(pos2(if on { k.right() - 9.0 } else { k.left() + 9.0 }, y), Vec2::splat(12.0)), kit::CORNER, if on { kit::GROUND } else { FNT });
        x = k.right() + 7.0;
    }
    if !glyph.is_empty() {
        p.text(pos2(x + 7.0, y), Align2::CENTER_CENTER, glyph, kit::icon(14.0), fg);
        x += 21.0;
    }
    let words_r = p.text(pos2(x, y - 1.0), Align2::LEFT_CENTER, words, f(13.0), fg);
    if chevron {
        p.text(pos2(words_r.right() + 14.0, y), Align2::CENTER_CENTER, ico::DOWN, kit::icon(11.0), fg);
    }
    resp
}

fn line_button_w(ui: &Ui, glyph: &str, words: &str, chevron: bool, switch: bool) -> f32 {
    28.0 + if switch { 39.0 } else { 0.0 } + if glyph.is_empty() { 0.0 } else { 21.0 } + kit::text_w(ui, words, f(13.0)) + if chevron { 21.0 } else { 0.0 }
}

/// Under the picture: what is captured, a part of a display, the pointer, its
/// clicks and the keys pressed drawn in, and what happens when the picture changes size.
fn tools_tray(ui: &Ui, r: Rect, s: &mut State) {
    let source = s.snap.source.split(" · ").next().filter(|name| !name.is_empty()).map(str::to_owned).or_else(|| s.picked().map(|source| source.name)).unwrap_or_else(|| "No source".into());
    let display = match s.target {
        Target::Display(display) | Target::Region(display, _) => Some(display),
        Target::Window(_) | Target::Camera(_) => None,
    };
    let part = if matches!(s.target, Target::Region(..)) { "Change the part" } else { "Record a part of the screen" };
    let resize = val(s, "video.resize");
    let switches = [("Cursor", "video.cursor"), ("Clicks", "video.clicks"), ("Keys", "video.keys")];
    let widths = [
        line_button_w(ui, ico::MONITOR, &source, true, false),
        if display.is_some() { line_button_w(ui, kit::ico::CROP, part, false, false) } else { 0.0 },
        line_button_w(ui, "", "Cursor", false, true),
        line_button_w(ui, "", "Clicks", false, true),
        line_button_w(ui, "", "Keys", false, true),
        line_button_w(ui, ico::FIT, &resize, false, false),
    ];
    let buttons = widths.iter().filter(|w| **w > 0.0).count() as f32;
    let used = widths.iter().sum::<f32>() + 2.0 * (buttons - 1.0) + 2.0 * 13.0 + 10.0;
    let squeeze = ((used - r.width()) / (buttons * 2.0)).clamp(0.0, 6.0);
    let line = Rect::from_center_size(r.center(), vec2((used - squeeze * buttons * 2.0).min(r.width()), 40.0));
    let p = ui.painter().clone();
    kit::trayline(&p, line);
    let mut x = line.left() + 5.0;
    let mut place = |w: f32| {
        let at = Rect::from_min_size(pos2(x, line.top() + 5.0), vec2(w - 2.0 * squeeze, 30.0));
        x = at.right() + 2.0;
        at
    };
    let at = place(widths[0]);
    let resp = line_button(ui, at, "tool-source", ico::MONITOR, &source, true, None).on_hover_text("What is captured");
    let (list, now) = studio::choices(s, 0);
    let names: Vec<(&str, &str)> = list.iter().enumerate().map(|(i, choice)| (choice.name.as_str(), if Some(i) == now { "In use" } else { "" })).collect();
    if let Some(i) = kit::menu(ui, &resp, at, "Capture", &names) {
        studio::choose(s, 0, &list[i]);
    }
    if let Some(display) = display {
        let at = place(widths[1]);
        if line_button(ui, at, "tool-part", kit::ico::CROP, part, false, None).on_hover_text("Mark the part on the display itself").clicked() {
            s.actions.push(Action::MarkPart(display, 0));
        }
    }
    let rule = |x: &mut f32| {
        *x += 6.0;
        p.vline(*x, Rangef::new(line.center().y - 9.0, line.center().y + 9.0), Stroke::new(1.0, kit::STROKE_HI));
        *x += 7.0;
    };
    rule(&mut x);
    for (i, (words, key)) in switches.into_iter().enumerate() {
        let at = Rect::from_min_size(pos2(x, line.top() + 5.0), vec2(widths[2 + i] - 2.0 * squeeze, 30.0));
        x = at.right() + 2.0;
        let tip = match key {
            "video.cursor" => "Draw the pointer into the video",
            "video.clicks" => "A ring round the pointer at each click",
            _ => "The keys and mouse buttons pressed, in a corner of the video",
        };
        if line_button(ui, at, ("tool", key), "", words, false, Some(on(s, key))).on_hover_text(tip).clicked() {
            flip(s, key);
        }
    }
    rule(&mut x);
    let at = Rect::from_min_size(pos2(x, line.top() + 5.0), vec2(widths[5] - 2.0 * squeeze, 30.0));
    let resp = line_button(ui, at, "tool-fit", ico::FIT, &resize, false, None).on_hover_text("When the picture changes size: fit it, stretch it, or start a new file");
    setting_menu(ui, &resp, at, "When the picture changes size", "video.resize", s);
}

/// The steps of the microphone's chain there are now, in order.
fn steps(s: &State) -> Vec<Step> {
    let mut out = vec![Step::Input, Step::Noise, Step::Eq, Step::Levels];
    if s.vst3_plugin.is_some() {
        out.push(Step::Plugin);
    }
    out.push(Step::Track);
    out
}

fn open_step(s: &State) -> Step {
    s.open.filter(|step| steps(s).contains(step)).unwrap_or(Step::Eq)
}

/// How many rows of controls a step has, beside its name.
fn controls(s: &State, step: Step) -> usize {
    match step {
        Step::Input => 3 + (s.get("mic.talk") != 0) as usize,
        Step::Noise | Step::Plugin => 2,
        Step::Eq | Step::Levels | Step::Track => 3,
    }
}

/// The chain's tray as tall as its list of steps, or the open step's controls if they need more.
fn chain_height(s: &State) -> f32 {
    let n = steps(s).len() as f32;
    let list = 25.0 * n + 3.0 * (n - 1.0);
    let pane = 22.0 + 24.0 * controls(s, open_step(s)) as f32 + 11.0 + 6.0 + 26.0;
    37.0 + list.max(pane) + 8.0 + 1.0
}

fn mic_name(s: &State) -> String {
    s.mic_device.as_ref().and_then(|id| s.inputs.iter().find(|input| &input.id == id)).map_or_else(|| "Microphone".to_owned(), |input| input.name.clone())
}

fn plugin_name(s: &State) -> String {
    let Some(path) = &s.vst3_plugin else { return String::new() };
    s.vst3_plugins.iter().find(|plugin| &plugin.path == path).map_or_else(|| path.file_stem().unwrap_or_default().to_string_lossy().into_owned(), |plugin| plugin.name.clone())
}

fn mic_track(s: &State) -> Track {
    tracks(s).into_iter().find(|track| track.feed == Feed::Mic).unwrap_or(Track { id: "T2".into(), name: "Mic".into(), level: 0.0, feed: Feed::Mic })
}

/// A step's name, its kind, and what it does now in a few words.
fn step_words(s: &State, step: Step) -> (String, String, String) {
    let band = |key: &str| val(s, key).replace("As it is", "0 dB").replace('-', "−");
    match step {
        Step::Input => {
            let open = match s.get("mic.talk") {
                0 => "Open always".to_owned(),
                1 => format!("Push to talk, {}", val(s, "mic.key").replace("Mouse button ", "Mouse ")),
                _ => format!("Push to mute, {}", val(s, "mic.key").replace("Mouse button ", "Mouse ")),
            };
            let delay = val(s, "mic.delay").replace("None", "0 ms");
            (mic_name(s), "Input".into(), format!("{open}, delay {delay}"))
        }
        Step::Noise => ("Noise removal".into(), String::new(), match (s.get("mic.clean"), s.get("mic.gate")) {
            (0, 0) => "Off".to_owned(),
            (_, 0) => val(s, "mic.clean").replace("AI", "RNNoise"),
            (0, _) => format!("Gate {}", val(s, "mic.gate").to_lowercase()),
            _ => format!("{}, gate {}", val(s, "mic.clean").replace("AI", "RNNoise"), val(s, "mic.gate").to_lowercase()),
        }),
        Step::Eq => ("EQ".into(), String::new(), format!("Bass {}, voice {}, treble {}", band("mic.bass"), band("mic.mid"), band("mic.treble"))),
        Step::Levels => {
            let words = |key: &str| if on(s, key) { "on" } else { "off" };
            ("Even out".into(), String::new(), format!("Even out {}, never clip {}", words("mic.even"), words("mic.limit")))
        }
        Step::Plugin => (plugin_name(s), "VST3".into(), "After Kaleido's own steps".into()),
        Step::Track => {
            let track = mic_track(s);
            let ducks = match s.get("mic.duck") {
                0 => "ducks nothing".to_owned(),
                _ => format!("ducks others {}", val(s, "mic.duck").replace('-', "−")),
            };
            (format!("{} track", track.name), track.id.clone(), format!("{} dB, {ducks}", db(track.level).replace('-', "−")))
        }
    }
}

/// The microphone's chain as an ordered list, from the device to its track,
/// with the open step's controls beside it and three switches under them.
fn mic_chain(ui: &Ui, r: Rect, s: &mut State) {
    let p = ui.painter().clone();
    let note = if on(s, "audio.mic") { format!("{} to the {} track, in this order", mic_name(s), mic_track(s).name) } else { "The microphone is off: turn it on in Sound".to_owned() };
    let plugin_w = kit::action_w(ui, ico::ADD, "Plugin") - 8.0;
    let edit_w = kit::text_w(ui, "Edit", sb(12.0)) + 12.0;
    let head = kit::Head { title: "Mic chain", note: &note, lead: true, slim: true, room: plugin_w + edit_w + 4.0, ..Default::default() };
    let (inner, _) = head.draw(&p, r);
    let y = r.top() + head.line();
    let plugin_at = Rect::from_min_size(pos2(r.right() - 14.0 - plugin_w, y - 12.0), vec2(plugin_w, 24.0));
    let resp = kit::action(ui, plugin_at, "plugin", ico::ADD, "Plugin", true).on_hover_text("Run a VST3 plugin on the microphone");
    plugin_menu(ui, &resp, plugin_at, s);
    if kit::link(ui, pos2(plugin_at.left() - 4.0, y), "chain-edit", "Edit").on_hover_text("Every microphone setting").clicked() {
        to_settings(s, "Sound");
    }

    let list = steps(s);
    let open = open_step(s);
    let half = (inner.width() - 12.0) / 2.0;
    let rows: Vec<Rect> = (0..list.len()).map(|i| Rect::from_min_size(pos2(inner.left(), inner.top() + 28.0 * i as f32), vec2(half, 25.0))).collect();
    if let (Some(first), Some(last)) = (rows.first(), rows.last()) {
        p.vline(first.left() + 11.5, Rangef::new(first.center().y, last.center().y), Stroke::new(1.0, Color32::from_rgb(90, 90, 96)));
    }
    for (i, (&step, at)) in list.iter().zip(&rows).enumerate() {
        let resp = hit(ui, *at, ("step", i));
        let lit = step == open;
        if lit || resp.hovered() {
            p.rect_filled(*at, kit::CORNER, if lit { kit::NESTED } else { kit::RAISED });
        }
        kit::dot(&p, pos2(at.left() + 11.5, at.center().y), if step == Step::Track { TXT } else { kit::MUTED });
        let (name, tag, about) = step_words(s, step);
        let name_r = p.text(pos2(at.left() + 24.0, at.center().y - 1.0), Align2::LEFT_CENTER, elide(&p, &name, sb(12.5), half * 0.45), sb(12.5), TXT);
        let tag_r = if tag.is_empty() { name_r } else { p.text(pos2(name_r.right() + 8.0, at.center().y), Align2::LEFT_CENTER, &tag, f(11.0), FNT) };
        let room = at.right() - 8.0 - tag_r.right() - 12.0;
        p.text(pos2(at.right() - 8.0, at.center().y - 1.0), Align2::RIGHT_CENTER, elide(&p, &about, f(12.0), room), f(12.0), if lit { kit::MUTED } else { FNT });
        if resp.clicked() {
            s.open = Some(step);
        }
    }

    let pane = Rect::from_min_max(pos2(inner.left() + half + 12.0, inner.top()), pos2(inner.right(), inner.bottom() - 32.0));
    p.rect_filled(pane, kit::CORNER, kit::RAISED);
    let (name, tag, _) = step_words(s, open);
    let title = p.text(pos2(pane.left() + 10.0, pane.top() + 16.0), Align2::LEFT_CENTER, elide(&p, &name, sb(12.5), pane.width() * 0.6), sb(12.5), TXT);
    if !tag.is_empty() {
        p.text(pos2(title.right() + 8.0, pane.top() + 16.0), Align2::LEFT_CENTER, &tag, f(11.0), FNT);
    }
    let lines: Vec<Rect> = (0..controls(s, open)).map(|i| Rect::from_min_size(pos2(pane.left() + 10.0, pane.top() + 27.0 + 24.0 * i as f32), vec2(pane.width() - 20.0, 24.0))).collect();
    step_controls(ui, open, &lines, s);

    let chips = Rect::from_min_max(pos2(pane.left(), pane.bottom() + 6.0), pos2(pane.right(), pane.bottom() + 32.0));
    let talk_key = val(s, "mic.key").replace("Mouse button ", "Mouse ");
    let gate = val(s, "mic.gate");
    let monitor = if on(s, "mic.monitor") { "On" } else { "Off" };
    let list = [("Talk", talk_key.as_str(), s.get("mic.talk") == 1), ("Gate", gate.as_str(), s.get("mic.gate") > 0), ("Monitor", monitor, on(s, "mic.monitor"))];
    let mut x = chips.left();
    for (i, (quiet, value, lit)) in list.into_iter().enumerate() {
        let at = Rect::from_min_size(pos2(x, chips.top()), vec2(kit::tag_w(ui, quiet, value) + 2.0, 26.0));
        x = at.right() + 6.0;
        let tip = ["Push to talk on its key, or open always", "Silence the microphone while you are not speaking", "Hear the treated microphone yourself"][i];
        if kit::tag(ui, at, ("chain-chip", i), quiet, value, lit).on_hover_text(tip).clicked() {
            match i {
                0 => s.set("mic.talk", if s.get("mic.talk") == 1 { 0 } else { 1 }),
                1 => cycle(s, "mic.gate"),
                _ => flip(s, "mic.monitor"),
            }
        }
    }
}

/// The VST3 plugins on this PC, and none, opened by a click on `resp`.
fn plugin_menu(ui: &Ui, resp: &Response, r: Rect, s: &mut State) {
    let names: Vec<String> = s.vst3_plugins.iter().map(|plugin| plugin.name.clone()).collect();
    let mut items: Vec<(&str, &str)> = names.iter().zip(&s.vst3_plugins).map(|(name, plugin)| (name.as_str(), if s.vst3_plugin.as_ref() == Some(&plugin.path) { "In use" } else { "" })).collect();
    if items.is_empty() {
        items.push(("None found in Common Files\\VST3", ""));
    }
    items.extend([("-", ""), ("No plugin", if s.vst3_plugin.is_none() { "In use" } else { "" })]);
    match kit::menu(ui, resp, r, "VST3 plugin", &items) {
        Some(i) if i < s.vst3_plugins.len() => {
            s.vst3_plugin = Some(s.vst3_plugins[i].path.clone());
            s.open = Some(Step::Plugin);
            s.changed = true;
        }
        Some(i) if i == items.len() - 1 => {
            s.vst3_plugin = None;
            s.changed = true;
        }
        _ => {}
    }
}

/// A control's words on the left of its line.
fn control_label(p: &Painter, line: Rect, words: &str) {
    p.text(pos2(line.left(), line.center().y - 1.0), Align2::LEFT_CENTER, words, f(12.0), FNT);
}

/// A slider along a setting's choices with its value after it, at the right of `line`.
fn fader(ui: &Ui, line: Rect, words: &str, key: &'static str, s: &mut State) {
    let p = ui.painter();
    control_label(p, line, words);
    let value = val(s, key).replace("As it is", "0 dB").replace("None", "0 ms").replace('-', "−");
    p.text(pos2(line.right(), line.center().y - 1.0), Align2::RIGHT_CENTER, &value, sb(12.0), TXT);
    let track = Rect::from_min_max(pos2(line.right() - 46.0 - 10.0 - 150.0_f32.min(line.width() - 140.0), line.top() + 3.0), pos2(line.right() - 56.0, line.bottom() - 3.0));
    if let Some(i) = kit::slider(ui, track, key, options(key).len(), s.get(key)) {
        s.set(key, i);
    }
}

/// Options of a setting side by side at the right of `line`.
fn choose_in(ui: &Ui, line: Rect, words: &str, key: &'static str, s: &mut State) {
    control_label(ui.painter(), line, words);
    let opts: Vec<&str> = options(key).iter().map(|o| match *o {
        "AI" => "RNNoise",
        "Push to talk" => "Talk",
        "Push to mute" => "Mute",
        o => o,
    }).collect();
    let w = kit::choice_w(ui, &opts, 8.0, 2.0);
    let at = Rect::from_min_size(pos2(line.right() - w, line.center().y - 12.0), vec2(w, 24.0));
    if let Some(i) = kit::choice(ui, at, key, &opts, Some(s.get(key)), 8.0, 2.0) {
        s.set(key, i);
    }
}

fn switch_in(ui: &Ui, line: Rect, words: &str, key: &'static str, s: &mut State) {
    control_label(ui.painter(), line, words);
    let at = Rect::from_min_size(pos2(line.right() - kit::SWITCH.x, line.center().y - kit::SWITCH.y / 2.0), kit::SWITCH);
    if kit::switch(ui, at, key, on(s, key)).clicked() {
        flip(s, key);
    }
}

fn step_controls(ui: &Ui, step: Step, lines: &[Rect], s: &mut State) {
    match step {
        Step::Input => {
            let talk = s.get("mic.talk");
            choose_in(ui, lines[0], "Open", "mic.talk", s);
            let mut at = 1;
            if talk != 0 {
                control_label(ui.painter(), lines[1], "Key");
                let resp = kit::link(ui, pos2(lines[1].right() + 6.0, lines[1].center().y), "mic-key", &val(s, "mic.key"));
                setting_menu(ui, &resp, lines[1], "The key", "mic.key", s);
                at = 2;
            }
            fader(ui, lines[at], "Delay", "mic.delay", s);
            control_label(ui.painter(), lines[at + 1], "Device");
            let resp = kit::link(ui, pos2(lines[at + 1].right() + 6.0, lines[at + 1].center().y), "mic-device", "Change");
            let names: Vec<String> = std::iter::once("The default microphone".to_owned()).chain(s.inputs.iter().map(|input| input.name.clone())).collect();
            let now = s.mic_device.as_ref().and_then(|id| s.inputs.iter().position(|input| &input.id == id)).map_or(0, |i| i + 1);
            let items: Vec<(&str, &str)> = names.iter().enumerate().map(|(i, name)| (name.as_str(), if i == now { "In use" } else { "" })).collect();
            if let Some(i) = kit::menu(ui, &resp, lines[at + 1], "Microphone", &items) {
                s.mic_device = (i > 0).then(|| s.inputs[i - 1].id.clone());
                s.changed = true;
            }
        }
        Step::Noise => {
            choose_in(ui, lines[0], "Model", "mic.clean", s);
            choose_in(ui, lines[1], "Gate", "mic.gate", s);
        }
        Step::Eq => {
            fader(ui, lines[0], "Bass", "mic.bass", s);
            fader(ui, lines[1], "Voice", "mic.mid", s);
            fader(ui, lines[2], "Treble", "mic.treble", s);
        }
        Step::Levels => {
            switch_in(ui, lines[0], "Even out loud and quiet", "mic.even", s);
            switch_in(ui, lines[1], "Never clip", "mic.limit", s);
            choose_in(ui, lines[2], "Bookmark shouts", "mic.automark", s);
        }
        Step::Plugin => {
            control_label(ui.painter(), lines[0], "Plugin");
            let name = elide(ui.painter(), &plugin_name(s), sb(12.0), lines[0].width() - 80.0);
            let resp = kit::link(ui, pos2(lines[0].right() + 6.0, lines[0].center().y), "plugin-pick", &name);
            plugin_menu(ui, &resp, lines[0], s);
            control_label(ui.painter(), lines[1], "Take it out of the chain");
            if kit::link(ui, pos2(lines[1].right() + 6.0, lines[1].center().y), "plugin-remove", "Remove").clicked() {
                s.vst3_plugin = None;
                s.changed = true;
            }
        }
        Step::Track => {
            let track = mic_track(s);
            control_label(ui.painter(), lines[0], "Level");
            let line = lines[0];
            ui.painter().text(pos2(line.right(), line.center().y - 1.0), Align2::RIGHT_CENTER, format!("{} dB", db(track.level).replace('-', "−")), sb(12.0), TXT);
            let bar = Rect::from_min_max(pos2(line.right() - 56.0 - 150.0_f32.min(line.width() - 140.0), line.center().y - 3.0), pos2(line.right() - 56.0, line.center().y + 3.0));
            let drag = ui.interact(bar.expand2(vec2(4.0, 9.0)), Id::NULL.with("wall-chain-gain"), Sense::click_and_drag());
            if let Some(at) = drag.interact_pointer_pos().filter(|_| drag.dragged() || drag.clicked()) {
                set_gain(s, &Feed::Mic, (at.x - bar.left()) / bar.width());
            }
            drag.on_hover_text(format!("Gain {:+.1} dB. Drag to change", crate::state::decibels(s.knob[MICROPHONE])));
            kit::meter(ui.painter(), bar, loud(track.level), Some(s.knob[MICROPHONE]));
            choose_in(ui, lines[1], "Ducks others", "mic.duck", s);
            switch_in(ui, lines[2], "Monitor", "mic.monitor", s);
        }
    }
}

fn right(ui: &Ui, r: Rect, s: &mut State) {
    let replay = Rect::from_min_size(r.min, vec2(r.width(), 263.0));
    let record = Rect::from_min_size(pos2(r.left(), replay.bottom() + 12.0), vec2(r.width(), 234.0));
    replay_tray(ui, replay, s);
    record_tray(ui, record, s);
    shot_tray(ui, Rect::from_min_max(pos2(r.left(), record.bottom() + 12.0), r.max), s);
}

/// A tray's "more" button at its top right, `from_right` points in.
fn more(ui: &Ui, r: Rect, from_right: f32, salt: &str) -> (Response, Rect) {
    let at = Rect::from_center_size(pos2(r.right() - from_right - 13.0, r.top() + 25.0), vec2(26.0, 26.0));
    (kit::action(ui, at, salt, ico::MORE, "", true), at)
}

fn replay_tray(ui: &Ui, r: Rect, s: &mut State) {
    let p = ui.painter().clone();
    let (inner, _) = kit::Head { mark: kit::CLIP, title: "Instant replay", room: 32.0 + 30.0, ..Default::default() }.draw(&p, r);
    let toggle = Rect::from_min_size(pos2(r.right() - 14.0 - kit::SWITCH.x, r.top() + 25.0 - kit::SWITCH.y / 2.0), kit::SWITCH);
    if kit::switch(ui, toggle, "replay-on", on(s, "replay.on")).on_hover_text("Keep the last minutes, to save as a clip").clicked() {
        flip(s, "replay.on");
    }
    let (resp, at) = more(ui, r, 14.0 + kit::SWITCH.x + 4.0, "replay-more");
    let picture = ["video.size", "video.rate", "video.codec", "video.quality"].map(|key| val(s, key));
    let items = [
        ("Size", picture[0].as_str()),
        ("Frame rate", picture[1].as_str()),
        ("Codec", picture[2].as_str()),
        ("Quality", picture[3].as_str()),
        ("-", ""),
        ("Also keep other sources…", ""),
        ("Every instant replay setting", ""),
    ];
    match kit::menu(ui, &resp, at, "Instant replay's picture: a click changes it", &items) {
        Some(i @ 0..=3) => cycle(s, ["video.size", "video.rate", "video.codec", "video.quality"][i]),
        Some(5) => open_also(ui, 0),
        Some(6) => to_settings(s, "Instant replay"),
        _ => {}
    }

    let b = inner.shrink2(vec2(6.0, 0.0));
    let live = s.snap.replay.is_some();
    let big = kit::num(&p, pos2(b.left(), b.top() + 22.0), Align2::LEFT_CENTER, &kit::mmss(s.kept() as u32), 34.0, if live { TXT } else { FNT });
    let words = match s.snap.replay {
        Some((_, bytes)) => format!("kept of {}, {} MB {}", kit::mmss(s.replay_length().as_secs() as u32), bytes >> 20, if s.snap.replay_on_disk { "on disk" } else { "in memory" }),
        None if on(s, "replay.on") => "Starting".to_owned(),
        None => "Off: nothing is kept".to_owned(),
    };
    p.text(pos2(big.right() + 12.0, big.bottom() - 9.0), Align2::LEFT_CENTER, elide(&p, &words, f(12.0), b.right() - big.right() - 12.0), f(12.0), FNT);
    crate::chrome::replay_ticks(ui, Rect::from_min_max(pos2(b.left(), b.top() + 50.0), pos2(b.right(), b.top() + 62.0)), "studio-replay", s);

    let y = b.top() + 84.0;
    p.text(pos2(b.left(), y), Align2::LEFT_CENTER, "Keep", f(12.0), FNT);
    let length = s.get("replay.length").min(crate::state::REPLAY_WORDS.len() - 1);
    kit::num(&p, pos2(b.right(), y), Align2::RIGHT_CENTER, crate::state::REPLAY_WORDS[length], 13.0, TXT);
    let slider = Rect::from_min_max(pos2(b.left() + 40.0, y - 9.0), pos2(b.right() - 52.0, y + 9.0));
    if let Some(i) = kit::slider(ui, slider, "replay-length", crate::state::REPLAY_WORDS.len(), length) {
        s.set("replay.length", i);
    }

    let y = y + 31.0;
    p.text(pos2(b.left(), y), Align2::LEFT_CENTER, "The key saves", f(13.0), FNT);
    let saves = val(s, "replay.hotkey").replace("Everything kept", "All kept").replace("The last ", "The last ");
    let saves_w = kit::text_w(ui, &saves, sb(13.0)) + 12.0;
    let saves_at = Rect::from_min_max(pos2(b.right() + 6.0 - saves_w, y - 12.0), pos2(b.right() + 6.0, y + 12.0));
    let resp = hit(ui, saves_at, "replay-saves");
    if resp.hovered() {
        p.rect_filled(saves_at, kit::CORNER, kit::NESTED);
    }
    p.text(pos2(b.right(), y - 1.0), Align2::RIGHT_CENTER, &saves, sb(13.0), TXT);
    setting_menu(ui, &resp, saves_at, "The clip key saves", "replay.hotkey", s);

    let y = y + 21.0;
    let peeked = peeking(s).is_some();
    let peek_words = if peeked { "Live" } else { "Peek" };
    let peek = Rect::from_min_size(pos2(b.left(), y), vec2(kit::action_w(ui, ico::VIEW, peek_words), 30.0));
    let tip = if peeked { "Back to the live picture" } else { "See a moment back in what is kept" };
    if kit::action(ui, peek, "peek", ico::VIEW, peek_words, false).on_hover_text(tip).clicked() {
        let kept = s.kept();
        if peeked {
            s.replay_preview = None;
        } else if live && kept >= 2 {
            s.replay_preview_asked = s.t;
            s.actions.push(Action::PreviewReplay(std::time::Duration::from_secs((kept / 2).clamp(2, 15))));
        } else {
            s.say("Instant replay needs at least 2 seconds kept to peek", true);
        }
    }
    let sound = Rect::from_min_size(pos2(peek.right() + 6.0, y), vec2(24.0 + kit::SWITCH.x + 7.0 + kit::text_w(ui, "Sound", f(13.0)), 30.0));
    let resp = hit(ui, sound, "replay-sound").on_hover_text("Play a sound when a clip or a bookmark is saved");
    p.rect_filled(sound, kit::CORNER, if resp.hovered() { kit::NESTED } else { kit::RAISED });
    let k = Rect::from_min_size(pos2(sound.left() + 12.0, sound.center().y - 9.0), kit::SWITCH);
    let lit = on(s, "replay.sound");
    p.rect_filled(k, kit::CORNER, if lit { TXT } else { kit::PRESSED });
    p.rect_filled(Rect::from_center_size(pos2(if lit { k.right() - 9.0 } else { k.left() + 9.0 }, k.center().y), Vec2::splat(12.0)), kit::CORNER, if lit { kit::GROUND } else { FNT });
    p.text(pos2(k.right() + 7.0, sound.center().y - 1.0), Align2::LEFT_CENTER, "Sound", f(13.0), TXT);
    if resp.clicked() {
        flip(s, "replay.sound");
    }
    let then = val(s, "replay.after");
    let then_at = Rect::from_min_size(pos2(b.left(), y + 36.0), vec2(20.0 + kit::text_w(ui, "Then", f(13.0)) + 8.0 + kit::text_w(ui, &then, f(13.0)) + 8.0 + 11.0, 30.0));
    let resp = hit(ui, then_at, "replay-then").on_hover_text("After a clip is saved");
    p.rect_filled(then_at, kit::CORNER, if resp.hovered() { kit::NESTED } else { kit::RAISED });
    let words = p.text(pos2(then_at.left() + 10.0, then_at.center().y - 1.0), Align2::LEFT_CENTER, "Then", f(13.0), FNT);
    let value = p.text(pos2(words.right() + 8.0, then_at.center().y - 1.0), Align2::LEFT_CENTER, &then, f(13.0), TXT);
    p.text(pos2(value.right() + 13.5, then_at.center().y), Align2::CENTER_CENTER, ico::DOWN, kit::icon(10.0), FNT);
    setting_menu(ui, &resp, then_at, "After a clip is saved", "replay.after", s);
}

fn record_tray(ui: &Ui, r: Rect, s: &mut State) {
    let p = ui.painter().clone();
    let (inner, _) = kit::Head { mark: kit::REC, title: "Recording", room: 30.0, ..Default::default() }.draw(&p, r);
    let (resp, at) = more(ui, r, 14.0, "record-more");
    let countdown = val(s, "rec.countdown");
    let auto = val(s, "rec.auto");
    let items = [("Countdown", countdown.as_str()), ("Starts by itself for", auto.as_str()), ("-", ""), ("Also record other sources…", ""), ("Every recording setting", "")];
    match kit::menu(ui, &resp, at, "Recording", &items) {
        Some(0) => cycle(s, "rec.countdown"),
        Some(1) => cycle(s, "rec.auto"),
        Some(3) => open_also(ui, 1),
        Some(4) => to_settings(s, "Recording"),
        _ => {}
    }

    let b = inner.shrink2(vec2(6.0, 0.0));
    let y = b.top() + 17.0;
    let rec = s.snap.recording;
    let c = pos2(b.left() + 3.5, y);
    match (rec, s.snap.paused) {
        (Some(_), false) => kit::dot(&p, c, RED),
        (Some(_), true) => kit::dot(&p, c, kit::MUTED),
        (None, _) => kit::ring(&p, c),
    }
    kit::num(&p, pos2(b.left() + 17.0, y), Align2::LEFT_CENTER, &kit::mmss(rec.map_or(0, |time| time.as_secs() as u32)), 22.0, if rec.is_some() { TXT } else { FNT });
    let record_keys = val(s, "key.record");
    if rec.is_some() {
        let stop = Rect::from_min_size(pos2(b.right() - kit::action_w(ui, ico::STOP, "Stop"), y - 15.0), vec2(kit::action_w(ui, ico::STOP, "Stop"), 30.0));
        let (glyph, words) = if s.snap.paused { (ico::PLAY, "Go on") } else { (ico::PAUSE, "Pause") };
        let pause = Rect::from_min_size(pos2(stop.left() - 6.0 - kit::action_w(ui, glyph, words), y - 15.0), vec2(kit::action_w(ui, glyph, words), 30.0));
        if kit::action(ui, pause, "rec-pause", glyph, words, false).on_hover_text(val(s, "key.pause")).clicked() {
            s.actions.push(Action::Pause);
        }
        if kit::action(ui, stop, "rec-stop", ico::STOP, "Stop", false).on_hover_text(record_keys).clicked() {
            s.actions.push(Action::Record);
        }
    } else {
        let words = match s.countdown {
            Some(at) => format!("Starting in {}", (at - s.t).ceil().max(1.0) as u32),
            None => "Record".to_owned(),
        };
        let w = kit::action_w(ui, "", &words) + 14.0;
        let start = Rect::from_min_size(pos2(b.right() - w, y - 15.0), vec2(w, 30.0));
        if kit::action(ui, start, "rec-start", "", &words, false).on_hover_text(record_keys).clicked() {
            s.actions.push(Action::Record);
        }
        if s.countdown.is_none() {
            kit::dot(&p, pos2(start.left() + 15.0, start.center().y), RED);
        }
    }

    let y = b.top() + 45.0;
    let (list, now) = studio::choices(s, 1);
    let what = list.get(now.unwrap_or(0)).map_or_else(String::new, |choice| choice.name.split(" · ").next().unwrap_or_default().to_owned());
    let line = format!("Records {}", what.to_lowercase().replace("same as instant replay", "what instant replay keeps"));
    let line_at = Rect::from_min_size(pos2(b.left() - 6.0, y - 11.0), vec2((kit::text_w(ui, &line, f(12.0)) + 30.0).min(b.width() + 12.0), 22.0));
    let resp = hit(ui, line_at, "rec-source").on_hover_text("What recording captures");
    if resp.hovered() {
        p.rect_filled(line_at, kit::CORNER, kit::RAISED);
    }
    let words_r = p.text(pos2(b.left(), y - 1.0), Align2::LEFT_CENTER, elide(&p, &line, f(12.0), line_at.width() - 24.0), f(12.0), FNT);
    p.text(pos2(words_r.right() + 9.0, y), Align2::CENTER_CENTER, ico::DOWN, kit::icon(9.0), FNT);
    let names: Vec<(&str, &str)> = list.iter().enumerate().map(|(i, choice)| (choice.name.as_str(), if Some(i) == now { "In use" } else { "" })).collect();
    if let Some(i) = kit::menu(ui, &resp, line_at, "Recording captures", &names) {
        studio::choose(s, 1, &list[i]);
    }

    let quad = Rect::from_min_size(pos2(b.left(), b.top() + 64.0), vec2(b.width(), 52.0));
    p.rect_filled(quad, kit::CORNER, kit::WELL);
    let cells = [("Size", "rec.size"), ("fps", "rec.rate"), ("Codec", "rec.codec"), ("Quality", "rec.quality")];
    let w = quad.width() / 4.0;
    for (i, (label, key)) in cells.into_iter().enumerate() {
        let cell = Rect::from_min_size(pos2(quad.left() + w * i as f32, quad.top()), vec2(w, quad.height()));
        let resp = hit(ui, cell, ("rec-cell", key));
        if resp.hovered() {
            p.rect_filled(cell.shrink(2.0), kit::CORNER, kit::RAISED);
        }
        if i > 0 {
            p.vline(cell.left(), quad.y_range(), Stroke::new(1.0, kit::STROKE));
        }
        let value = val(s, key).replace(" fps", "");
        kit::num(&p, pos2(cell.left() + 10.0, cell.top() + 18.0), Align2::LEFT_CENTER, &value, 16.0, TXT);
        p.text(pos2(cell.left() + 10.0, cell.bottom() - 15.0), Align2::LEFT_CENTER, label, f(12.0), FNT);
        setting_menu(ui, &resp, cell, ["Size", "Frame rate", "Codec", "Quality"][i], key, s);
    }

    let maker = studio::encoder(&s.snap.encoder).split(' ').next().unwrap_or_default().to_owned();
    let split = match s.get("rec.split") {
        0 => ("Split", "off".to_owned()),
        _ => ("Split every", val(s, "rec.split")),
    };
    let chips: [(&str, String, Option<&'static str>); 6] = [
        ("", if maker.is_empty() { "Idle".to_owned() } else { maker }, None),
        ("", val(s, "rec.container"), Some("rec.container")),
        ("", val(s, "rec.rc"), Some("rec.rc")),
        ("Bit rate", val(s, "rec.bitrate"), Some("rec.bitrate")),
        ("", val(s, "video.scale"), Some("video.scale")),
        (split.0, split.1, Some("rec.split")),
    ];
    let (mut x, mut y) = (b.left(), quad.bottom() + 8.0);
    for (i, (quiet, value, key)) in chips.iter().enumerate() {
        let (quiet_words, strong) = if quiet.is_empty() { (value.as_str(), "") } else { (*quiet, value.as_str()) };
        let w = kit::tag_w(ui, quiet_words, strong);
        if x + w > b.right() + 0.5 && x > b.left() {
            (x, y) = (b.left(), y + 28.0);
        }
        let at = Rect::from_min_size(pos2(x, y), vec2(w, 23.0));
        x = at.right() + 5.0;
        let resp = match key {
            Some(_) => kit::tag(ui, at, ("rec-chip", i), quiet_words, strong, false),
            None => {
                p.rect_filled(at, kit::CORNER, kit::RAISED);
                p.text(at.center() - vec2(0.0, 1.0), Align2::CENTER_CENTER, quiet_words, f(12.0), kit::MUTED);
                continue;
            }
        };
        let titles = ["", "File container", "Rate control", "Bit rate", "Downscale filter", "Start a new file every"];
        setting_menu(ui, &resp, at, titles[i], key.unwrap_or_default(), s);
    }
}

fn shot_tray(ui: &Ui, r: Rect, s: &mut State) {
    let p = ui.painter().clone();
    let formats = ["PNG", "JPEG"];
    let fw = kit::choice_w(ui, &formats, 10.0, 3.0);
    let (inner, _) = kit::Head { mark: kit::SHOT, title: "Screenshot", room: fw, ..Default::default() }.draw(&p, r);
    let format_at = Rect::from_min_size(pos2(r.right() - 14.0 - fw, r.top() + 25.0 - 16.0), vec2(fw, 32.0));
    if let Some(i) = kit::choice(ui, format_at, "shot-format", &formats, Some(s.get("shot.format")), 10.0, 3.0) {
        s.set("shot.format", i);
    }
    let b = inner.shrink2(vec2(6.0, 0.0));
    let w = (b.width() - 12.0) / 3.0;
    for (i, (glyph, name, key)) in [(ico::MONITOR, "Display", "key.shot"), (ico::WINDOW, "Window", "key.window"), (kit::ico::CROP, "Region", "key.snip")].into_iter().enumerate() {
        let tile = Rect::from_min_size(pos2(b.left() + i as f32 * (w + 6.0), b.top()), vec2(w, 83.0));
        let resp = hit(ui, tile, ("shot", i));
        p.rect_filled(tile, kit::CORNER, if resp.is_pointer_button_down_on() { kit::PRESSED } else if resp.hovered() { kit::NESTED } else { kit::RAISED });
        p.text(pos2(tile.center().x, tile.top() + 21.0), Align2::CENTER_CENTER, glyph, kit::icon(18.0), TXT);
        p.text(pos2(tile.center().x, tile.top() + 45.0), Align2::CENTER_CENTER, name, f(12.5), TXT);
        let combo = val(s, key);
        let caps_w = kit::keycaps_w(ui, &combo);
        kit::keycaps(&p, pos2(tile.center().x - caps_w.min(tile.width() - 8.0) / 2.0, tile.bottom() - 16.0), &combo, false);
        if resp.clicked() {
            s.actions.push(match i {
                0 => Action::Screenshot { window: false },
                1 => Action::Screenshot { window: true },
                _ => Action::SnipRegion,
            });
        }
    }
    let at = Rect::from_min_size(pos2(inner.left(), b.top() + 91.0), vec2(inner.width(), 44.0));
    let last = s.items.iter().filter(|item| item.kind == FileKind::Screenshot).max_by_key(|item| item.modified).cloned();
    let Some(last) = last else {
        p.text(pos2(at.left() + 8.0, at.center().y), Align2::LEFT_CENTER, "None taken yet", f(12.0), FNT);
        if kit::link(ui, pos2(at.right() - 2.0, at.center().y), "shot-ocr", "Copy text").on_hover_text("Drag over text on the screen to copy it").clicked() {
            s.actions.push(Action::OcrRegion);
        }
        return;
    };
    s.read_new();
    let copy_w = kit::text_w(ui, "Copy text", sb(12.0)) + 12.0;
    let resp = row(ui, Rect::from_min_max(at.min, pos2(at.right() - copy_w - 4.0, at.bottom())), "shot-last", false);
    let thumb = Rect::from_min_size(pos2(at.left() + 8.0, at.center().y - 16.0), vec2(56.0, 32.0));
    match s.thumbnail(&last.path) {
        Some(texture) => image(&p, thumb, texture.id(), cover_uv(thumb, texture.aspect_ratio())),
        None => {
            p.rect_filled(thumb, kit::CORNER, kit::WELL);
            p.text(thumb.center(), Align2::CENTER_CENTER, ico::CAMERA, kit::icon(12.0), FNT);
        }
    }
    let room = at.right() - copy_w - thumb.right() - 18.0;
    p.text(pos2(thumb.right() + 10.0, at.center().y - 8.0), Align2::LEFT_CENTER, elide(&p, &last.title(), f(13.0), room), f(13.0), TXT);
    let size = s.details.get(&last.path).and_then(|detail| detail.info.as_ref()).map(|info| format!(", {}×{}", info.size.0, info.size.1)).unwrap_or_default();
    p.text(pos2(thumb.right() + 10.0, at.center().y + 9.0), Align2::LEFT_CENTER, elide(&p, &format!("{}{size}", library::ago(last.modified)), f(12.0), room), f(12.0), FNT);
    if resp.on_hover_text("Show it in the library").clicked() {
        (s.selected, s.page) = (Some(last.path.clone()), Page::Library);
        s.also.clear();
    }
    if kit::link(ui, pos2(at.right() - 2.0, at.center().y), "shot-copy-text", "Copy text").on_hover_text("Copy the text in this screenshot").clicked() {
        s.actions.push(Action::Ask(crate::state::Ask::Ocr(last.path.clone())));
    }
}

fn also_id() -> Id {
    Id::NULL.with("wall-also")
}

/// Opens the panel of the sources captured beside the main one, for instant replay (0) or recording (1).
fn open_also(ui: &Ui, mode: usize) {
    ui.data_mut(|data| data.insert_temp(also_id(), mode));
}

/// The sources captured beside the main one, over the picture while it is open.
fn also_panel(ui: &mut Ui, centre: Rect, s: &mut State) {
    let Some(mode) = ui.data(|data| data.get_temp::<usize>(also_id())) else { return };
    let mut close = ui.input(|i| i.key_pressed(Key::Escape));
    let width = centre.width().min(640.0);
    Area::new(also_id().with("panel")).order(Order::Foreground).fixed_pos(pos2(centre.center().x - width / 2.0, centre.top() + 32.0)).show(ui.ctx(), |ui| {
        Frame::new()
            .fill(kit::MENU)
            .stroke(Stroke::new(1.0f32.max(1.0 / ui.pixels_per_point()), kit::STROKE_HI))
            .corner_radius(kit::CORNER).inner_margin(16.0)
            .shadow(Shadow { offset: [0, 16], blur: 40, spread: 0, color: Color32::from_black_alpha(140) })
            .show(ui, |ui| {
                ui.set_width(width - 32.0);
                let (head, _) = ui.allocate_exact_size(vec2(width - 32.0, 26.0), Sense::hover());
                ui.painter().text(head.left_center(), Align2::LEFT_CENTER, if mode == 1 { "Recording: what it captures" } else { "Instant replay: what it keeps" }, sb(kit::BODY), TXT);
                close |= kit::link(ui, pos2(head.right(), head.center().y), "also-close", "Done").clicked();
                ui.add_space(6.0);
                sources_editor(ui, s, mode);
            });
    });
    if close {
        ui.data_mut(|data| data.remove::<usize>(also_id()));
    }
}

/// What a mode captures first (a display, a part of one, a window), and up to
/// four more beside it, each in this mode, the other, or both.
fn sources_editor(ui: &mut Ui, s: &mut State, m: usize) {
    let role = if m == 1 { RECORD } else { REPLAY };
    let w = ui.available_width();
    let label = |ui: &mut Ui, words: &str, note: &str| {
        let (head, _) = ui.allocate_exact_size(vec2(w, 22.0), Sense::hover());
        ui.painter().text(head.left_center(), Align2::LEFT_CENTER, words, f(12.0), FNT);
        if !note.is_empty() {
            let galley = ui.painter().layout(note.to_owned(), f(12.0), DIM, w);
            let (at, _) = ui.allocate_exact_size(galley.size() + vec2(0.0, 6.0), Sense::hover());
            ui.painter().galley(at.min, galley, DIM);
        }
    };
    label(ui, if m == 1 { "Recording captures" } else { "Instant replay captures" }, if m == 1 { "A recording can capture another source than instant replay, or another part of the same screen, at its own size, rate and quality." } else { "This is also the preview, the screenshots and the sound." });
    let (line, _) = ui.allocate_exact_size(vec2(w, 40.0), Sense::hover());
    studio::source_picker(ui, Rect::from_min_size(line.min + vec2(0.0, 2.0), vec2(w * 0.62, 36.0)), s, m);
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
        let words = if also.roles == (REPLAY | RECORD) { format!("{name} · in both") } else { name };
        let room = w - 2.0 * 120.0 - 96.0 - 24.0;
        ui.painter().text(pos2(line.left(), line.center().y), Align2::LEFT_CENTER, elide(ui.painter(), &words, sb(13.5), room), sb(13.5), TXT);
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

#[cfg(test)]
mod tests {
    use super::*;
    use crate::layout;
    use std::{cell::RefCell, path::PathBuf, rc::Rc};

    #[test]
    fn the_microphone_opens_on_a_key_and_back() {
        let mut made = State::new(PathBuf::from("C:\\Clips"));
        made.open = Some(Step::Input);
        let state = Rc::new(RefCell::new(made));
        let (shown, mut ready) = (state.clone(), false);
        let window = Rect::from_min_size(Pos2::ZERO, layout::DESIGN);
        let page = Id::NULL.with("studio");
        let mut harness = egui_kittest::Harness::builder().with_size(layout::DESIGN).build_ui(move |ui| {
            if !std::mem::replace(&mut ready, true) {
                return kit::install(ui.ctx());
            }
            let ui = &mut ui.new_child(UiBuilder::new().max_rect(window).scope_id(page));
            show(ui, layout::body(window, Page::Studio, false), &mut shown.borrow_mut());
        });
        harness.run_steps(2);
        for (option, talk) in [(1usize, 1), (2, 2), (0, 0), (2, 2), (1, 1), (0, 0)] {
            let at = harness.ctx.read_response(page.with(("choice", "mic.talk", option))).expect("the Open choice is drawn").rect.center();
            harness.hover_at(at);
            harness.drag_at(at);
            harness.drop_at(at);
            harness.run_steps(2);
            assert_eq!(state.borrow().get("mic.talk"), talk);
        }
    }

    #[test]
    fn mute_silences_a_track_in_everything_kept() {
        let mut s = State::new(PathBuf::from("C:\\Clips"));
        s.set("audio.mic", 0);
        s.set("rec.mic", 1);
        assert_eq!(muted(&s, &Feed::Mic), Some(false), "heard in recordings");
        mute(&mut s, &Feed::Mic);
        assert_eq!((s.get("audio.mic"), s.get("rec.mic")), (0, 0));
        assert_eq!(muted(&s, &Feed::Mic), Some(true));
        mute(&mut s, &Feed::Mic);
        assert_eq!((s.get("audio.mic"), s.get("rec.mic")), (1, 1));
        mute(&mut s, &Feed::Mix);
        assert_eq!((s.get("audio.system"), s.get("rec.system")), (0, 0));
    }
}
