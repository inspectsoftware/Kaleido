//! The top bar every page sits under: the mark, the page's name and a line about it,
//! the five pages, the privacy shield, what Discord sees and the profile.
use crate::{
    kit::{self, ico, *},
    settings,
    state::{Action, FileKind, Page, State},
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
        Bit::Icon(_) | Bit::Chevron => 12.0,
        Bit::Words(s) | Bit::Quiet(s) => text_w(ui, s, f(WORDS)),
    }
}

/// How a button along the top bar is drawn when it is not hovered.
#[derive(Clone, Copy, PartialEq)]
enum Look {
    Bare,
    Raised,
    On,
}

struct Button<'a> {
    bits: Vec<Bit<'a>>,
    look: Look,
}

impl Button<'_> {
    const PAD: f32 = 9.0;
    const GAP: f32 = 6.0;

    fn width(&self, ui: &Ui) -> f32 {
        2.0 * Self::PAD + self.bits.iter().map(|b| bit_w(ui, *b)).sum::<f32>() + Self::GAP * self.bits.len().saturating_sub(1) as f32
    }

    fn show(&self, ui: &Ui, r: Rect, salt: impl Salt) -> Response {
        let resp = hit(ui, r, salt);
        let p = ui.painter();
        let (hot, held) = (resp.hovered(), resp.is_pointer_button_down_on());
        match self.look {
            Look::On => {
                p.rect_filled(r, kit::CORNER, TEAL_ON);
                outline(p, r, 1.0, TEAL_EDGE);
            }
            Look::Raised => {
                p.rect_filled(r, kit::CORNER, if held { PRESSED } else if hot { NESTED } else { RAISED });
                outline(p, r, 1.0, STROKE_HI);
            }
            Look::Bare if held || hot => drop(p.rect_filled(r, kit::CORNER, if held { NESTED } else { RAISED })),
            Look::Bare => {}
        }
        let fg = if self.look != Look::Bare || hot { TEXT } else { MUTED };
        let mut x = r.left() + Self::PAD;
        let y = r.center().y;
        for bit in &self.bits {
            match *bit {
                Bit::Icon(g) => drop(p.text(pos2(x + 6.0, y), Align2::CENTER_CENTER, g, icon(12.0), fg)),
                Bit::Chevron => drop(p.text(pos2(x + 6.0, y), Align2::CENTER_CENTER, ico::DOWN, icon(9.0), FAINT)),
                Bit::Words(s) => drop(p.text(pos2(x, y - 1.0), Align2::LEFT_CENTER, s, f(WORDS), fg)),
                Bit::Quiet(s) => drop(p.text(pos2(x, y - 1.0), Align2::LEFT_CENTER, s, f(WORDS), FAINT)),
            }
            x += bit_w(ui, *bit) + Self::GAP;
        }
        resp
    }
}

const WORDS: f32 = 12.5;

fn glyph(page: Page) -> &'static str {
    match page {
        Page::Home => "\u{E80F}",
        Page::Studio => "\u{E714}",
        Page::Live => ico::ON_AIR,
        Page::Library => "\u{E8F1}",
        Page::Settings => "\u{E713}",
    }
}

/// One line about the page that is open, beside its name.
fn summary(s: &State) -> String {
    let count = |kind: FileKind| s.items.iter().filter(|item| item.kind == kind).count();
    match s.page {
        Page::Home => crate::home::now(s),
        Page::Studio => "What is captured, how it sounds and what is kept".to_owned(),
        Page::Live => "Streams, alerts and what Discord sees".to_owned(),
        Page::Library => format!(
            "{} files: {} clips, {} recordings, {} screenshots",
            s.items.len(),
            count(FileKind::Clip),
            count(FileKind::Recording),
            count(FileKind::Screenshot)
        ),
        Page::Settings => "How Kaleido records, sounds and starts".to_owned(),
    }
}

