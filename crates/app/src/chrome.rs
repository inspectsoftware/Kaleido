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
    let resp = ui.interact(r, id(salt), Sense::click_and_drag());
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
    /// The white button of the one thing every page does: save a clip.
    Primary,
}

struct Button<'a> {
    bits: Vec<Bit<'a>>,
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
        p.rect_filled(r, kit::CORNER, fill);
        let primary = self.look == Look::Primary;
        let width = self.width(ui);
        let mut x = if width > r.width() - 0.5 { r.left() + self.pad.0 } else { r.center().x - (width - self.pad.0 - self.pad.1) / 2.0 };
        let y = r.center().y;
        for bit in &self.bits {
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

fn top_button<'a>(bits: &[Bit<'a>], on: bool) -> Button<'a> {
    Button { bits: bits.to_vec(), look: Look::Top(on), pad: (14.0, 14.0), gap: 7.0 }
}

fn bar_button<'a>(bits: &[Bit<'a>], look: Look) -> Button<'a> {
    let keyed = bits.iter().any(|b| matches!(b, Bit::Keys(_)));
    let pad = (if look == Look::Primary { 14.0 } else { 10.0 }, if keyed { 7.0 } else { 10.0 });
    Button { bits: bits.to_vec(), look, pad, gap: 6.0 }
}

fn line(p: &Painter, r: Rect) {
    p.rect_filled(r, kit::CORNER, SURFACE);
    outline(p, r, 1.0, STROKE);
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
    p.rect_filled(dock, kit::CORNER, SURFACE);
    outline(&p, dock, 1.0, STROKE);
    let inner = dock.shrink(11.0);
    let row1 = Rect::from_min_size(inner.min, vec2(inner.width(), 34.0));
    let row2 = Rect::from_min_size(pos2(inner.left(), row1.bottom() + 8.0), vec2(inner.width(), 34.0));

    let words = Words::of(s);
    let bar = Bar::new(&words, s, Leave::Nothing);
    let save_at = Rect::from_min_size(row1.min, vec2(bar.save.width(ui), 34.0));
    save_clip(ui, &bar, save_at, s);
    let pop_bits = [Bit::Icon(ico::POP_OUT), Bit::Words("Pop out")];
    let pop = bar_button(&pop_bits, Look::Ghost);
    let pop_at = Rect::from_min_max(pos2(row1.right() - pop.width(ui), row1.top()), row1.max);
    if pop.show(ui, pop_at, "pop-out").on_hover_text("Pop the controls out into a small window that stays on top of your game").clicked() {
        (s.popped, s.changed) = (true, true);
    }
    replay_strip(ui, Rect::from_min_max(pos2(save_at.right() + 6.0 + 6.0, row1.top()), pos2(pop_at.left() - 6.0 - 6.0, row1.bottom())), s, false);

    let w = bar.widths(ui);
    let group_w = |ws: &[f32]| ws.iter().sum::<f32>() + 6.0 * (ws.len() - 1) as f32;
    let space = ((row2.width() - group_w(&w[..4]) - group_w(&w[4..6]) - w[6] - 2.0) / 4.0).max(6.0);
    let [rec_at, pause_at, shot_at, mark_at] = fill(row2, [w[0], w[1], w[2], w[3]], [false; 4]);
    let rule = mark_at.right() + space;
    let [live_at, scene_at] = fill(Rect::from_min_max(pos2(rule + 1.0 + space, row2.top()), row2.max), [w[4], w[5]], [false; 2]);
    for x in [rule, scene_at.right() + space] {
        p.vline(x, Rangef::new(row2.center().y - 10.0, row2.center().y + 10.0), Stroke::new(1.0, STROKE_HI));
    }
    let overlay_at = Rect::from_min_max(pos2(row2.right() - w[6], row2.top()), row2.max);
    controls(ui, &bar, [rec_at, pause_at, shot_at, mark_at, live_at, scene_at, overlay_at], s);
}

/// The title of the window the controls pop out into.
pub const CONTROLS: &str = "Kaleido controls";
/// That window's size, in points, until it is resized: the controls stacked.
pub const CONTROLS_SIZE: Vec2 = vec2(416.0, STACKED_H);
/// How tall the stacked controls are: the title strip, then three rows of 34
/// points 8 apart and 10 from the edges.
const STACKED_H: f32 = 36.0 + 10.0 + 3.0 * 34.0 + 2.0 * 8.0 + 10.0;
/// How short the controls in one line can be: a row of 34 points, 5 from the edges.
const LINE_H: f32 = 34.0 + 2.0 * 5.0;
/// How narrow instant replay's strip in the line can be before it goes, and how wide it gets.
const REPLAY_LINE: Rangef = Rangef { min: 100.0, max: 320.0 };
/// How narrow instant replay's strip beside Save clip in the stacked controls can be.
const REPLAY_STACKED: f32 = 120.0;
/// The room the mark takes at the start of the line, and a rule between two of its groups.
const MARK_W: f32 = 30.0;
const RULE_W: f32 = 7.0 + 1.0 + 7.0;

