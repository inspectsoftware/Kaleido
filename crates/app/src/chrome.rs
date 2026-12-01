//! What every page sits in: the top cluster (the name, the five pages, the privacy
//! shield, what Discord sees and the profile), and the quiet stats in the bottom corners.
use crate::{
    kit::{self, ico, *},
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

/// One piece of what a button shows, left to right.
#[derive(Clone, Copy)]
enum Bit<'a> {
    Icon(&'a str),
    Words(&'a str),
    Quiet(&'a str),
    Chevron,
}

fn bit_w(ui: &Ui, bit: Bit) -> f32 {
    match bit {
        Bit::Icon(_) | Bit::Chevron => 14.0,
        Bit::Words(s) | Bit::Quiet(s) => text_w(ui, s, f(BODY)),
    }
}

struct Button<'a> {
    bits: Vec<Bit<'a>>,
    on: bool,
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
        let on = self.on;
        let (fill, fg) = (if on || held { NESTED } else if hot { RAISED } else { Color32::TRANSPARENT }, if on || hot { TEXT } else { MUTED });
        p.rect_filled(r, kit::CORNER, fill);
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
                Bit::Quiet(s) => {
                    p.text(pos2(x, y - 1.0), Align2::LEFT_CENTER, s, f(BODY), FAINT);
                }
            }
            x += bit_w(ui, *bit) + self.gap;
        }
        resp
    }
}

fn top_button<'a>(bits: &[Bit<'a>], on: bool) -> Button<'a> {
    Button { bits: bits.to_vec(), on, pad: (14.0, 14.0), gap: 7.0 }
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

/// Equal segments along `r`, as many as its width holds 7 points apart, on whole
/// pixels; each lit as far as `filled` (0 to 1) of them all is, the one it ends in
/// part way. Only their colours hang on `filled`.
pub(crate) fn ticks(r: Rect, filled: f32, pixels_per_point: f32) -> Vec<(Rect, Color32)> {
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
pub(crate) fn moment_back(along: f32, kept: u64, length: f32) -> std::time::Duration {
    let back = kept as f32 - along.clamp(0.0, 1.0) * length;
    std::time::Duration::from_secs(back.round().clamp(1.0, kept as f32) as u64)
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

    fn replaying(kept: u64) -> State {
        let mut made = State::new(PathBuf::from("C:\\Clips"));
        made.snap.replay = Some((Duration::from_secs(kept), 0));
        made
    }

    #[test]
    fn a_click_on_instant_replays_ticks_shows_that_moment() {
        let state = Rc::new(RefCell::new(replaying(60)));
        assert_eq!(state.borrow().replay_length(), Duration::from_secs(120));
        let (shown, mut ready) = (state.clone(), false);
        let strip = Rect::from_min_size(pos2(20.0, 20.0), vec2(600.0, 12.0));
        let mut harness = egui_kittest::Harness::builder().with_size(vec2(640.0, 60.0)).build_ui(move |ui| {
            if !std::mem::replace(&mut ready, true) {
                return kit::install(ui.ctx());
            }
            replay_ticks(ui, strip, "replay-strip", &mut shown.borrow_mut());
        });
        harness.run_steps(2);
        for (along, back) in [(0.25, 30), (0.0, 60), (0.9, 1)] {
            state.borrow_mut().actions.clear();
            let at = pos2(strip.left() + along * strip.width(), strip.center().y);
            harness.hover_at(at);
            harness.drag_at(at);
            harness.drop_at(at);
            harness.run_steps(2);
            let asked: Vec<Duration> = state.borrow().actions.iter().filter_map(|action| if let Action::PreviewReplay(back) = action { Some(*back) } else { None }).collect();
            assert_eq!(asked, [Duration::from_secs(back)], "a click {along} along");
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
    }
}