/// The top bar, one thin line over the cards: the mark, the page's name and a line
/// about it on the left, the pages in the middle, and the privacy shield, what Discord
/// sees and the profile on the right.
pub fn top(ui: &Ui, window: Rect, s: &mut State) {
    let p = ui.painter().clone();
    let y = window.top() + crate::layout::BAR / 2.0;
    let edge = crate::layout::MARGIN + 4.0;

    let mark = Rect::from_center_size(pos2(window.left() + edge + 11.0, y), vec2(22.0, 22.0));
    crate::wall::logo(ui, mark.center(), 20.0);
    if hit(ui, mark, "mark").on_hover_text("Home").clicked() {
        (s.page, s.open) = (Page::Home, None);
    }
    let title_x = mark.right() + 9.0;
    let title_w = text_w(ui, s.page.name(), sb(15.0));
    p.text(pos2(title_x, y - 1.0), Align2::LEFT_CENTER, s.page.name(), sb(15.0), TEXT);
    let title_end = title_x + title_w + 16.0;

    let profile_name = elide(ui, s.active_profile.as_deref().unwrap_or("No profile"), f(WORDS), 160.0);
    let profile = Button { bits: vec![Bit::Icon(ico::GAME), Bit::Words(&profile_name), Bit::Chevron], look: Look::Raised };
    let shield_on = s.get("privacy.on") == 1;
    let shield = Button { bits: vec![Bit::Icon(ico::LOCK), Bit::Words(if shield_on { "Shield on" } else { "Shield off" })], look: if shield_on { Look::On } else { Look::Bare } };
    let sees = elide(ui, &discord_sees(s), f(WORDS), 220.0);
    let discord = Button { bits: vec![Bit::Icon(ico::SHARE), Bit::Quiet("Discord sees"), Bit::Words(&sees)], look: Look::Bare };
    let mut right = kit::Row(Rect::from_min_max(pos2(title_end, y - 13.0), pos2(window.right() - edge, y + 13.0)));
    let profile_at = right.right(profile.width(ui));
    right.right(2.0);
    let discord_at = right.right(discord.width(ui));
    let shield_at = right.right(shield.width(ui));
    let right_start = shield_at.left() - 16.0;

    let full: Vec<f32> = Page::ALL.iter().map(|page| 34.0 + text_w(ui, page.name(), sb(WORDS))).collect();
    let labelled = full.iter().sum::<f32>() + 6.0 <= right_start - title_end;
    let widths: Vec<f32> = if labelled { full } else { vec![30.0; Page::ALL.len()] };
    let group_w = widths.iter().sum::<f32>() + 6.0;
    let left = (window.center().x - group_w / 2.0).min(right_start - group_w).max(title_end);
    let group = Rect::from_min_size(pos2(left, y - 15.0), vec2(group_w, 30.0));
    p.rect_filled(group, kit::CORNER, WELL);
    outline(&p, group, 1.0, STROKE);
    let mut x = group.left() + 3.0;
    for (page, w) in Page::ALL.into_iter().zip(&widths) {
        let cell = Rect::from_min_size(pos2(x, group.top() + 3.0), vec2(*w, 24.0));
        let resp = hit(ui, cell, ("page", page));
        let on = s.page == page;
        if on {
            p.rect_filled(cell, kit::CORNER - 2.0, TEAL_ON);
            outline(&p, cell, 1.0, TEAL_EDGE);
        } else if resp.hovered() {
            p.rect_filled(cell, kit::CORNER - 2.0, RAISED);
        }
        let ink = if on || resp.hovered() { TEXT } else { MUTED };
        if labelled {
            p.text(pos2(cell.left() + 10.0, cell.center().y), Align2::LEFT_CENTER, glyph(page), icon(12.0), ink);
            p.text(pos2(cell.left() + 27.0, cell.center().y - 1.0), Align2::LEFT_CENTER, page.name(), sb(WORDS), ink);
        } else {
            p.text(cell.center(), Align2::CENTER_CENTER, glyph(page), icon(13.0), ink);
        }
        let resp = if labelled { resp } else { resp.on_hover_text(page.name()) };
        if resp.clicked() {
            (s.page, s.open) = (page, None);
        }
        x += w;
    }

    let room = group.left() - 20.0 - (title_x + title_w + 12.0);
    if room > 40.0 {
        let line = summary(s);
        let shown = elide(ui, &line, f(WORDS), room);
        let at = Rect::from_min_size(pos2(title_x + title_w + 12.0, y - 10.0), vec2(room, 20.0));
        p.text(at.left_center() - vec2(0.0, 1.0), Align2::LEFT_CENTER, &shown, f(WORDS), FAINT);
        if shown != line {
            ui.interact(at, id("summary"), Sense::hover()).on_hover_text(line);
        }
    }

    let resp = profile.show(ui, profile_at, "profile").on_hover_text("The profile in use: what it records, how, and its hotkeys");
    let mut items: Vec<(&str, &str)> = s.profiles.iter().map(|name| (name.as_str(), if Some(name) == s.active_profile.as_ref() { "In use" } else { "" })).collect();
    if !items.is_empty() {
        items.push(("-", ""));
    }
    items.push(("Edit profiles", ""));
    if let Some(i) = kit::menu(ui, &resp, profile_at, "Profile", &items) {
        match s.profiles.get(i) {
            Some(name) => s.actions.push(Action::LoadProfile(name.clone())),
            None => (s.page, s.tab, s.open) = (Page::Settings, settings::section_at("Profiles"), None),
        }
    }
    if shield.show(ui, shield_at, "shield").on_hover_text("Privacy shield: while a protected app is in front, the picture holds its last safe frame").clicked() {
        s.set("privacy.on", 1 - s.get("privacy.on"));
    }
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
            (tick, NESTED.lerp_to_gamma(LIT, (lit - i as f32).clamp(0.0, 1.0)))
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
        assert_eq!(ticks(r, 1.0, 1.5).iter().map(|(_, colour)| *colour).collect::<Vec<_>>(), vec![LIT; third.len()], "all lit when full");
    }
}