/// What the window the controls pop out into asks of the frame it is in.
pub struct Popped {
    /// The least sizes it can be made, in points: wide enough for the controls in
    /// one line, or tall enough for them stacked, with all but their icons left out.
    pub least: [Vec2; 2],
    /// Its edges that follow the pointer while a press holds it, as left, top, right
    /// and bottom: all four to move it, those of a side or a corner to resize it.
    pub held: Option<[bool; 4]>,
    /// How much taller an open menu needs it, below the controls and above them, to show whole.
    pub menu: Option<[f32; 2]>,
}

/// How the controls lie in their own window.
#[derive(Clone, Copy, PartialEq, Debug)]
enum Lie {
    /// In one straight line, like the taskbar, while it is too short for them stacked.
    Line,
    /// Under a title strip, in three rows.
    Stacked,
}

fn lie(size: Vec2) -> Lie {
    if size.y >= STACKED_H { Lie::Stacked } else { Lie::Line }
}

/// The controls popped out, filling a window of their own: stacked under a title
/// strip with the pin that keeps it on top and Dock while the window is tall
/// enough, or else in one straight line that ends in the pin and Dock. A press on
/// any part no control takes moves the window, and one on its edges resizes it.
/// `spare` is how much it has grown above and below the controls to show a menu.
pub fn window(ui: &Ui, s: &mut State, spare: [f32; 2]) -> Popped {
    let full = ui.ctx().content_rect();
    let band = Rect::from_min_max(full.min + vec2(0.0, spare[0]), full.max - vec2(0.0, spare[1]));
    let p = ui.painter().clone();
    p.rect_filled(full, 0.0, SURFACE);
    let grip = ui.interact(band, id("grip"), Sense::drag());
    if grip.hovered() {
        ui.ctx().set_cursor_icon(if grip.dragged() { CursorIcon::Grabbing } else { CursorIcon::Grab });
    }
    let mut held = grip.is_pointer_button_down_on().then_some([true; 4]);

    let words = Words::of(s);
    let bars = Leave::ALL.map(|leave| Bar::new(&words, s, leave));
    let barest = &bars[bars.len() - 1];
    let least = [vec2(line_need(ui, barest, false), LINE_H), vec2(stacked_need(ui, barest), STACKED_H)];
    match lie(band.size()) {
        Lie::Stacked => stacked(ui, &p, band, bars.iter().find(|bar| stacked_need(ui, bar) <= band.width()).unwrap_or(barest), s),
        Lie::Line => in_line(ui, &p, band, &bars, s),
    }
    p.rect_stroke(full, 0.0, Stroke::new(1.0f32.max(1.0 / p.pixels_per_point()), STROKE_HI), StrokeKind::Inside);

    for (i, follow) in EDGES.into_iter().enumerate() {
        let resp = ui.interact(edge(full, follow), id(("edge", i)), Sense::drag());
        if resp.hovered() || resp.dragged() {
            ui.ctx().set_cursor_icon(match follow {
                [true, true, false, false] | [false, false, true, true] => CursorIcon::ResizeNwSe,
                [false, true, true, false] | [true, false, false, true] => CursorIcon::ResizeNeSw,
                [true, false, false, false] | [false, false, true, false] => CursorIcon::ResizeHorizontal,
                _ => CursorIcon::ResizeVertical,
            });
        }
        if resp.is_pointer_button_down_on() {
            held = Some(follow);
        }
    }

    let open = |salt: &str| ui.data(|data| data.get_temp::<bool>(id(salt).with("menu"))).unwrap_or(false);
    let menu = ["screenshot", "scene"].into_iter().find(|salt| open(salt)).and_then(|salt| {
        let button = ui.ctx().read_response(id(salt))?.rect;
        let list = ui.ctx().memory(|memory| memory.area_rect(id(salt).with("menu").with("list")))?;
        Some([(button.bottom() + 12.0 + list.height() - band.bottom()).max(0.0), (list.height() + 14.0 - (button.top() - band.top())).max(0.0)])
    });
    Popped { least, held, menu }
}

/// The sides and corners of the window that resize it, as the edges each moves.
const EDGES: [[bool; 4]; 8] = [
    [true, false, false, false],
    [false, true, false, false],
    [false, false, true, false],
    [false, false, false, true],
    [true, true, false, false],
    [false, true, true, false],
    [false, false, true, true],
    [true, false, false, true],
];

