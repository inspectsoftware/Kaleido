//! What every page sits in: the top cluster (the name, the five pages, the privacy
//! shield, what Discord sees and the profile), the control bar docked under the
//! centre column, and the quiet stats in the bottom corners.
use crate::{
    kit::{self, ico, *},
    layout::Body,
    settings,
    state::{Action, Page, State},
};
use eframe::egui::*;

/// The id of a control here, for a test to find it.
pub fn id(salt: impl Salt) -> Id {
    Id::NULL.with(("chrome", salt))
}

fn hit(ui: &Ui, r: Rect, salt: impl Salt) -> Response {
    let resp = ui.interact(r, id(salt), Sense::click());
    if resp.hovered() {
        ui.ctx().set_cursor_icon(CursorIcon::PointingHand);
    }
    resp
}

fn keys_of(s: &State, key: &str) -> String {
    s.keys.get(key).cloned().unwrap_or_default()
}

fn with_keys(what: &str, keys: &str) -> String {
    if keys.is_empty() { what.to_owned() } else { format!("{what}, {keys}") }
}

/// One piece of what a button shows, left to right.
#[derive(Clone, Copy)]
enum Bit<'a> {
    Icon(&'a str),
    Words(&'a str),
    Strong(&'a str),
    Quiet(&'a str),
    Num(&'a str),
    Chevron,
    Dot(Color32),
    Ring,
    Keys(&'a str),
}

fn bit_w(ui: &Ui, bit: Bit) -> f32 {
    match bit {
        Bit::Icon(_) | Bit::Chevron => 14.0,
        Bit::Words(s) | Bit::Quiet(s) => text_w(ui, s, f(BODY)),
        Bit::Strong(s) => text_w(ui, s, sb(BODY)),
        Bit::Num(s) => text_w(ui, s, din(BODY)),
        Bit::Dot(_) | Bit::Ring => 7.0,
        Bit::Keys(k) => keycaps_w(ui, k),
    }
}

#[derive(Clone, Copy, PartialEq)]
enum Look {
    /// In a tray along the top: bare until hovered, `NESTED` when it is the one on show.
    Top(bool),
    /// In the control bar, raised; `NESTED` while what it stands for is held.
    Plain(bool),
    Ghost,
    /// The white pill of the one thing every page does: save a clip.
    Primary,
}

struct Button<'a> {
    bits: &'a [Bit<'a>],
    look: Look,
    pad: (f32, f32),
    gap: f32,
}

impl Button<'_> {
    fn width(&self, ui: &Ui) -> f32 {
        let gaps = self.gap * self.bits.len().saturating_sub(1) as f32;
        self.pad.0 + self.bits.iter().map(|b| bit_w(ui, *b)).sum::<f32>() + gaps + self.pad.1
    }

    fn show(&self, ui: &Ui, r: Rect, salt: impl Salt) -> Response {
        let resp = hit(ui, r, salt);
        let p = ui.painter();
        let (hot, held) = (resp.hovered(), resp.is_pointer_button_down_on());
        let (fill, fg) = match self.look {
            Look::Top(on) => (if on || held { NESTED } else if hot { RAISED } else { Color32::TRANSPARENT }, if on || hot { TEXT } else { MUTED }),
            Look::Plain(on) => (if held { PRESSED } else if hot || on { NESTED } else { RAISED }, TEXT),
            Look::Ghost => (if held { NESTED } else if hot { RAISED } else { Color32::TRANSPARENT }, if hot { TEXT } else { MUTED }),
            Look::Primary => (if held { Color32::from_rgb(217, 217, 219) } else if hot { Color32::WHITE } else { TEXT }, Color32::from_rgb(10, 10, 11)),
        };
        let rad = match self.look {
            Look::Top(_) => R_BUTTON,
            Look::Primary => r.height() / 2.0,
            _ => 11.0,
        };
        p.rect_filled(r, rad, fill);
        let primary = self.look == Look::Primary;
        let width = self.width(ui);
        let mut x = if width > r.width() - 0.5 { r.left() + self.pad.0 } else { r.center().x - (width - self.pad.0 - self.pad.1) / 2.0 };
        let y = r.center().y;
        for bit in self.bits {
            match *bit {
                Bit::Icon(g) => {
                    p.text(pos2(x + 7.0, y), Align2::CENTER_CENTER, g, icon(14.0), fg);
                }
                Bit::Chevron => {
                    p.text(pos2(x + 7.0, y), Align2::CENTER_CENTER, ico::DOWN, icon(11.0), fg);
                }
                Bit::Words(s) => {
                    p.text(pos2(x, y - 1.0), Align2::LEFT_CENTER, s, f(BODY), fg);
                }
                Bit::Strong(s) => {
                    p.text(pos2(x, y - 1.0), Align2::LEFT_CENTER, s, sb(BODY), fg);
                }
                Bit::Quiet(s) => {
                    p.text(pos2(x, y - 1.0), Align2::LEFT_CENTER, s, f(BODY), FAINT);
                }
                Bit::Num(s) => {
                    num(p, pos2(x, y), Align2::LEFT_CENTER, s, BODY, fg);
                }
                Bit::Dot(c) => dot(p, pos2(x + 3.5, y), c),
                Bit::Ring => ring(p, pos2(x + 3.5, y)),
                Bit::Keys(k) => {
                    keycaps(p, pos2(x, y), k, primary);
                }
            }
            x += bit_w(ui, *bit) + self.gap;
        }
        resp
    }
}

fn top_button<'a>(bits: &'a [Bit<'a>], on: bool) -> Button<'a> {
    Button { bits, look: Look::Top(on), pad: (14.0, 14.0), gap: 7.0 }
}

fn bar_button<'a>(bits: &'a [Bit<'a>], look: Look) -> Button<'a> {
    let keyed = bits.iter().any(|b| matches!(b, Bit::Keys(_)));
    let pad = (if look == Look::Primary { 14.0 } else { 10.0 }, if keyed { 7.0 } else { 10.0 });
    Button { bits, look, pad, gap: 6.0 }
}

fn line(p: &Painter, r: Rect) {
    p.rect_filled(r, R_LINE, SURFACE);
    outline(p, r, R_LINE, 1.0, STROKE);
}

/// The top cluster: on the left the logo and the name, in the middle the five
/// pages, on the right the privacy shield and what Discord sees, then the profile.
pub fn top(ui: &Ui, window: Rect, s: &mut State) {
    let p = ui.painter().clone();
    let (top, h) = (window.top() + 16.0, 40.0);
    let y = top + h / 2.0;

    let mark = Rect::from_min_size(pos2(window.left() + 24.0, top), vec2(1.0 + 6.0 + 28.0 + 9.0 + text_w(ui, "Kaleido", sb(14.0)) + 14.0 + 1.0, h));
    line(&p, mark);
    crate::wall::logo(ui, pos2(mark.left() + 21.0, y), 28.0);
    p.text(pos2(mark.left() + 44.0, y - 1.0), Align2::LEFT_CENTER, "Kaleido", sb(14.0), TEXT);

    let names: Vec<[Bit; 1]> = Page::ALL.iter().map(|page| [Bit::Words(page.name())]).collect();
    let buttons: Vec<Button> = names.iter().zip(Page::ALL).map(|(bits, page)| top_button(bits, page == s.page)).collect();
    let widths: Vec<f32> = buttons.iter().map(|b| b.width(ui)).collect();
    let pages = Rect::from_center_size(pos2(window.center().x, y), vec2(widths.iter().sum::<f32>() + 2.0 * (widths.len() - 1) as f32 + 10.0, h));
    line(&p, pages);
    let mut x = pages.left() + 5.0;
    for ((button, w), page) in buttons.iter().zip(&widths).zip(Page::ALL) {
        if button.show(ui, Rect::from_min_size(pos2(x, y - 15.0), vec2(*w, 30.0)), ("page", page)).clicked() {
            (s.page, s.open) = (page, None);
        }
        x += w + 2.0;
    }

    let profile_name = s.active_profile.clone().unwrap_or_else(|| "None".into());
    let profile_bits = [Bit::Icon(ico::GAME), Bit::Quiet("Profile"), Bit::Words(&profile_name), Bit::Chevron];
    let profile = top_button(&profile_bits, false);
    let profile_line = Rect::from_min_max(pos2(window.right() - 24.0 - profile.width(ui) - 10.0, top), pos2(window.right() - 24.0, top + h));
    line(&p, profile_line);
    let at = profile_line.shrink2(vec2(5.0, 5.0));
    let resp = profile.show(ui, at, "profile").on_hover_text("The profile in use: what it records, how, and its hotkeys");
    let mut items: Vec<(&str, &str)> = s.profiles.iter().map(|name| (name.as_str(), if Some(name) == s.active_profile.as_ref() { "In use" } else { "" })).collect();
    if !items.is_empty() {
        items.push(("-", ""));
    }
    items.push(("Edit profiles", ""));
    if let Some(i) = kit::menu(ui, &resp, at, "Profile", &items) {
        match s.profiles.get(i) {
            Some(name) => s.actions.push(Action::LoadProfile(name.clone())),
            None => (s.page, s.tab, s.open) = (Page::Settings, settings::section_at("Profiles"), None),
        }
    }

    let shield_on = s.get("privacy.on") == 1;
    let shield_bits = [Bit::Icon(ico::LOCK), Bit::Words(if shield_on { "Shield on" } else { "Shield off" })];
    let shield = top_button(&shield_bits, shield_on);
    let sees = discord_sees(s);
    let discord_bits = [Bit::Icon(ico::SHARE), Bit::Quiet("Discord sees"), Bit::Words(&sees)];
    let discord = top_button(&discord_bits, false);
    let (shield_w, discord_w) = (shield.width(ui), discord.width(ui));
    let pair = Rect::from_min_max(pos2(profile_line.left() - 8.0 - shield_w - discord_w - 2.0 - 10.0, top), pos2(profile_line.left() - 8.0, top + h));
    line(&p, pair);
    let shield_at = Rect::from_min_size(pos2(pair.left() + 5.0, y - 15.0), vec2(shield_w, 30.0));
    if shield.show(ui, shield_at, "shield").on_hover_text("Privacy shield: while a protected app is in front, the picture holds its last safe frame").clicked() {
        s.set("privacy.on", 1 - s.get("privacy.on"));
    }
    let discord_at = Rect::from_min_size(pos2(shield_at.right() + 2.0, y - 15.0), vec2(discord_w, 30.0));
    let switch = format!("{} + {} / {}", crate::hook::HOLDS[s.get("switch.hold").min(crate::hook::HOLDS.len() - 1)], keys_of(s, "key.switch.left"), keys_of(s, "key.switch.right"));
    if discord.show(ui, discord_at, "discord").on_hover_text(format!("Choose what the output window shows Discord, {switch}")).clicked() {
        s.actions.push(Action::ChooseShown);
    }
}

/// What the output window shows Discord now, in a word or two.
fn discord_sees(s: &State) -> String {
    match (s.get("stage.on"), s.get("stage.show")) {
        (0, _) => "Nothing".into(),
        (_, 0) => "The recording".into(),
        _ => s.on_show.clone().unwrap_or_else(|| "Program in front".into()),
    }
}

/// The control bar, docked bottom-centre as wide as `centre`: saving a clip and
/// instant replay above; recording, a screenshot, a bookmark, going live, the
/// scene and the overlay under them. While it is popped out, a chip says so.
pub fn bar(ui: &Ui, window: Rect, body: &Body, s: &mut State) {
    if s.popped {
        return popped(ui, window, s);
    }
    let p = ui.painter().clone();
    let dock = Rect::from_min_max(pos2(body.centre.left(), window.bottom() - 14.0 - 98.0), pos2(body.centre.right(), window.bottom() - 14.0));
    p.rect_filled(dock, 18.0, SURFACE);
    outline(&p, dock, 18.0, 1.0, STROKE);
    let inner = dock.shrink(11.0);
    let row1 = Rect::from_min_size(inner.min, vec2(inner.width(), 34.0));
    let row2 = Rect::from_min_size(pos2(inner.left(), row1.bottom() + 8.0), vec2(inner.width(), 34.0));

    let save_at = save_clip(ui, row1.min, s);
    let pop_bits = [Bit::Icon(ico::POP_OUT), Bit::Words("Pop out")];
    let pop = bar_button(&pop_bits, Look::Ghost);
    let pop_at = Rect::from_min_max(pos2(row1.right() - pop.width(ui), row1.top()), row1.max);
    if pop.show(ui, pop_at, "pop-out").on_hover_text("Pop the controls out into a small window that stays on top of your game").clicked() {
        (s.popped, s.changed) = (true, true);
    }
    replay_strip(ui, Rect::from_min_max(pos2(save_at.right() + 6.0 + 6.0, row1.top()), pos2(pop_at.left() - 6.0 - 6.0, row1.bottom())), s, false);

    controls(ui, &p, Rows::Docked(row2), s);
}

/// The title of the window the controls pop out into.
pub const CONTROLS: &str = "Kaleido controls";
/// That window's size, in points, while no menu needs it longer.
pub const CONTROLS_SIZE: Vec2 = vec2(416.0, 174.0);

/// The controls popped out, filling a window of their own: a title strip to move
/// it by, with the pin that keeps it on top and Dock, over the docked bar's
/// controls in three rows. Says how tall the window must be to show an open menu whole.
pub fn window(ui: &Ui, s: &mut State) -> f32 {
    let full = ui.ctx().content_rect();
    let p = ui.painter().clone();
    p.rect_filled(full, 0.0, SURFACE);
    let strip = Rect::from_min_size(full.min, vec2(full.width(), 36.0));
    p.hline(strip.x_range(), strip.bottom() - 0.5, Stroke::new(1.0, STROKE));
    let y = strip.center().y;

    let dock_bits = [Bit::Icon(ico::DOCK), Bit::Words("Dock")];
    let dock = Button { bits: &dock_bits, look: Look::Top(false), pad: (8.0, 8.0), gap: 6.0 };
    let dock_at = Rect::from_min_size(pos2(strip.right() - 5.0 - dock.width(ui), y - 13.0), vec2(dock.width(ui), 26.0));
    if dock.show(ui, dock_at, "dock-window").on_hover_text("Put the controls back in the main window").clicked() {
        (s.popped, s.changed) = (false, true);
    }
    let pin_bits = [Bit::Icon(if s.pinned { ico::PINNED } else { ico::PIN })];
    let pin = Button { bits: &pin_bits, look: Look::Top(s.pinned), pad: (6.0, 6.0), gap: 0.0 };
    let pin_at = Rect::from_min_size(pos2(dock_at.left() - 2.0 - 26.0, y - 13.0), vec2(26.0, 26.0));
    let pin_tip = if s.pinned { "Stays on top of the game. Click to let other windows cover it" } else { "Other windows can cover it. Click to keep it on top" };
    if pin.show(ui, pin_at, "pin").on_hover_text(pin_tip).clicked() {
        (s.pinned, s.changed) = (!s.pinned, true);
    }

    let grip = Rect::from_min_max(strip.min, pos2(pin_at.left() - 2.0, strip.bottom() - 1.0));
    let held = ui.interact(grip, id("grip"), Sense::click_and_drag());
    if held.hovered() {
        ui.ctx().set_cursor_icon(if held.dragged() { CursorIcon::Grabbing } else { CursorIcon::Grab });
    }
    if held.drag_started_by(PointerButton::Primary) {
        ui.ctx().send_viewport_cmd(ViewportCommand::StartDrag);
    }
    crate::wall::logo(ui, pos2(grip.left() + 20.0, y), 16.0);
    p.text(pos2(grip.left() + 36.0, y - 1.0), Align2::LEFT_CENTER, CONTROLS, f(SMALL), if held.hovered() { TEXT } else { MUTED });

    let row = |i: f32| Rect::from_min_size(pos2(full.left() + 10.0, strip.bottom() + 10.0 + i * 42.0), vec2(full.width() - 20.0, 34.0));
    let save_at = save_clip(ui, row(0.0).min, s);
    replay_strip(ui, Rect::from_min_max(pos2(save_at.right() + 6.0 + 6.0, row(0.0).top()), row(0.0).max), s, true);
    controls(ui, &p, Rows::Popped(row(1.0), row(2.0)), s);
    outline(&p, full, 0.0, 1.0, STROKE_HI);

    let open = |salt: &str| ui.data(|data| data.get_temp::<bool>(id(salt).with("menu"))).unwrap_or(false);
    let menu_bottom = |salt: &str| ui.ctx().memory(|memory| memory.area_rect(id(salt).with("menu").with("list"))).map_or(0.0, |list| list.bottom() + 6.0);
    ["screenshot", "scene"].into_iter().filter(|salt| open(salt)).map(menu_bottom).fold(CONTROLS_SIZE.y, f32::max) - full.top()
}

/// Save clip at `at`, a raised button while instant replay is off; says where it went.
fn save_clip(ui: &Ui, at: Pos2, s: &mut State) -> Rect {
    let replay = s.snap.replay;
    let clip_keys = keys_of(s, "key.clip");
    let save_bits = [Bit::Icon(ico::SAVE), Bit::Strong("Save clip"), Bit::Keys(&clip_keys)];
    let save = bar_button(&save_bits, if replay.is_some() && s.page != Page::Library { Look::Primary } else { Look::Plain(false) });
    let save_at = Rect::from_min_size(at, vec2(save.width(ui), 34.0));
    let tip = with_keys(&format!("Save the last {} as a clip", kit::mmss(s.clip().as_secs() as u32)), &clip_keys);
    if save.show(ui, save_at, "save-clip").on_hover_text(tip).clicked() {
        if replay.is_some() {
            s.actions.push(Action::Clip);
        } else {
            s.say("Instant replay is off: turn it on to keep the last minutes", true);
        }
    }
    save_at
}

/// Instant replay at a glance: its ticks, and how much it keeps. `short` leaves
/// out its name and the memory it takes.
fn replay_strip(ui: &Ui, r: Rect, s: &mut State, short: bool) {
    let p = ui.painter();
    let y = r.center().y;
    dot(p, pos2(r.left() + 3.5, y), CLIP);
    let label = if short { Rect::from_min_size(pos2(r.left(), y), vec2(7.0, 0.0)) } else { p.text(pos2(r.left() + 17.0, y - 1.0), Align2::LEFT_CENTER, "Instant replay", f(SMALL), MUTED) };
    let (time, words) = match s.snap.replay {
        Some(_) if short => (kit::mmss(s.kept() as u32), "kept".to_owned()),
        Some((_, bytes)) => (kit::mmss(s.kept() as u32), format!("kept, {} MB {}", bytes >> 20, if s.snap.replay_on_disk { "on disk" } else { "in memory" })),
        None if s.get("replay.on") == 1 => (String::new(), "Starting".into()),
        None => (String::new(), "Off".into()),
    };
    let words_r = p.text(pos2(r.right(), y - 1.0), Align2::RIGHT_CENTER, &words, f(SMALL), FAINT);
    let time_r = if time.is_empty() { words_r } else { num(p, pos2(words_r.left() - 6.0, y), Align2::RIGHT_CENTER, &time, SMALL, TEXT) };
    let ticks = Rect::from_min_max(pos2(label.right() + 10.0, y - 6.0), pos2(time_r.left() - 10.0, y + 6.0));
    replay_ticks(ui, ticks, "replay-strip", s);
}

/// A tick for each part of what instant replay can keep, filled as far as it is
/// kept. A click or a drag along it shows that moment in place of the program.
pub(crate) fn replay_ticks(ui: &Ui, r: Rect, salt: impl Salt, s: &mut State) {
    let count = ((r.width() + 2.0) / 7.0).round().max(8.0) as usize;
    let length = s.replay_length().as_secs().max(1) as f32;
    let kept = s.kept();
    let filled = (count as f32 * kept as f32 / length).round() as usize;
    let w = (r.width() - 2.0 * (count - 1) as f32) / count as f32;
    if w <= 0.5 {
        return;
    }
    for i in 0..count {
        let tick = Rect::from_min_size(pos2(r.left() + i as f32 * (w + 2.0), r.top()), vec2(w, r.height()));
        ui.painter().rect_filled(tick, 1.5, if i < filled { MUTED } else { NESTED });
    }
    if s.snap.replay.is_none() || kept < 2 {
        return;
    }
    let resp = ui.interact(r.expand2(vec2(0.0, 6.0)), id(salt), Sense::click_and_drag()).on_hover_text("Click or drag to see that moment of what is kept");
    if resp.hovered() || resp.dragged() {
        ui.ctx().set_cursor_icon(CursorIcon::PointingHand);
    }
    let Some(at) = resp.interact_pointer_pos().filter(|_| resp.clicked() || resp.dragged()) else { return };
    if resp.clicked() || s.t - s.replay_preview_asked > 0.25 {
        s.replay_preview_asked = s.t;
        s.actions.push(Action::PreviewReplay(moment_back((at.x - r.left()) / r.width(), kept, length)));
    }
}

/// How far back the moment at `along` (0 to 1) of the ticks is, when `kept` of `length` seconds are kept.
fn moment_back(along: f32, kept: u64, length: f32) -> std::time::Duration {
    let back = kept as f32 - along.clamp(0.0, 1.0) * length;
    std::time::Duration::from_secs(back.round().clamp(1.0, kept as f32) as u64)
}

/// Where the controls under Save clip go.
enum Rows {
    /// Along the bar's second row, in three groups spread across it with a rule between.
    Docked(Rect),
    /// Recording, pause, screenshot and bookmark in the first; going live, the scene
    /// and the overlay in the second; each but pause wider to fill its row.
    Popped(Rect, Rect),
}

/// Lays `widths` along `row`, 6 apart, those that `grow` sharing what is left over.
fn fill<const N: usize>(row: Rect, widths: [f32; N], grow: [bool; N]) -> [Rect; N] {
    let over = (row.width() - widths.iter().sum::<f32>() - 6.0 * (N - 1) as f32).max(0.0) / grow.iter().filter(|g| **g).count().max(1) as f32;
    let mut x = row.left();
    std::array::from_fn(|i| {
        let r = Rect::from_min_size(pos2(x, row.top()), vec2(widths[i] + if grow[i] { over } else { 0.0 }, row.height()));
        x = r.right() + 6.0;
        r
    })
}

/// Recording, pause, screenshot and bookmark; going live and the scene; the overlay.
fn controls(ui: &Ui, p: &Painter, rows: Rows, s: &mut State) {
    let recording = s.snap.recording;
    let rec_time = recording.map(|t| kit::mmss(t.as_secs() as u32)).unwrap_or_default();
    let countdown = s.countdown.map(|at| format!("in {}", (at - s.t).ceil().max(1.0) as u32)).unwrap_or_default();
    let rec_bits: Vec<Bit> = match (recording, s.countdown) {
        (Some(_), _) => vec![Bit::Dot(RED), Bit::Words("Rec"), Bit::Num(&rec_time)],
        (None, Some(_)) => vec![Bit::Ring, Bit::Words("Record"), Bit::Num(&countdown)],
        (None, None) => vec![Bit::Ring, Bit::Words("Record")],
    };
    let rec = bar_button(&rec_bits, Look::Plain(false));
    let pause_bits = [Bit::Icon(if s.snap.paused { ico::PLAY } else { ico::PAUSE })];
    let pause = Button { bits: &pause_bits, look: Look::Plain(s.snap.paused), pad: (10.0, 10.0), gap: 6.0 };
    let shot_bits = [Bit::Icon(ico::CAMERA), Bit::Words("Screenshot"), Bit::Chevron];
    let shot = bar_button(&shot_bits, Look::Plain(false));
    let mark_bits = [Bit::Icon(ico::BOOKMARK), Bit::Words("Bookmark")];
    let mark = bar_button(&mark_bits, Look::Plain(false));

    let streaming = s.snap.streaming;
    let live_time = match streaming {
        Some(t) if s.snap.stream_live => kit::mmss(t.as_secs() as u32),
        _ => String::new(),
    };
    let live_bits: Vec<Bit> = match streaming {
        Some(_) if s.snap.stream_live => vec![Bit::Dot(RED), Bit::Words("Live"), Bit::Num(&live_time)],
        Some(_) => vec![Bit::Dot(RED), Bit::Words("Connecting")],
        None => vec![Bit::Icon(ico::ON_AIR), Bit::Words("Go live")],
    };
    let live = bar_button(&live_bits, Look::Plain(false));
    let scene_name = s.scenes.get(s.active_scene).map_or_else(|| "No scene".to_owned(), |scene| scene.name.clone());
    let scene_bits = [Bit::Icon(ico::LAYERS), Bit::Words(&scene_name), Bit::Chevron];
    let scene = bar_button(&scene_bits, Look::Plain(false));
    let overlay_keys = keys_of(s, "key.overlay");
    let overlay_bits = [Bit::Words("Overlay"), Bit::Keys(&overlay_keys)];
    let overlay = bar_button(&overlay_bits, Look::Plain(false));

    let first = [rec.width(ui), 34.0, shot.width(ui), mark.width(ui)];
    let second = [live.width(ui), scene.width(ui), overlay.width(ui)];
    let ([rec_at, pause_at, shot_at, mark_at], [live_at, scene_at, overlay_at]) = match rows {
        Rows::Docked(row) => {
            let group_w = |ws: &[f32]| ws.iter().sum::<f32>() + 6.0 * (ws.len() - 1) as f32;
            let space = ((row.width() - group_w(&first) - group_w(&second[..2]) - second[2] - 2.0) / 4.0).max(6.0);
            let left = fill(row, first, [false; 4]);
            let rule = left[3].right() + space;
            let [live_at, scene_at] = fill(Rect::from_min_max(pos2(rule + 1.0 + space, row.top()), row.max), [second[0], second[1]], [false; 2]);
            for x in [rule, scene_at.right() + space] {
                p.vline(x, Rangef::new(row.center().y - 10.0, row.center().y + 10.0), Stroke::new(1.0, STROKE_HI));
            }
            (left, [live_at, scene_at, Rect::from_min_max(pos2(row.right() - second[2], row.top()), row.max)])
        }
        Rows::Popped(top, bottom) => (fill(top, first, [true, false, true, true]), fill(bottom, second, [true; 3])),
    };

    let rec_tip = with_keys(if recording.is_some() { "Stop recording" } else { "Start recording" }, &keys_of(s, "key.record"));
    if rec.show(ui, rec_at, "record").on_hover_text(rec_tip).clicked() {
        s.actions.push(Action::Record);
    }
    let pause_tip = with_keys(if s.snap.paused { "Go on with the recording" } else { "Pause the recording" }, &keys_of(s, "key.pause"));
    if pause.show(ui, pause_at, "pause").on_hover_text(pause_tip).clicked() {
        if recording.is_some() {
            s.actions.push(Action::Pause);
        } else {
            s.say("Nothing is being recorded to pause", true);
        }
    }
    let resp = shot.show(ui, shot_at, "screenshot").on_hover_text("Screenshot: the display, the window in front, or a part you drag out");
    let (display, window, region, text) = (keys_of(s, "key.shot"), keys_of(s, "key.window"), keys_of(s, "key.snip"), keys_of(s, "key.ocr"));
    let items = [("Display", display.as_str()), ("Window", window.as_str()), ("Region", region.as_str()), ("-", ""), ("Copy text from the screen", text.as_str())];
    match kit::menu(ui, &resp, shot_at, "Screenshot", &items) {
        Some(0) => s.actions.push(Action::Screenshot { window: false }),
        Some(1) => s.actions.push(Action::Screenshot { window: true }),
        Some(2) => s.actions.push(Action::SnipRegion),
        Some(4) => s.actions.push(Action::OcrRegion),
        _ => {}
    }
    if mark.show(ui, mark_at, "bookmark").on_hover_text(with_keys("Bookmark this moment, in the recording and in instant replay", &keys_of(s, "key.mark"))).clicked() {
        s.actions.push(Action::Bookmark);
    }

    let live_tip = if streaming.is_some() { "End the stream" } else { "Go live, to the places set on the Stream page" };
    if live.show(ui, live_at, "live").on_hover_text(live_tip).clicked() {
        if streaming.is_some() || s.stream_to().is_some() {
            s.actions.push(Action::Stream);
        } else {
            (s.page, s.tab, s.open) = (Page::Settings, settings::section_at("Stream"), None);
            s.say("Paste your stream key on the Stream page to go live", false);
        }
    }
    let resp = scene.show(ui, scene_at, "scene").on_hover_text("The scene on air. Click to switch");
    let names: Vec<String> = s.scenes.iter().map(|scene| scene.name.clone()).collect();
    let items: Vec<(&str, &str)> = names.iter().enumerate().map(|(i, name)| (name.as_str(), if i == s.active_scene { "On air" } else { "" })).collect();
    if let Some(i) = kit::menu(ui, &resp, scene_at, "Put on air", &items) {
        s.actions.push(Action::SwitchScene(i));
    }
    if overlay.show(ui, overlay_at, "overlay").on_hover_text("Open the overlay over the game").clicked() {
        s.actions.push(Action::Overlay);
    }
}

/// Where the bar was, while it is popped out: a chip that says so, and puts it back.
fn popped(ui: &Ui, window: Rect, s: &mut State) {
    let p = ui.painter().clone();
    let words = "Controls are popped out";
    let dock_w = text_w(ui, "Dock", sb(SMALL)) + 12.0;
    let w = 14.0 + 14.0 + 9.0 + text_w(ui, words, f(SMALL)) + 9.0 + dock_w + 6.0;
    let lift = if matches!(s.page, Page::Home | Page::Settings) { 14.0 } else { 36.0 };
    let r = Rect::from_min_size(pos2(window.center().x - w / 2.0, window.bottom() - lift - 40.0), vec2(w, 40.0));
    line(&p, r);
    let y = r.center().y;
    p.text(pos2(r.left() + 21.0, y), Align2::CENTER_CENTER, ico::POP_OUT, icon(14.0), FAINT);
    p.text(pos2(r.left() + 37.0, y - 1.0), Align2::LEFT_CENTER, words, f(SMALL), MUTED);
    if kit::link(ui, pos2(r.right() - 6.0, y), "dock", "Dock").on_hover_text("Put the controls back in the main window").clicked() {
        (s.popped, s.changed) = (false, true);
    }
}

/// The quiet numbers in the bottom corners: how capture is doing on the left, the
/// PC and Kaleido on the right. Not on Home, which has its own.
pub fn corners(ui: &Ui, window: Rect, s: &State) {
    let p = ui.painter();
    let percent = |load: Option<f32>| load.map_or_else(|| "–".to_owned(), |load| format!("{}%", load.round() as u32));
    let left = [
        ("fps", format!("{:.1}", s.snap.encoded_fps)),
        ("dropped", s.snap.dropped.to_string()),
        ("encode", format!("{:.1} ms", s.snap.encode_ms)),
        ("kept", kit::mmss(s.kept() as u32)),
    ];
    let right = [
        ("GPU", percent(s.load.1)),
        ("CPU", percent(s.load.0)),
        ("free", s.free.map_or_else(|| "–".to_owned(), |free| format!("{} GB", free >> 30))),
        ("Kaleido", env!("CARGO_PKG_VERSION").to_owned()),
    ];
    let row_h = 18.0;
    let top = window.bottom() - 22.0 - row_h * 4.0;
    let label_w = |rows: &[(&str, String)]| rows.iter().map(|(label, _)| text_w(ui, label, f(SMALL))).fold(0.0, f32::max);
    let x = window.left() + 28.0;
    let value_x = x + label_w(&left) + 10.0;
    for (i, (label, value)) in left.iter().enumerate() {
        let y = top + row_h * (i as f32 + 0.5);
        p.text(pos2(x, y), Align2::LEFT_CENTER, *label, f(SMALL), FAINT);
        num(p, pos2(value_x, y), Align2::LEFT_CENTER, value, SMALL, MUTED);
    }
    let value_w = right.iter().map(|(_, value)| text_w(ui, value, din(SMALL))).fold(0.0, f32::max);
    let right_x = window.right() - 28.0;
    let label_x = right_x - value_w - 10.0 - label_w(&right);
    for (i, (label, value)) in right.iter().enumerate() {
        let y = top + row_h * (i as f32 + 0.5);
        p.text(pos2(label_x, y), Align2::LEFT_CENTER, *label, f(SMALL), FAINT);
        num(p, pos2(right_x, y), Align2::RIGHT_CENTER, value, SMALL, MUTED);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::{cell::RefCell, path::PathBuf, rc::Rc, time::Duration};

    #[test]
    fn a_click_on_instant_replays_ticks_shows_that_moment() {
        let mut made = State::new(PathBuf::from("C:\\Clips"));
        made.snap.replay = Some((Duration::from_secs(60), 0));
        made.popped = true;
        assert_eq!(made.replay_length(), Duration::from_secs(120));
        let state = Rc::new(RefCell::new(made));
        let (shown, mut ready) = (state.clone(), false);
        let mut harness = egui_kittest::Harness::builder().with_size(CONTROLS_SIZE).build_ui(move |ui| {
            if !std::mem::replace(&mut ready, true) {
                return kit::install(ui.ctx());
            }
            window(ui, &mut shown.borrow_mut());
        });
        harness.run_steps(2);
        let ticks = harness.ctx.read_response(id("replay-strip")).expect("the ticks take clicks").rect;
        for (along, back) in [(0.25, 30), (0.0, 60), (0.9, 1)] {
            state.borrow_mut().actions.clear();
            let at = pos2(ticks.left() + along * ticks.width(), ticks.center().y);
            harness.hover_at(at);
            harness.drag_at(at);
            harness.drop_at(at);
            harness.run_steps(2);
            let asked: Vec<Duration> = state.borrow().actions.iter().filter_map(|action| if let Action::PreviewReplay(back) = action { Some(*back) } else { None }).collect();
            assert_eq!(asked, [Duration::from_secs(back)], "a click {along} along");
        }
    }
}