/// Where a press resizes `full` by the edges it moves: 5 points along a side, 12 at a corner.
fn edge(full: Rect, [left, top, right, bottom]: [bool; 4]) -> Rect {
    let reach = if (left || right) && (top || bottom) { 12.0 } else { 5.0 };
    let along = |low: bool, high: bool, range: Rangef| match (low, high) {
        (true, _) => Rangef::new(range.min, range.min + reach),
        (_, true) => Rangef::new(range.max - reach, range.max),
        _ => range,
    };
    Rect::from_x_y_ranges(along(left, right, full.x_range()), along(top, bottom, full.y_range()))
}

/// How wide the stacked controls need their window as `bar` says them.
fn stacked_need(ui: &Ui, bar: &Bar) -> f32 {
    let [rec, pause, shot, mark, live, scene, overlay] = bar.widths(ui);
    let strip = 36.0 + text_w(ui, CONTROLS, f(SMALL)) + 12.0 + bar.pin.width(ui) + 2.0 + bar.dock.width(ui) + 5.0;
    let rows = [bar.save.width(ui) + 12.0 + REPLAY_STACKED, rec + pause + shot + mark + 18.0, live + scene + overlay + 12.0];
    rows.into_iter().map(|row| row + 20.0).fold(strip, f32::max)
}

/// The stacked controls in `band`: the title strip, then Save clip and instant
/// replay, recording and what goes with it, and going live, the scene and the overlay.
fn stacked(ui: &Ui, p: &Painter, band: Rect, bar: &Bar, s: &mut State) {
    let strip = Rect::from_min_size(band.min, vec2(band.width(), 36.0));
    p.hline(strip.x_range(), strip.bottom() - 0.5, Stroke::new(1.0, STROKE));
    let y = strip.center().y;
    let dock_w = bar.dock.width(ui);
    let dock_at = Rect::from_min_size(pos2(strip.right() - 5.0 - dock_w, y - 13.0), vec2(dock_w, 26.0));
    let pin_at = Rect::from_min_size(pos2(dock_at.left() - 2.0 - 26.0, y - 13.0), vec2(26.0, 26.0));
    window_buttons(ui, bar, pin_at, dock_at, s);
    crate::wall::logo(ui, pos2(strip.left() + 20.0, y), 16.0);
    p.text(pos2(strip.left() + 36.0, y - 1.0), Align2::LEFT_CENTER, CONTROLS, f(SMALL), MUTED);

    let row = |i: f32| Rect::from_min_size(pos2(band.left() + 10.0, strip.bottom() + 10.0 + i * 42.0), vec2(band.width() - 20.0, 34.0));
    let save_at = Rect::from_min_size(row(0.0).min, vec2(bar.save.width(ui), 34.0));
    save_clip(ui, bar, save_at, s);
    replay_strip(ui, Rect::from_min_max(pos2(save_at.right() + 6.0 + 6.0, row(0.0).top()), row(0.0).max), s, true);
    let w = bar.widths(ui);
    let [rec_at, pause_at, shot_at, mark_at] = fill(row(1.0), [w[0], w[1], w[2], w[3]], [true, false, true, true]);
    let [live_at, scene_at, overlay_at] = fill(row(2.0), [w[4], w[5], w[6]], [true; 3]);
    controls(ui, bar, [rec_at, pause_at, shot_at, mark_at, live_at, scene_at, overlay_at], s);
}

/// How wide the line needs its window as `bar` says the controls, with instant
/// replay's strip at its narrowest or, without `replay`, left out.
fn line_need(ui: &Ui, bar: &Bar, replay: bool) -> f32 {
    let [rec, pause, shot, mark, live, scene, overlay] = bar.widths(ui);
    let replay = if replay { REPLAY_LINE.min + 12.0 } else { 0.0 };
    let controls = rec + pause + shot + mark + 18.0 + RULE_W + live + scene + 6.0 + RULE_W + overlay;
    6.0 + MARK_W + bar.save.width(ui) + 12.0 + replay + controls + 12.0 + bar.pin.width(ui) + 2.0 + bar.dock.width(ui) + 6.0
}

/// The controls in one line along `band`, said as fully as its width lets them:
/// instant replay's strip narrows and then goes before any words do, and then
/// each of `bars` leaves out more, down to the icons.
fn in_line(ui: &Ui, p: &Painter, band: Rect, bars: &[Bar], s: &mut State) {
    let room = band.width();
    let barest = &bars[bars.len() - 1];
    let (bar, replay) = if line_need(ui, &bars[0], true) <= room { (&bars[0], true) } else { (bars.iter().find(|bar| line_need(ui, bar, false) <= room).unwrap_or(barest), false) };
    let y = band.center().y;
    let at = |x: f32, w: f32| Rect::from_min_size(pos2(x, y - 17.0), vec2(w, 34.0));
    crate::wall::logo(ui, pos2(band.left() + 6.0 + MARK_W / 2.0, y), 18.0);
    let save_at = at(band.left() + 6.0 + MARK_W, bar.save.width(ui));
    save_clip(ui, bar, save_at, s);
    let mut x = save_at.right() + 12.0;
    if replay {
        let w = REPLAY_LINE.clamp(room - line_need(ui, bar, false) - 12.0);
        replay_strip(ui, at(x, w), s, true);
        x += w + 12.0;
    }
    let w = bar.widths(ui);
    let [rec_at, pause_at, shot_at, mark_at] = fill(at(x, 0.0), [w[0], w[1], w[2], w[3]], [false; 4]);
    let rule = |x: f32| p.vline(x, Rangef::new(y - 10.0, y + 10.0), Stroke::new(1.0, STROKE_HI));
    rule(mark_at.right() + 7.0);
    let [live_at, scene_at] = fill(at(mark_at.right() + RULE_W, 0.0), [w[4], w[5]], [false; 2]);
    rule(scene_at.right() + 7.0);
    let overlay_at = at(scene_at.right() + RULE_W, w[6]);
    controls(ui, bar, [rec_at, pause_at, shot_at, mark_at, live_at, scene_at, overlay_at], s);
    let (dock_w, pin_w) = (bar.dock.width(ui), bar.pin.width(ui));
    let dock_at = at(band.right() - 6.0 - dock_w, dock_w).shrink2(vec2(0.0, 4.0));
    let pin_at = at(dock_at.left() - 2.0 - pin_w, pin_w).shrink2(vec2(0.0, 4.0));
    window_buttons(ui, bar, pin_at, dock_at, s);
}

/// What the controls say that changes as they are used: the keys, the times, the scene.
struct Words {
    clip_keys: String,
    overlay_keys: String,
    rec_time: String,
    countdown: String,
    live_time: String,
    scene: String,
}

impl Words {
    fn of(s: &State) -> Self {
        Self {
            clip_keys: keys_of(s, "key.clip"),
            overlay_keys: keys_of(s, "key.overlay"),
            rec_time: s.snap.recording.map(|t| kit::mmss(t.as_secs() as u32)).unwrap_or_default(),
            countdown: s.countdown.map(|at| format!("in {}", (at - s.t).ceil().max(1.0) as u32)).unwrap_or_default(),
            live_time: s.snap.streaming.filter(|_| s.snap.stream_live).map(|t| kit::mmss(t.as_secs() as u32)).unwrap_or_default(),
            scene: s.scenes.get(s.active_scene).map_or_else(|| "No scene".to_owned(), |scene| scene.name.clone()),
        }
    }
}

/// How much of what they say the controls leave out where there is no room for
/// all of it: the keys first, then the words of the controls used least, down to
/// their icons. Each leaves out what those before it do, and more.
#[derive(Clone, Copy, PartialEq, PartialOrd, Debug)]
enum Leave {
    Nothing,
    Keys,
    Dock,
    Overlay,
    Bookmark,
    Scene,
    Screenshot,
    Live,
    Record,
    Save,
}

impl Leave {
    const ALL: [Leave; 10] = [Leave::Nothing, Leave::Keys, Leave::Dock, Leave::Overlay, Leave::Bookmark, Leave::Scene, Leave::Screenshot, Leave::Live, Leave::Record, Leave::Save];
}

/// The parts that are there, in their order.
fn bits<'a, const N: usize>(parts: [Option<Bit<'a>>; N]) -> Vec<Bit<'a>> {
    parts.into_iter().flatten().collect()
}

/// The controls, docked or popped out, saying what a `Leave` lets them.
struct Bar<'a> {
    save: Button<'a>,
    rec: Button<'a>,
    pause: Button<'a>,
    shot: Button<'a>,
    mark: Button<'a>,
    live: Button<'a>,
    scene: Button<'a>,
    overlay: Button<'a>,
    pin: Button<'a>,
    dock: Button<'a>,
}

impl<'a> Bar<'a> {
    fn new(w: &'a Words, s: &State, leave: Leave) -> Self {
        let says = |part: Leave, bit: Bit<'a>| (leave < part).then_some(bit);
        let rec = match (s.snap.recording, s.countdown) {
            (Some(_), _) => bits([Some(Bit::Dot(RED)), says(Leave::Record, Bit::Words("Rec")), Some(Bit::Num(&w.rec_time))]),
            (None, Some(_)) => bits([Some(Bit::Ring), says(Leave::Record, Bit::Words("Record")), Some(Bit::Num(&w.countdown))]),
            (None, None) => bits([Some(Bit::Ring), says(Leave::Record, Bit::Words("Record"))]),
        };
        let live = match s.snap.streaming {
            Some(_) if s.snap.stream_live => bits([Some(Bit::Dot(RED)), says(Leave::Live, Bit::Words("Live")), Some(Bit::Num(&w.live_time))]),
            Some(_) => bits([Some(Bit::Dot(RED)), says(Leave::Live, Bit::Words("Connecting"))]),
            None => bits([Some(Bit::Icon(ico::ON_AIR)), says(Leave::Live, Bit::Words("Go live"))]),
        };
        let overlay = match says(Leave::Overlay, Bit::Words("Overlay")) {
            Some(words) => bits([Some(words), says(Leave::Keys, Bit::Keys(&w.overlay_keys))]),
            None => vec![Bit::Icon(ico::OVERLAY)],
        };
        let saves = s.snap.replay.is_some() && s.page != Page::Library;
        let plain = |parts: &[Bit<'a>]| bar_button(parts, Look::Plain(false));
        Self {
            save: bar_button(&bits([Some(Bit::Icon(ico::SAVE)), says(Leave::Save, Bit::Strong("Save clip")), says(Leave::Keys, Bit::Keys(&w.clip_keys))]), if saves { Look::Primary } else { Look::Plain(false) }),
            rec: plain(&rec),
            pause: Button { bits: vec![Bit::Icon(if s.snap.paused { ico::PLAY } else { ico::PAUSE })], look: Look::Plain(s.snap.paused), pad: (10.0, 10.0), gap: 6.0 },
            shot: plain(&bits([Some(Bit::Icon(ico::CAMERA)), says(Leave::Screenshot, Bit::Words("Screenshot")), Some(Bit::Chevron)])),
            mark: plain(&bits([Some(Bit::Icon(ico::BOOKMARK)), says(Leave::Bookmark, Bit::Words("Bookmark"))])),
            live: plain(&live),
            scene: plain(&bits([Some(Bit::Icon(ico::LAYERS)), says(Leave::Scene, Bit::Words(&w.scene)), Some(Bit::Chevron)])),
            overlay: plain(&overlay),
            pin: Button { bits: vec![Bit::Icon(if s.pinned { ico::PINNED } else { ico::PIN })], look: Look::Top(s.pinned), pad: (6.0, 6.0), gap: 0.0 },
            dock: Button { bits: bits([Some(Bit::Icon(ico::DOCK)), says(Leave::Dock, Bit::Words("Dock"))]), look: Look::Top(false), pad: (8.0, 8.0), gap: 6.0 },
        }
    }

    /// How wide recording, pause, the screenshot, the bookmark, going live, the scene and the overlay are.
    fn widths(&self, ui: &Ui) -> [f32; 7] {
        [&self.rec, &self.pause, &self.shot, &self.mark, &self.live, &self.scene, &self.overlay].map(|button| button.width(ui))
    }
}

/// Save clip in `at`, a raised button while instant replay is off.
fn save_clip(ui: &Ui, bar: &Bar, at: Rect, s: &mut State) {
    let tip = with_keys(&format!("Save the last {} as a clip", kit::mmss(s.clip().as_secs() as u32)), &keys_of(s, "key.clip"));
    if bar.save.show(ui, at, "save-clip").on_hover_text(tip).clicked() {
        if s.snap.replay.is_some() {
            s.actions.push(Action::Clip);
        } else {
            s.say("Instant replay is off: turn it on to keep the last minutes", true);
        }
    }
}

/// The pin that keeps the popped window on top, and Dock.
fn window_buttons(ui: &Ui, bar: &Bar, pin_at: Rect, dock_at: Rect, s: &mut State) {
    let pin_tip = if s.pinned { "Stays on top of the game. Click to let other windows cover it" } else { "Other windows can cover it. Click to keep it on top" };
    if bar.pin.show(ui, pin_at, "pin").on_hover_text(pin_tip).clicked() {
        (s.pinned, s.changed) = (!s.pinned, true);
    }
    if bar.dock.show(ui, dock_at, "dock-window").on_hover_text("Put the controls back in the main window").clicked() {
        (s.popped, s.changed) = (false, true);
    }
}

/// Instant replay at a glance: its dot, its name (unless `short`), its ticks, and
/// how much it keeps, saying so and the memory that takes unless `short`, and only
/// the time where a short strip is narrow. Where each part goes hangs on the
/// strip's width alone: the words keep room for the most they ever say.
fn replay_strip(ui: &Ui, r: Rect, s: &mut State, short: bool) {
    let p = ui.painter();
    let y = r.center().y;
    dot(p, pos2(r.left() + 3.5, y), CLIP);
    let label = if short { r.left() + 7.0 } else { p.text(pos2(r.left() + 17.0, y - 1.0), Align2::LEFT_CENTER, "Instant replay", f(SMALL), MUTED).right() };
    let tight = short && r.width() < 170.0;
    let (time, words) = match s.snap.replay {
        Some(_) if short => (kit::mmss(s.kept() as u32), "kept".to_owned()),
        Some((_, bytes)) => (kit::mmss(s.kept() as u32), format!("kept, {} MB {}", bytes >> 20, if s.snap.replay_on_disk { "on disk" } else { "in memory" })),
        None if s.get("replay.on") == 1 && tight => ("0:00".to_owned(), String::new()),
        None if s.get("replay.on") == 1 => (String::new(), "Starting".into()),
        None => (String::new(), "Off".into()),
    };
    let longest = kit::mmss(s.replay_length().as_secs() as u32);
    let time_w = ['0', '8'].map(|digit| text_w(ui, &longest.replace(|c: char| c.is_ascii_digit(), &digit.to_string()), din(SMALL))).into_iter().fold(0.0, f32::max);
    let time_x = if tight {
        if time.is_empty() {
            p.text(pos2(r.right(), y - 1.0), Align2::RIGHT_CENTER, &words, f(SMALL), FAINT);
        }
        r.right()
    } else {
        let most = if short { "kept".to_owned() } else { format!("kept, {} MB in memory", "8".repeat(s.snap.replay.map_or(0, |(_, bytes)| bytes >> 20).to_string().len().max(4))) };
        let words_x = r.right() - [most.as_str(), "Starting", "Off"].map(|text| text_w(ui, text, f(SMALL))).into_iter().fold(0.0, f32::max);
        p.text(pos2(words_x, y - 1.0), Align2::LEFT_CENTER, &words, f(SMALL), FAINT);
        words_x - 6.0
    };
    if !time.is_empty() {
        num(p, pos2(time_x, y), Align2::RIGHT_CENTER, &time, SMALL, if s.snap.replay.is_some() { TEXT } else { FAINT });
    }
    let ticks = Rect::from_min_max(pos2(label + 10.0, y - 6.0), pos2(time_x - time_w.max(text_w(ui, "Off", f(SMALL))) - 10.0, y + 6.0));
    replay_ticks(ui, ticks, "replay-strip", s);
}

/// Equal segments along `r`, as many as its width holds 7 points apart, on whole
/// pixels; each lit as far as `filled` (0 to 1) of them all is, the one it ends in
/// part way. Only their colours hang on `filled`.
fn ticks(r: Rect, filled: f32, pixels_per_point: f32) -> Vec<(Rect, Color32)> {
    let count = ((r.width() + 2.0) / 7.0).round().max(8.0) as usize;
    let w = (r.width() - 2.0 * (count - 1) as f32) / count as f32;
    if w <= 0.5 {
        return Vec::new();
    }
    let snap = |x: f32| (x * pixels_per_point).round() / pixels_per_point;
    let lit = filled.clamp(0.0, 1.0) * count as f32;
    (0..count)
        .map(|i| {
            let left = r.left() + i as f32 * (w + 2.0);
            let tick = Rect::from_x_y_ranges(snap(left)..=snap(left + w), snap(r.top())..=snap(r.bottom()));
            (tick, NESTED.lerp_to_gamma(MUTED, (lit - i as f32).clamp(0.0, 1.0)))
        })
        .collect()
}

/// A tick for each part of what instant replay can keep, lit as far as it is
/// kept. A click or a drag along it shows that moment in place of the program.
pub(crate) fn replay_ticks(ui: &Ui, r: Rect, salt: impl Salt, s: &mut State) {
    let length = s.replay_length().as_secs().max(1) as f32;
    let kept = s.kept();
    for (tick, colour) in ticks(r, kept as f32 / length, ui.pixels_per_point()) {
        ui.painter().rect_filled(tick, kit::CORNER, colour);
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

/// Recording, pause, the screenshot and the bookmark; going live and the scene;
/// the overlay: each in its place of `at`, and what a click on it does.
fn controls(ui: &Ui, bar: &Bar, at: [Rect; 7], s: &mut State) {
    let [rec_at, pause_at, shot_at, mark_at, live_at, scene_at, overlay_at] = at;
    let recording = s.snap.recording;
    let rec_tip = with_keys(if recording.is_some() { "Stop recording" } else { "Start recording" }, &keys_of(s, "key.record"));
    if bar.rec.show(ui, rec_at, "record").on_hover_text(rec_tip).clicked() {
        s.actions.push(Action::Record);
    }
    let pause_tip = with_keys(if s.snap.paused { "Go on with the recording" } else { "Pause the recording" }, &keys_of(s, "key.pause"));
    if bar.pause.show(ui, pause_at, "pause").on_hover_text(pause_tip).clicked() {
        if recording.is_some() {
            s.actions.push(Action::Pause);
        } else {
            s.say("Nothing is being recorded to pause", true);
        }
    }
    let resp = bar.shot.show(ui, shot_at, "screenshot").on_hover_text("Screenshot: the display, the window in front, or a part you drag out");
    let (display, window, region, text) = (keys_of(s, "key.shot"), keys_of(s, "key.window"), keys_of(s, "key.snip"), keys_of(s, "key.ocr"));
    let items = [("Display", display.as_str()), ("Window", window.as_str()), ("Region", region.as_str()), ("-", ""), ("Copy text from the screen", text.as_str())];
    match kit::menu(ui, &resp, shot_at, "Screenshot", &items) {
        Some(0) => s.actions.push(Action::Screenshot { window: false }),
        Some(1) => s.actions.push(Action::Screenshot { window: true }),
        Some(2) => s.actions.push(Action::SnipRegion),
        Some(4) => s.actions.push(Action::OcrRegion),
        _ => {}
    }
    if bar.mark.show(ui, mark_at, "bookmark").on_hover_text(with_keys("Bookmark this moment, in the recording and in instant replay", &keys_of(s, "key.mark"))).clicked() {
        s.actions.push(Action::Bookmark);
    }

    let streaming = s.snap.streaming;
    let live_tip = if streaming.is_some() { "End the stream" } else { "Go live, to the places set on the Stream page" };
    if bar.live.show(ui, live_at, "live").on_hover_text(live_tip).clicked() {
        if streaming.is_some() || s.stream_to().is_some() {
            s.actions.push(Action::Stream);
        } else {
            (s.page, s.tab, s.open) = (Page::Settings, settings::section_at("Stream"), None);
            s.say("Paste your stream key on the Stream page to go live", false);
        }
    }
    let resp = bar.scene.show(ui, scene_at, "scene").on_hover_text("The scene on air. Click to switch");
    let names: Vec<String> = s.scenes.iter().map(|scene| scene.name.clone()).collect();
    let items: Vec<(&str, &str)> = names.iter().enumerate().map(|(i, name)| (name.as_str(), if i == s.active_scene { "On air" } else { "" })).collect();
    if let Some(i) = kit::menu(ui, &resp, scene_at, "Put on air", &items) {
        s.actions.push(Action::SwitchScene(i));
    }
    if bar.overlay.show(ui, overlay_at, "overlay").on_hover_text(with_keys("Open the overlay over the game", &keys_of(s, "key.overlay"))).clicked() {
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

    fn popped_at(size: Vec2, made: State) -> (egui_kittest::Harness<'static>, Rc<RefCell<State>>, Rc<RefCell<Option<Popped>>>) {
        let state = Rc::new(RefCell::new(made));
        let asked = Rc::new(RefCell::new(None));
        let (shown, told, mut ready) = (state.clone(), asked.clone(), false);
        let harness = egui_kittest::Harness::builder().with_size(size).build_ui(move |ui| {
            if !std::mem::replace(&mut ready, true) {
                return kit::install(ui.ctx());
            }
            *told.borrow_mut() = Some(window(ui, &mut shown.borrow_mut(), [0.0; 2]));
        });
        (harness, state, asked)
    }

    fn replaying(kept: u64, bytes: usize) -> State {
        let mut made = State::new(PathBuf::from("C:\\Clips"));
        made.snap.replay = Some((Duration::from_secs(kept), bytes));
        made.popped = true;
        made
    }

    #[test]
    fn a_click_on_instant_replays_ticks_shows_that_moment() {
        assert_eq!(replaying(60, 0).replay_length(), Duration::from_secs(120));
        for size in [CONTROLS_SIZE, vec2(1100.0, 48.0)] {
            let (mut harness, state, _) = popped_at(size, replaying(60, 0));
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
                assert_eq!(asked, [Duration::from_secs(back)], "a click {along} along, at {size:?}");
            }
        }
    }

    #[test]
    fn instant_replays_ticks_stay_put_as_it_fills() {
        let r = Rect::from_min_size(pos2(10.3, 4.0), vec2(301.7, 12.0));
        let (third, most) = (ticks(r, 0.33, 1.5), ticks(r, 0.71, 1.5));
        assert_eq!(third.iter().map(|(tick, _)| *tick).collect::<Vec<_>>(), most.iter().map(|(tick, _)| *tick).collect::<Vec<_>>(), "the same segments");
        assert_ne!(third.iter().map(|(_, colour)| *colour).collect::<Vec<_>>(), most.iter().map(|(_, colour)| *colour).collect::<Vec<_>>(), "lit further");
        let widths: Vec<f32> = third.iter().map(|(tick, _)| (tick.width() * 1.5).round()).collect();
        assert!(widths.iter().all(|w| (w - widths[0]).abs() <= 1.0), "equal segments on whole pixels: {widths:?}");
        assert!(third.windows(2).all(|pair| pair[0].0.right() < pair[1].0.left()), "apart");
        assert_eq!(ticks(r, 1.0, 1.5).iter().map(|(_, colour)| *colour).collect::<Vec<_>>(), vec![MUTED; third.len()], "all lit when full");

        for size in [CONTROLS_SIZE, vec2(1100.0, 48.0)] {
            let strip = |kept: u64, bytes: usize| {
                let (mut harness, ..) = popped_at(size, replaying(kept, bytes));
                harness.run_steps(2);
                harness.ctx.read_response(id("replay-strip")).expect("the ticks take clicks").rect
            };
            assert_eq!(strip(9, 40 << 20), strip(119, 2210 << 20), "the strip does not move as it fills, at {size:?}");
        }
    }

    #[test]
    fn the_popped_controls_lie_by_the_windows_shape() {
        assert_eq!(lie(CONTROLS_SIZE), Lie::Stacked);
        assert_eq!(lie(vec2(1100.0, 48.0)), Lie::Line);
        assert_eq!(lie(vec2(1100.0, STACKED_H - 1.0)), Lie::Line, "short of the stacked controls' height: one line");
        assert_eq!(lie(vec2(900.0, 400.0)), Lie::Stacked);

        let all = ["save-clip", "record", "pause", "screenshot", "bookmark", "live", "scene", "overlay", "pin", "dock-window"];
        let (mut harness, _, asked) = popped_at(vec2(1100.0, 48.0), replaying(60, 0));
        harness.run_steps(2);
        let least = asked.borrow().as_ref().expect("drawn").least;
        assert!(least[0].x > least[1].x && least[0].y < least[1].y, "one line is wider and shorter than the stacked controls: {least:?}");
        for width in [least[0].x, 640.0, 800.0, 1000.0, 1100.0, 1600.0] {
            let (mut harness, ..) = popped_at(vec2(width, 48.0), replaying(60, 0));
            harness.run_steps(2);
            let rects: Vec<Rect> = all.iter().map(|salt| harness.ctx.read_response(id(*salt)).unwrap_or_else(|| panic!("{salt} at {width}")).rect).collect();
            for (i, r) in rects.iter().enumerate() {
                assert!(Rect::from_min_size(Pos2::ZERO, vec2(width, 48.0)).contains_rect(*r), "{} inside at {width}", all[i]);
                for (j, other) in rects.iter().enumerate().skip(i + 1) {
                    assert!(!r.intersects(*other), "{} and {} apart at {width}", all[i], all[j]);
                }
            }
            assert!(rects.windows(2).all(|pair| pair[0].left() < pair[1].left()), "in order at {width}");
            let replay = harness.ctx.read_response(id("replay-strip")).is_some();
            assert_eq!(replay, width >= 1100.0, "instant replay's strip goes first, at {width}");
        }
    }

    #[test]
    fn a_press_moves_the_window_from_where_no_control_is_and_resizes_it_from_its_edges() {
        let (mut harness, _, asked) = popped_at(vec2(1100.0, 48.0), replaying(60, 0));
        harness.run_steps(2);
        let held_at = |harness: &mut egui_kittest::Harness, at: Pos2| {
            harness.hover_at(at);
            harness.drag_at(at);
            harness.run_steps(1);
            let held = asked.borrow().as_ref().expect("drawn").held;
            harness.drop_at(at);
            harness.run_steps(1);
            held
        };
        let record = harness.ctx.read_response(id("record")).expect("drawn").rect;
        let save = harness.ctx.read_response(id("save-clip")).expect("drawn").rect;
        assert_eq!(held_at(&mut harness, pos2(12.0, 24.0)), Some([true; 4]), "the mark moves it");
        assert_eq!(held_at(&mut harness, pos2(save.right() + 6.0, 24.0)), Some([true; 4]), "and so does the room between two controls");
        assert_eq!(held_at(&mut harness, record.center()), None, "a control keeps its press");
        assert_eq!(held_at(&mut harness, pos2(1098.0, 24.0)), Some([false, false, true, false]), "the right side resizes it");
        assert_eq!(held_at(&mut harness, pos2(550.0, 1.0)), Some([false, true, false, false]), "and the top");
        assert_eq!(held_at(&mut harness, pos2(2.0, 46.0)), Some([true, false, false, true]), "and the bottom left corner");
    }
}
