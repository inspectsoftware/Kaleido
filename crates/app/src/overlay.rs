//! The overlay: a hotkey (Alt + Z unless the user changes it) brings it up over
//! the game on the display in front, laid out as GeForce Experience lays its own
//! (concept 07, chosen by the owner 2026-11-20): the game dims, a line across the
//! top holds the name, what is running and small tiles at the right, and a row of
//! big tiles sits in the middle, each with a short menu that drops open under
//! it. Esc, the hotkey again or a click on the dim puts it away.
//!
//! It is a window of the background thread's, so it works while Kaleido's
//! own window is hidden in the tray. Windows is told to leave it out of
//! everything captured, as the mark is: it is never in a recording, the replay
//! buffer or the output window. egui lays it out (`draw`, plain data in, a
//! pick out, testable off screen); `raster` paints egui's triangles on the CPU
//! and Windows shows the pixels with their own see-through corners.
//!
//! A game in exclusive fullscreen owns the display: nothing can be shown over
//! it without reaching into the game, which Kaleido does not do. There the
//! overlay does not open (taking the keyboard would knock the game out of
//! fullscreen) and says why. Borderless and windowed games are fine.
use crate::{
    kit::{f, install, mmss, sb, bold},
    raster,
    switcher::Choice,
    wall::{CHIP, DIM as W_DIM, FNT, INK, LIT, RED, SOFT, TXT, al, caps, dot, edge, glow, glyph, ico as w_ico, keys, keys_w, num, num_w, put, rrect, text, vquad, wid},
};
use eframe::egui::{self, *};
use kaleido_engine::{Snapshot, StagePick, StageSource};
use std::{cell::RefCell, f32::consts::TAU, sync::atomic::Ordering::Relaxed, time::Instant};
use windows::{
    Win32::{
        Foundation::{COLORREF, HWND, LPARAM, LRESULT, POINT, RECT, SIZE as Extent, WPARAM},
        Graphics::Gdi::*,
        UI::{
            HiDpi::{GetDpiForMonitor, MDT_EFFECTIVE_DPI},
            Input::KeyboardAndMouse::{TME_LEAVE, TRACKMOUSEEVENT, TrackMouseEvent, VK_ESCAPE},
            Shell::{QUNS_RUNNING_D3D_FULL_SCREEN, SHQueryUserNotificationState},
            WindowsAndMessaging::*,
        },
    },
    core::w,
};

/// The least room the overlay needs, in points. A display with less (a small
/// one at a high scale) is drawn at a smaller scale, so all of it fits.
pub const LEAST: Vec2 = vec2(1260.0, 840.0);

/// What the overlay shows. Plain data, so `draw` can be tested off screen.
#[derive(Clone, PartialEq, Default, Debug)]
pub struct View {
    /// How long the running recording is, in seconds, and whether it is held.
    pub recording: Option<u64>,
    pub paused: bool,
    /// How long the stream has been live, once the service takes it.
    pub live: Option<u64>,
    /// Instant replay as set, and how much it holds now, in seconds.
    pub replay: bool,
    pub kept: Option<u64>,
    /// How much a clip saved now holds: the clip hotkey's length, at most what is kept.
    pub clip: u64,
    pub mic: bool,
    /// The output window is on.
    pub stage: bool,
    /// The output window's four programs (empty where none is set), and what
    /// it shows as last asked for (`None` while it is off).
    pub programs: Vec<String>,
    pub current: Option<Choice>,
    /// The switcher's keys, as "Win + Alt + O / P", for the cell that opens it.
    pub switch_keys: String,
    /// Each hotkey's text, by its number less one (see `background::start`).
    pub keys: Vec<String>,
    /// Why capture is not running, when it is not.
    pub problem: Option<String>,
    /// What is captured, and how it is encoded, for the line at the top.
    pub source: String,
    pub encoding: String,
    /// How long instant replay keeps, in seconds: the ring round its face fills to it.
    pub length: u64,
}

/// What a click in the overlay asks for.
#[derive(Clone, Copy, PartialEq, Debug)]
pub enum Pick {
    /// What the hotkey of this number does.
    Hotkey(usize),
    /// Turn a setting on or off: `replay.on`, `audio.mic` or `stage.on`. The
    /// window owns the settings, so it carries this out.
    Flip(&'static str),
    /// Show Kaleido's window on this view: 1 the library, 2 every option.
    Open(usize),
    /// Put the overlay away: a click on the dim.
    Close,
}

impl Pick {
    /// These put the overlay away before they are carried out: files are named
    /// after the program in front, which must be the game and not the overlay,
    /// and after them the user wants the game back.
    fn closes(self) -> bool {
        matches!(self, Pick::Hotkey(1 | 2 | 3 | 5 | 6 | crate::background::CHOOSE) | Pick::Open(_) | Pick::Close)
    }
}

/// The settings the overlay can turn on and off, as the window has them, and
/// what was flipped in the overlay for the window to carry out.
#[derive(Default)]
pub struct Switches {
    pub replay: bool,
    pub mic: bool,
    /// The output window is on.
    pub stage: bool,
    /// What it shows: what is recorded, or listed programs and the picks.
    pub stage_picks: bool,
    pub flipped: Vec<&'static str>,
    /// What was picked for the output window (by a hotkey, the overlay or the
    /// switcher), for the window to carry out: it may first have to turn the
    /// output window on, or to listed programs.
    pub picked: Vec<crate::switcher::Picked>,
    /// Programs muted or heard again for the stream, in the switcher.
    pub muted: Vec<String>,
}

impl Switches {
    pub fn follow(&mut self, state: &crate::state::State) {
        self.replay = state.get("replay.on") == 1;
        self.mic = state.get("audio.mic") == 1;
        self.stage = state.get("stage.on") == 1;
        self.stage_picks = state.get("stage.show") == 1;
    }
}

/// The view, from the engine and what the window shares with the background
/// thread. `current` is what the output window shows as last asked for by a
/// hotkey, the overlay or the switcher: the engine does not report it.
pub fn view(snap: &Snapshot, shared: &crate::background::Shared, current: Option<Choice>) -> View {
    let switches = shared.switches.lock().unwrap();
    let kept = snap.replay.map(|(kept, _)| kept.as_secs());
    View {
        recording: snap.recording.map(|time| time.as_secs()),
        paused: snap.paused,
        live: snap.streaming.filter(|_| snap.stream_live).map(|time| time.as_secs()),
        replay: switches.replay,
        kept,
        clip: shared.clip.load(Relaxed).min(kept.unwrap_or(0)),
        mic: switches.mic,
        stage: switches.stage,
        programs: shared.stage_programs.lock().unwrap().clone(),
        current,
        switch_keys: crate::background::switch_text(shared),
        keys: shared.keys.lock().unwrap().iter().map(|(text, _)| text.clone()).collect(),
        problem: snap.problem.clone(),
        source: snap.source.split(" · ").next().unwrap_or_default().to_owned(),
        encoding: if snap.output.0 == 0 { String::new() } else { format!("{}×{} · {} fps · {}", snap.output.0, snap.output.1, snap.fps, crate::studio::encoder(&snap.encoder)) },
        length: shared.replay_length.load(Relaxed),
    }
}

/// Where the overlay's parts are on a display this large, in points.
pub struct Layout {
    /// The line across the top.
    pub bar: Rect,
    /// Its small tiles at the right: the microphone, a bookmark, the library, the settings.
    pub smalls: [Rect; 4],
    /// The big tiles: instant replay, record, screenshot, Discord output.
    pub tiles: [Rect; 4],
}

pub fn layout(full: Rect) -> Layout {
    let bar = Rect::from_min_max(full.min, pos2(full.right(), full.top() + 84.0));
    let (small, sgap) = (60.0, 8.0);
    let sx = full.right() - 32.0 - 4.0 * small - 3.0 * sgap;
    let smalls = [0, 1, 2, 3].map(|i| Rect::from_min_size(pos2(sx + i as f32 * (small + sgap), bar.center().y - small / 2.0), vec2(small, small)));
    let (tw, th, gap) = (268.0, 240.0, 18.0);
    let left = full.center().x - (4.0 * tw + 3.0 * gap) / 2.0;
    let tiles = [0, 1, 2, 3].map(|i| Rect::from_min_size(pos2(left + i as f32 * (tw + gap), bar.bottom() + 56.0), vec2(tw, th)));
    Layout { bar, smalls, tiles }
}

/// A row of a big tile's menu.
enum Row {
    /// An action: its icon, words and hotkey, what it asks for, whether it can
    /// be done now, and whether it is the one on show.
    Act(&'static str, String, String, Pick, bool, bool),
    /// A setting turned on or off.
    Switch(&'static str, String, Pick, bool),
    Line,
}

/// The rows of the menu under big tile `tile`.
fn rows(view: &View, tile: usize) -> Vec<Row> {
    let key = |number: usize| view.keys.get(number - 1).cloned().unwrap_or_default();
    let running = view.recording.is_some() || view.kept.is_some();
    match tile {
        0 => vec![
            Row::Act(w_ico::SAVE, format!("Save the last {}", mmss(view.clip.max(1) as u32)), key(1), Pick::Hotkey(1), view.kept.is_some(), false),
            Row::Act(w_ico::FLAG, "Bookmark this moment".into(), key(6), Pick::Hotkey(6), running, false),
            Row::Line,
            Row::Switch(w_ico::POWER, "Instant replay".into(), Pick::Flip("replay.on"), view.replay),
        ],
        1 => vec![
            Row::Act(if view.recording.is_some() { w_ico::STOP } else { w_ico::VIDEO }, if view.recording.is_some() { "Stop recording" } else { "Start recording" }.into(), key(2), Pick::Hotkey(2), true, false),
            Row::Act(if view.paused { w_ico::PLAY } else { w_ico::PAUSE }, if view.paused { "Go on recording" } else { "Pause the recording" }.into(), key(4), Pick::Hotkey(4), view.recording.is_some(), false),
            Row::Act(w_ico::FLAG, "Bookmark this moment".into(), key(6), Pick::Hotkey(6), running, false),
        ],
        2 => vec![
            Row::Act(w_ico::MONITOR, "The whole display".into(), key(3), Pick::Hotkey(3), true, false),
            Row::Act(w_ico::WINDOW, "The window in front".into(), key(5), Pick::Hotkey(5), true, false),
        ],
        _ => {
            let mut out = vec![Row::Switch(w_ico::POWER, "Output window".into(), Pick::Flip("stage.on"), view.stage), Row::Line];
            for (slot, name) in view.programs.iter().enumerate().filter(|(_, name)| !name.is_empty()) {
                let on_show = view.current == Some(Choice::Show(StagePick::One(StageSource::Program(name.clone()))));
                out.push(Row::Act(w_ico::GAME, crate::switcher::named(name), key(7 + slot), Pick::Hotkey(7 + slot), true, on_show));
            }
            out.push(Row::Act(w_ico::WINDOW, "Follow me: the listed program you are in".into(), key(11), Pick::Hotkey(11), true, view.current == Some(Choice::Show(StagePick::Front))));
            out.push(Row::Act(w_ico::TILES, "Choose what Discord sees".into(), view.switch_keys.clone(), Pick::Hotkey(crate::background::CHOOSE), true, false));
            out
        }
    }
}

/// How tall a menu row is, and a line between groups.
pub const ROW_H: f32 = 44.0;
const LINE_H: f32 = 12.0;

/// The menu under `tile` with these rows (true for a line): its rect, and each row's.
pub fn menu_rects(tile: Rect, kinds: &[bool]) -> (Rect, Vec<Rect>) {
    let height: f32 = kinds.iter().map(|&line| if line { LINE_H } else { ROW_H }).sum::<f32>() + 20.0;
    let m = Rect::from_min_size(pos2(tile.left(), tile.bottom() + 14.0), vec2(380.0, height));
    let mut y = m.top() + 10.0;
    let rows = kinds
        .iter()
        .map(|&line| {
            let h = if line { LINE_H } else { ROW_H };
            let r = Rect::from_min_size(pos2(m.left() + 8.0, y), vec2(m.width() - 16.0, h));
            y += h;
            r
        })
        .collect();
    (m, rows)
}

/// The menu's rows for tile `tile`, as `menu_rects` takes them: true for a line.
#[cfg_attr(not(test), allow(dead_code))]
pub fn menu_kinds(view: &View, tile: usize) -> Vec<bool> {
    rows(view, tile).iter().map(|row| matches!(row, Row::Line)).collect()
}

/// A dark glass pane over the game: a grey step lighter at the top, a hairline
/// edge, white when it is the one open or pointed at.
fn glass(p: &egui::Painter, r: Rect, rad: f32, hot: bool) {
    glow(p, r, rad, al(Color32::BLACK, 0.55), 30);
    rrect(p, r, rad, if hot { Color32::from_rgba_unmultiplied(32, 32, 35, 246) } else { Color32::from_rgba_unmultiplied(22, 22, 24, 235) });
    p.line_segment([r.left_top() + vec2(rad, 1.0), r.right_top() + vec2(-rad, 1.0)], Stroke::new(1.0, al(Color32::WHITE, if hot { 0.16 } else { 0.08 })));
    edge(p, r, rad, if hot { al(LIT, 0.9) } else { al(Color32::WHITE, 0.1) }, if hot { 1.5 } else { 1.0 });
}

/// A round well with an icon in it: the face of a big tile.
fn medallion(p: &egui::Painter, c: Pos2, rad: f32, g: &str, lit: bool) {
    p.circle_filled(c, rad, if lit { al(Color32::WHITE, 0.1) } else { al(Color32::WHITE, 0.05) });
    p.circle_stroke(c, rad, Stroke::new(1.0, al(Color32::WHITE, if lit { 0.32 } else { 0.14 })));
    glyph(p, c, Align2::CENTER_CENTER, g, rad * 0.78, if lit { LIT } else { SOFT });
}

/// A ring round a face, filled `frac` of the way round from the top.
fn ring(p: &egui::Painter, c: Pos2, rad: f32, frac: f32, colour: Color32, width: f32) {
    if frac <= 0.0 {
        return;
    }
    let arc: Vec<Pos2> = (0..=64).map(|k| c + Vec2::angled(-TAU / 4.0 + TAU * frac.min(1.0) * k as f32 / 64.0) * rad).collect();
    p.add(Shape::line(arc, Stroke::new(width, colour)));
}

/// A state word in small capitals at a tile's top left, with a dot: white for on,
/// red for a recording.
fn state_mark(p: &egui::Painter, at: Pos2, word: &str, c: Color32) {
    dot(p, pos2(at.x + 4.0, at.y), 3.5, c);
    caps(p, pos2(at.x + 14.0, at.y), Align2::LEFT_CENTER, word, 10.5, if c == RED { TXT } else { c });
}

/// The overlay for one pass, over a display `content_rect` points large, and what was clicked.
pub fn draw(root: &mut Ui, view: &View) -> Option<Pick> {
    let full = root.ctx().content_rect();
    let ui = &mut root.new_child(UiBuilder::new().max_rect(full));
    ui.set_clip_rect(full);
    let l = layout(full);
    let key = |number: usize| view.keys.get(number - 1).map_or("", String::as_str);
    let menu_id = Id::NULL.with("overlay-menu");
    let mut menu: Option<usize> = ui.data(|data| data.get_temp::<Option<usize>>(menu_id)).flatten();
    let mut pick = None;
    // Under everything: the dim. A click on it puts the overlay away, or an open menu first.
    let dim = ui.interact(full, Id::NULL.with("overlay-dim"), Sense::click());
    let p = ui.painter().clone();

    // The line across the top: the name, what is captured, what is running, the small tiles.
    vquad(&p, l.bar, al(Color32::BLACK, 0.55), al(Color32::BLACK, 0.3));
    p.hline(l.bar.x_range(), l.bar.bottom() - 0.5, Stroke::new(1.0, al(Color32::WHITE, 0.14)));
    let ty = l.bar.center().y;
    crate::wall::logo(ui, pos2(l.bar.left() + 52.0, ty), 32.0);
    put(&p, pos2(l.bar.left() + 78.0, ty - 8.0), Align2::LEFT_CENTER, crate::wall::galley(&p, "KALEIDO", bold(14.0), TXT, 2.8, Default::default()));
    let about = match &view.problem {
        Some(problem) => problem.clone(),
        None => [view.source.as_str(), view.encoding.as_str()].iter().filter(|part| !part.is_empty()).copied().collect::<Vec<_>>().join(" · "),
    };
    let about_r = text(&p, pos2(l.bar.left() + 79.0, ty + 10.0), Align2::LEFT_CENTER, &crate::wall::elide(&p, &about, f(12.5), 420.0), f(12.5), W_DIM);
    // What is running, as pills, between the name and the small tiles.
    let mut running: Vec<(Color32, &str, String)> = Vec::new();
    if let Some(time) = view.recording {
        running.push((if view.paused { W_DIM } else { RED }, if view.paused { "Paused" } else { "Rec" }, mmss(time as u32)));
    }
    if let Some(time) = view.live {
        running.push((RED, "Live", mmss(time as u32)));
    }
    if let Some(kept) = view.kept {
        running.push((LIT, "Replay", mmss(kept as u32)));
    }
    let widths: Vec<f32> = running.iter().map(|(_, word, time)| crate::wall::caps_w(&p, word, 11.0) + num_w(&p, time, 17.0, 600.0) + 48.0).collect();
    let total = widths.iter().sum::<f32>() + 8.0 * widths.len().saturating_sub(1) as f32;
    let mut x = (full.center().x - total / 2.0).max(about_r.right().max(l.bar.left() + 260.0) + 24.0);
    if x + total < l.smalls[0].left() - 24.0 {
        for ((colour, word, time), w) in running.iter().zip(widths) {
            let pill = Rect::from_min_size(pos2(x, ty - 15.0), vec2(w, 30.0));
            rrect(&p, pill, 15.0, al(Color32::BLACK, 0.6));
            edge(&p, pill, 15.0, al(Color32::WHITE, 0.14), 1.0);
            dot(&p, pos2(pill.left() + 17.0, ty), 4.5, *colour);
            let k = caps(&p, pos2(pill.left() + 30.0, ty), Align2::LEFT_CENTER, word, 11.0, W_DIM);
            num(&p, pos2(k.right() + 8.0, ty + 1.0), Align2::LEFT_CENTER, time, 17.0, TXT, 600.0);
            x = pill.right() + 8.0;
        }
    }
    let can_mark = view.recording.is_some() || view.kept.is_some();
    let smalls: [(&str, &str, bool, Option<Pick>); 4] = [
        (w_ico::MIC, "Mic", view.mic, Some(Pick::Flip("audio.mic"))),
        (w_ico::FLAG, "Bookmark", false, can_mark.then_some(Pick::Hotkey(6))),
        (w_ico::PHOTO, "Gallery", false, Some(Pick::Open(1))),
        (w_ico::SETTINGS, "Settings", false, Some(Pick::Open(2))),
    ];
    for (r, (g, name, lit, does)) in l.smalls.iter().zip(smalls) {
        let resp = ui.interact(*r, Id::NULL.with(("overlay-small", name)), Sense::click());
        let hot = resp.hovered() && does.is_some();
        glass(&p, *r, 10.0, hot);
        let colour = if does.is_none() { FNT } else if lit { LIT } else { SOFT };
        glyph(&p, pos2(r.center().x, r.top() + 23.0), Align2::CENTER_CENTER, g, 16.0, colour);
        text(&p, pos2(r.center().x, r.bottom() - 13.0), Align2::CENTER_CENTER, name, sb(10.5), if does.is_none() { FNT } else if lit || hot { TXT } else { W_DIM });
        if lit {
            dot(&p, pos2(r.right() - 9.0, r.top() + 9.0), 3.0, LIT);
        }
        if resp.clicked() {
            pick = does.or(pick);
        }
    }

    // The row of big tiles; a click opens a tile's menu under it.
    let face = |r: Rect| pos2(r.center().x, r.top() + 98.0);
    let label = |r: Rect, name: &str, note: &str| {
        text(&p, pos2(r.center().x, r.bottom() - 52.0), Align2::CENTER_CENTER, name, bold(19.0), TXT);
        text(&p, pos2(r.center().x, r.bottom() - 27.0), Align2::CENTER_CENTER, note, f(13.0), W_DIM);
    };
    for (i, r) in l.tiles.iter().enumerate() {
        let resp = ui.interact(*r, Id::NULL.with(("overlay-tile", i)), Sense::click());
        if resp.clicked() {
            menu = if menu == Some(i) { None } else { Some(i) };
        }
        glass(&p, *r, 16.0, menu == Some(i) || resp.hovered());
        let corner = pos2(r.left() + 20.0, r.top() + 24.0);
        let key_at = pos2(r.right() - 18.0, r.top() + 24.0);
        match i {
            0 => {
                if view.replay {
                    state_mark(&p, corner, "On", LIT);
                }
                keys(&p, key_at, Align2::RIGHT_CENTER, key(1), 10.0, false);
                medallion(&p, face(*r), 46.0, w_ico::REPLAY, view.replay);
                ring(&p, face(*r), 54.0, view.kept.unwrap_or(0) as f32 / view.length.max(1) as f32, al(LIT, 0.85), 2.0);
                let note = match (view.replay, view.kept) {
                    (true, Some(kept)) => format!("{} kept · in memory or on disk", mmss(kept as u32)),
                    (true, None) => "Starting".to_owned(),
                    (false, _) => "Off".to_owned(),
                };
                label(*r, "Instant Replay", &note);
            }
            1 => {
                if view.recording.is_some() {
                    state_mark(&p, corner, if view.paused { "Paused" } else { "Rec" }, if view.paused { W_DIM } else { RED });
                }
                keys(&p, key_at, Align2::RIGHT_CENTER, key(2), 10.0, false);
                let c = face(*r);
                p.circle_filled(c, 46.0, al(Color32::WHITE, 0.06));
                p.circle_stroke(c, 54.0, Stroke::new(2.0, al(Color32::WHITE, 0.1)));
                match view.recording {
                    Some(time) => {
                        ring(&p, c, 54.0, (time % 60) as f32 / 60.0, RED, 2.5);
                        rrect(&p, Rect::from_center_size(c, vec2(26.0, 26.0)), 5.0, if view.paused { W_DIM } else { RED });
                    }
                    None => dot(&p, c, 16.0, SOFT),
                }
                text(&p, pos2(r.center().x, r.bottom() - 52.0), Align2::CENTER_CENTER, "Record", bold(19.0), TXT);
                let (time, note) = match view.recording {
                    Some(time) => (mmss(time as u32), format!("  ·  pause {}", key(4))),
                    None => (String::new(), "Start a recording".to_owned()),
                };
                let w = if time.is_empty() { 0.0 } else { num_w(&p, &time, 15.0, 600.0) } + wid(&p, &note, f(13.0));
                let mut x = r.center().x - w / 2.0;
                if !time.is_empty() {
                    x = num(&p, pos2(x, r.bottom() - 26.0), Align2::LEFT_CENTER, &time, 15.0, TXT, 600.0).right();
                }
                text(&p, pos2(x, r.bottom() - 27.0), Align2::LEFT_CENTER, &note, f(13.0), W_DIM);
            }
            2 => {
                keys(&p, key_at, Align2::RIGHT_CENTER, key(3), 10.0, false);
                medallion(&p, face(*r), 46.0, w_ico::CAMERA, false);
                label(*r, "Screenshot", &format!("Window {}", key(5)));
            }
            _ => {
                if view.stage {
                    state_mark(&p, corner, "On", LIT);
                }
                let switch = view.switch_keys.split(" / ").next().unwrap_or_default();
                keys(&p, key_at, Align2::RIGHT_CENTER, switch, 10.0, false);
                medallion(&p, face(*r), 46.0, w_ico::SHARE, view.stage);
                if view.stage {
                    let air = Rect::from_center_size(face(*r) + vec2(0.0, 60.0), vec2(52.0, 18.0));
                    rrect(&p, air, 9.0, LIT);
                    caps(&p, air.center(), Align2::CENTER_CENTER, "On air", 8.5, INK);
                }
                let shows = match &view.current {
                    None => "Off".to_owned(),
                    Some(Choice::Recorded) => "Same as recording".to_owned(),
                    Some(Choice::Show(StagePick::Front)) => "Follow me".to_owned(),
                    Some(Choice::Show(StagePick::One(StageSource::Program(name)))) => crate::switcher::named(name),
                    Some(Choice::Show(_)) => "Your pick".to_owned(),
                    Some(Choice::Follow(_)) => "Following your windows".to_owned(),
                };
                label(*r, "Discord output", &shows);
            }
        }
    }

    // The open tile's menu, dropped under it.
    let mut in_menu = false;
    if let Some(i) = menu {
        let r = l.tiles[i];
        let list = rows(view, i);
        let kinds: Vec<bool> = list.iter().map(|row| matches!(row, Row::Line)).collect();
        let (m, places) = menu_rects(r, &kinds);
        in_menu = ui.rect_contains_pointer(m);
        // The menu takes the clicks between its rows, so they do not reach the dim.
        ui.interact(m, Id::NULL.with("overlay-menu-back"), Sense::click());
        glow(&p, m, 14.0, al(Color32::BLACK, 0.85), 40);
        rrect(&p, m, 14.0, Color32::from_rgba_unmultiplied(30, 30, 32, 250));
        edge(&p, m, 14.0, al(Color32::WHITE, 0.14), 1.0);
        let nx = r.center().x;
        p.add(Shape::convex_polygon(vec![pos2(nx - 9.0, m.top() + 0.5), pos2(nx, m.top() - 8.0), pos2(nx + 9.0, m.top() + 0.5)], Color32::from_rgb(30, 30, 32), Stroke::NONE));
        p.add(Shape::line(vec![pos2(nx - 9.0, m.top()), pos2(nx, m.top() - 8.5), pos2(nx + 9.0, m.top())], Stroke::new(1.0, al(Color32::WHITE, 0.14))));
        for (k, (row, at)) in list.iter().zip(places).enumerate() {
            let (g, words, keys_text, does, enabled, marked, switch) = match row {
                Row::Line => {
                    p.hline((at.left() + 12.0)..=(at.right() - 12.0), at.center().y, Stroke::new(1.0, al(Color32::WHITE, 0.08)));
                    continue;
                }
                Row::Act(g, words, keys_text, does, enabled, marked) => (*g, words.as_str(), keys_text.as_str(), *does, *enabled, *marked, None),
                Row::Switch(g, words, does, on) => (*g, words.as_str(), "", *does, true, false, Some(*on)),
            };
            let resp = ui.interact(at, Id::NULL.with(("overlay-row", i, k)), Sense::click());
            let hot = resp.hovered() && enabled;
            if hot || marked {
                rrect(&p, at, 6.0, al(Color32::WHITE, if hot { 0.09 } else { 0.05 }));
            }
            let colour = if enabled { TXT } else { FNT };
            glyph(&p, pos2(at.left() + 22.0, at.center().y), Align2::CENTER_CENTER, g, 14.0, if !enabled { FNT } else if hot { LIT } else { SOFT });
            text(&p, pos2(at.left() + 44.0, at.center().y), Align2::LEFT_CENTER, words, sb(14.0), colour);
            match switch {
                Some(on) => {
                    let t = Rect::from_center_size(pos2(at.right() - 32.0, at.center().y), vec2(38.0, 20.0));
                    rrect(&p, t, 10.0, if on { LIT } else { CHIP });
                    dot(&p, pos2(if on { t.right() - 10.0 } else { t.left() + 10.0 }, t.center().y), if on { 7.0 } else { 6.0 }, if on { INK } else { FNT });
                }
                None if !keys_text.is_empty() => drop(keys(&p, pos2(at.right() - 12.0, at.center().y), Align2::RIGHT_CENTER, keys_text, 10.5, false)),
                None => {}
            }
            if resp.clicked() && enabled {
                pick = Some(does);
                // A switch stays in its menu; anything else is done and the menu shuts.
                if switch.is_none() {
                    menu = None;
                }
            }
        }
    }

    // How to leave, along the bottom.
    let hy = full.bottom() - 30.0;
    let parts: [(&str, &str); 3] = [("Esc", "back to the game"), (key(12), "open and close"), ("", "never in the recording")];
    let ws: Vec<f32> = parts.iter().map(|(k, w)| (if k.is_empty() { 0.0 } else { keys_w(&p, k, 10.0) + 8.0 }) + wid(&p, w, f(12.5))).collect();
    let mut x = full.center().x - (ws.iter().sum::<f32>() + 28.0 * 2.0) / 2.0;
    for (i, (k, w)) in parts.iter().enumerate() {
        if !k.is_empty() {
            x = keys(&p, pos2(x, hy), Align2::LEFT_CENTER, k, 10.0, false).right() + 8.0;
        }
        x = text(&p, pos2(x, hy), Align2::LEFT_CENTER, w, f(12.5), if i == 2 { FNT } else { W_DIM }).right() + 28.0;
    }

    if dim.clicked() && !in_menu {
        match menu {
            Some(_) => menu = None,
            None => pick = Some(Pick::Close),
        }
    }
    ui.data_mut(|data| data.insert_temp(menu_id, menu));
    pick
}

// ---- The dim -----------------------------------------------------------------------------
//
// The dim covers the whole display but never changes while the overlay is open, so it
// is not painted as triangles each pass (the CPU raster walks every pixel of every
// triangle: a full display of them is far too slow to follow the pointer). It is
// worked out once per display, pixel by pixel, and laid under what egui painted:
// one cheap blend a pixel.

thread_local! {
    /// The last dim worked out: for which size and scale, and its pixels.
    static BACKDROP: RefCell<Option<((usize, usize, u32), Vec<Color32>)>> = const { RefCell::new(None) };
}

/// Lays the dim under `pixels`, premultiplied, wherever they are not opaque: the
/// game darkened most at the edges, least in the middle.
fn under(pixels: &mut [Color32], width: usize, height: usize, pixels_per_point: f32) {
    let key = (width, height, pixels_per_point.to_bits());
    BACKDROP.with_borrow_mut(|kept| {
        if kept.as_ref().is_none_or(|(k, _)| *k != key) {
            // A 4 × 4 ordered dither, so the gradient does not band.
            const BAYER: [f32; 16] = [0.0, 8.0, 2.0, 10.0, 12.0, 4.0, 14.0, 6.0, 3.0, 11.0, 1.0, 9.0, 15.0, 7.0, 13.0, 5.0];
            let (cx, cy) = (width as f32 / 2.0, height as f32 * 0.45);
            let mut out = Vec::with_capacity(width * height);
            for y in 0..height {
                for x in 0..width {
                    let reach = ((x as f32 - cx) / cx).hypot((y as f32 - cy) / (height as f32 * 0.6));
                    let t = ((reach - 0.3) / 0.9).clamp(0.0, 1.0);
                    let alpha = 0.62 + 0.26 * t * t * (3.0 - 2.0 * t);
                    let a = (alpha * 255.0 + BAYER[(y % 4) * 4 + x % 4] / 16.0).floor().clamp(0.0, 255.0) as u8;
                    out.push(Color32::from_rgba_premultiplied(0, 0, 0, a));
                }
            }
            *kept = Some((key, out));
        }
        let Some((_, dim)) = kept.as_ref() else { return };
        for (px, d) in pixels.iter_mut().zip(dim) {
            let a = px.a() as u32;
            if a == 255 {
                continue;
            }
            if a == 0 {
                *px = *d;
                continue;
            }
            let keep = 255 - a;
            let mix = |p: u8, d: u8| (p as u32 + (d as u32 * keep + 127) / 255).min(255) as u8;
            *px = Color32::from_rgba_premultiplied(mix(px.r(), d.r()), mix(px.g(), d.g()), mix(px.b(), d.b()), mix(px.a(), d.a()));
        }
    });
}

/// Runs egui for a panel on its own and paints the result on the CPU. The
/// overlay and the output window's switcher each have one.
pub struct Painter {
    ctx: Context,
    textures: raster::Textures,
    started: Instant,
    fonts: bool,
    /// For tests: the clock stands still, so that a click is a click however
    /// long painting takes on a busy PC (egui wants press and release within
    /// 0.8 s of each other).
    #[cfg(test)]
    pub still: bool,
}

/// One painted panel: premultiplied pixels, row by row.
pub struct Painted<P = Pick> {
    pub width: usize,
    pub height: usize,
    pub pixels: Vec<Color32>,
    pub pick: Option<P>,
    /// egui wants another pass soon, for an animation.
    pub again: bool,
}

impl Painter {
    pub fn new() -> Self {
        Self { ctx: Context::default(), textures: raster::Textures::default(), started: Instant::now(), fonts: false, #[cfg(test)] still: false }
    }

    /// Seconds since the painter was made, as egui's clock.
    fn now(&self) -> f64 {
        #[cfg(test)]
        if self.still {
            return 0.0;
        }
        self.started.elapsed().as_secs_f64()
    }

    /// The panel's egui, for pictures of its own (`Context::load_texture`).
    pub fn ctx(&self) -> &Context {
        &self.ctx
    }

    fn pass<P>(&mut self, size: Vec2, events: Vec<egui::Event>, pixels_per_point: f32, mut draw: Option<&mut dyn FnMut(&mut Ui) -> Option<P>>) -> (FullOutput, Option<P>) {
        let mut input = RawInput { screen_rect: Some(Rect::from_min_size(Pos2::ZERO, size)), time: Some(self.now()), focused: true, events, ..Default::default() };
        if let Some(root) = input.viewports.get_mut(&ViewportId::ROOT) {
            root.native_pixels_per_point = Some(pixels_per_point);
        }
        let mut pick = None;
        let mut output = self.ctx.run_ui(input, |ui| {
            if let Some(draw) = draw.as_mut() {
                pick = draw(ui);
            }
        });
        // Every pass's pictures must be taken in, the font atlas's above all.
        self.textures.set(&mut output.textures_delta);
        (output, pick)
    }

    /// The overlay drawn from `view` over a display `size` points large, with
    /// these pointer events, at this many pixels to a point, the dim under it.
    pub fn paint(&mut self, view: &View, size: Vec2, events: Vec<egui::Event>, pixels_per_point: f32) -> Painted {
        let mut frame = self.paint_panel(view, size, events, pixels_per_point);
        under(&mut frame.pixels, frame.width, frame.height, pixels_per_point);
        frame
    }

    /// The same without the dim: what egui painted alone.
    pub fn paint_panel(&mut self, view: &View, size: Vec2, events: Vec<egui::Event>, pixels_per_point: f32) -> Painted {
        self.paint_with(size, events, pixels_per_point, &mut |ui| draw(ui, view))
    }

    /// A panel `size` points large, drawn by `draw`, which returns what was clicked.
    pub fn paint_with<P>(&mut self, size: Vec2, events: Vec<egui::Event>, pixels_per_point: f32, draw: &mut dyn FnMut(&mut Ui) -> Option<P>) -> Painted<P> {
        // Text in a font family not yet installed panics: the first pass only installs them.
        if !self.fonts {
            install(&self.ctx);
            let (mut output, _) = self.pass::<P>(size, Vec::new(), pixels_per_point, None);
            output.shapes.clear();
            self.textures.free(&mut output.textures_delta);
            self.fonts = true;
        }
        let (mut output, pick) = self.pass(size, events, pixels_per_point, Some(draw));
        let primitives = self.ctx.tessellate(output.shapes, output.pixels_per_point);
        let (width, height) = ((size.x * output.pixels_per_point).round() as usize, (size.y * output.pixels_per_point).round() as usize);
        let pixels = raster::paint(&self.textures, &primitives, output.pixels_per_point, width, height);
        self.textures.free(&mut output.textures_delta);
        let again = output.viewport_output.get(&ViewportId::ROOT).is_some_and(|root| root.repaint_delay.is_zero());
        Painted { width, height, pixels, pick, again }
    }
}

thread_local! {
    /// What the overlay's window was told, for `Overlay::step` to take in.
    static INPUT: RefCell<Vec<Input>> = const { RefCell::new(Vec::new()) };
}

/// Mouse and keyboard, as the overlay's window hears them: in its pixels.
enum Input {
    Move(i32, i32),
    Button(i32, i32, bool),
    Gone,
    Escape,
    /// Another window was clicked or brought up.
    Away,
}

/// Windows' "the pointer has left", which the windows crate keeps with the common controls.
const WM_MOUSELEAVE: u32 = 0x02A3;

unsafe extern "system" fn handle(window: HWND, message: u32, wparam: WPARAM, lparam: LPARAM) -> LRESULT {
    // The pointer's place is two signed 16-bit numbers.
    let (x, y) = ((lparam.0 & 0xFFFF) as u16 as i16 as i32, ((lparam.0 >> 16) & 0xFFFF) as u16 as i16 as i32);
    let input = match message {
        WM_MOUSEMOVE => {
            // Asks for word when the pointer leaves, so nothing stays lit.
            let mut leave = TRACKMOUSEEVENT { cbSize: size_of::<TRACKMOUSEEVENT>() as u32, dwFlags: TME_LEAVE, hwndTrack: window, dwHoverTime: 0 };
            let _ = unsafe { TrackMouseEvent(&mut leave) };
            Some(Input::Move(x, y))
        }
        WM_LBUTTONDOWN => Some(Input::Button(x, y, true)),
        WM_LBUTTONUP => Some(Input::Button(x, y, false)),
        WM_MOUSELEAVE => Some(Input::Gone),
        WM_KEYDOWN if wparam.0 == VK_ESCAPE.0 as usize => Some(Input::Escape),
        WM_ACTIVATE if wparam.0 & 0xFFFF == WA_INACTIVE as usize => Some(Input::Away),
        _ => None,
    };
    if let Some(input) = input {
        INPUT.with_borrow_mut(|queue| queue.push(input));
    }
    unsafe { DefWindowProcW(window, message, wparam, lparam) }
}

/// Where the open panel is on screen, and its display's pixels to a point.
struct Place {
    x: i32,
    y: i32,
    scale: f32,
    /// Take the keyboard when it shows. Tests do not, so nothing of theirs reaches the user.
    focus: bool,
}

/// The overlay's window and what it shows. The thread that makes it must hand
/// out its window messages and call `step` often.
pub struct Overlay {
    window: HWND,
    painter: Painter,
    place: Option<Place>,
    /// The display it covers, in points.
    size: Vec2,
    /// The window in front before the overlay opened: it gets the keyboard back.
    before: HWND,
    /// The view last painted; a change paints the panel again.
    drawn: Option<View>,
    again: bool,
    shown: bool,
}

impl Overlay {
    /// Makes the overlay, hidden. `None` on a Windows that cannot keep a window
    /// out of what is captured (before Windows 10 version 2004): an overlay
    /// that ends up in the recording is worse than none.
    pub fn new() -> Option<Self> {
        unsafe {
            let cursor = LoadCursorW(None, IDC_ARROW).unwrap_or_default();
            RegisterClassW(&WNDCLASSW { lpfnWndProc: Some(handle), lpszClassName: w!("KaleidoOverlay"), hCursor: cursor, ..Default::default() });
            // Layered for its see-through corners; a tool window, so it is not on the taskbar.
            let style = WS_EX_LAYERED | WS_EX_TOPMOST | WS_EX_TOOLWINDOW;
            // Windows 10 refuses the affinity for a layered window with nothing in it
            // yet (ERROR_NOT_ENOUGH_MEMORY), so it is made layered after.
            let window = CreateWindowExW(style & !WS_EX_LAYERED, w!("KaleidoOverlay"), w!("Kaleido overlay"), WS_POPUP, -32000, -32000, 1, 1, None, None, None, None).ok()?;
            let kept_out = SetWindowDisplayAffinity(window, WDA_EXCLUDEFROMCAPTURE);
            SetWindowLongW(window, GWL_EXSTYLE, style.0 as i32);
            if kept_out.is_err() {
                let _ = DestroyWindow(window);
                return None;
            }
            Some(Self { window, painter: Painter::new(), place: None, size: LEAST, before: HWND::default(), drawn: None, again: false, shown: false })
        }
    }

    pub fn is_open(&self) -> bool {
        self.place.is_some()
    }

    /// Opens the overlay in the middle of the display in front, or puts it
    /// away. An error says why it cannot open.
    pub fn toggle(&mut self) -> Result<(), String> {
        if self.is_open() {
            self.close(true);
            return Ok(());
        }
        unsafe {
            if matches!(SHQueryUserNotificationState(), Ok(state) if state == QUNS_RUNNING_D3D_FULL_SCREEN) {
                return Err("The overlay cannot show over a game in exclusive fullscreen. Set the game to borderless or windowed fullscreen".into());
            }
            let front = GetForegroundWindow();
            let display = MonitorFromWindow(front, MONITOR_DEFAULTTOPRIMARY);
            let mut info = MONITORINFO { cbSize: size_of::<MONITORINFO>() as u32, ..Default::default() };
            let _ = GetMonitorInfoW(display, &mut info);
            let (mut dpi, mut unused) = (96, 96);
            let _ = GetDpiForMonitor(display, MDT_EFFECTIVE_DPI, &mut dpi, &mut unused);
            self.open_on(info.rcMonitor, dpi as f32 / 96.0, true);
            self.before = front;
        }
        Ok(())
    }

    /// Opens the overlay over all of `area`, a display's rectangle.
    fn open_on(&mut self, area: RECT, scale: f32, focus: bool) {
        let pixels = vec2((area.right - area.left) as f32, (area.bottom - area.top) as f32);
        // A display with too little room at its own scale is drawn smaller.
        let fits = (pixels.x / scale / LEAST.x).min(pixels.y / scale / LEAST.y).min(1.0);
        let scale = (scale * fits).max(0.5);
        self.size = pixels / scale;
        INPUT.with_borrow_mut(Vec::clear);
        self.place = Some(Place { x: area.left, y: area.top, scale, focus });
        (self.drawn, self.shown, self.before) = (None, false, HWND::default());
        // Each opening starts with every menu shut.
        self.painter.ctx.data_mut(|data| data.remove::<Option<usize>>(Id::NULL.with("overlay-menu")));
    }

    /// Hides the panel. `give_back` returns the keyboard to the window that
    /// had it, unless the user has gone to another one meanwhile.
    fn close(&mut self, give_back: bool) {
        unsafe {
            if give_back && GetForegroundWindow() == self.window && !self.before.is_invalid() {
                let _ = SetForegroundWindow(self.before);
            }
            let _ = ShowWindow(self.window, SW_HIDE);
        }
        self.place = None;
        self.shown = false;
    }

    /// Takes in what the window heard, paints the panel again if anything
    /// changed, and returns what was clicked. A pick that makes a file puts
    /// the overlay away first.
    pub fn step(&mut self, view: &View) -> Option<Pick> {
        let place = self.place.as_ref()?;
        let point = |x: i32, y: i32| pos2(x as f32 / place.scale, y as f32 / place.scale);
        let (mut events, mut leave) = (Vec::new(), None);
        for input in INPUT.take() {
            match input {
                Input::Move(x, y) => events.push(egui::Event::PointerMoved(point(x, y))),
                Input::Button(x, y, pressed) => {
                    events.push(egui::Event::PointerMoved(point(x, y)));
                    events.push(egui::Event::PointerButton { pos: point(x, y), button: PointerButton::Primary, pressed, modifiers: Modifiers::NONE });
                }
                Input::Gone => events.push(egui::Event::PointerGone),
                Input::Escape => leave = leave.or(Some(true)),
                Input::Away => leave = leave.or(Some(false)),
            }
        }
        if let Some(give_back) = leave {
            self.close(give_back);
            return None;
        }
        if self.shown && events.is_empty() && !self.again && self.drawn.as_ref() == Some(view) {
            return None;
        }
        let (x, y, scale, focus) = (place.x, place.y, place.scale, place.focus);
        let frame = self.painter.paint(view, self.size, events, scale);
        self.again = frame.again;
        self.drawn = Some(view.clone());
        unsafe {
            show(self.window, POINT { x, y }, &frame);
            if !self.shown {
                let quiet = if focus { SET_WINDOW_POS_FLAGS(0) } else { SWP_NOACTIVATE };
                let _ = SetWindowPos(self.window, Some(HWND_TOPMOST), 0, 0, 0, 0, SWP_NOMOVE | SWP_NOSIZE | SWP_SHOWWINDOW | quiet);
                if focus {
                    let _ = SetForegroundWindow(self.window);
                }
                self.shown = true;
            }
        }
        if frame.pick.is_some_and(Pick::closes) {
            self.close(true);
        }
        frame.pick.filter(|pick| *pick != Pick::Close)
    }
}

impl Drop for Overlay {
    fn drop(&mut self) {
        unsafe {
            let _ = DestroyWindow(self.window);
        }
    }
}

/// Puts a painted panel on screen at `at`, with its own see-through pixels.
pub unsafe fn show<P>(window: HWND, at: POINT, frame: &Painted<P>) {
    unsafe {
        let screen = GetDC(None);
        let memory = CreateCompatibleDC(Some(screen));
        let header = BITMAPINFOHEADER {
            biSize: size_of::<BITMAPINFOHEADER>() as u32,
            biWidth: frame.width as i32,
            // Negative: the rows run from the top down.
            biHeight: -(frame.height as i32),
            biPlanes: 1,
            biBitCount: 32,
            biCompression: BI_RGB.0,
            ..Default::default()
        };
        let mut bits = std::ptr::null_mut();
        if let Ok(bitmap) = CreateDIBSection(Some(memory), &BITMAPINFO { bmiHeader: header, ..Default::default() }, DIB_RGB_COLORS, &mut bits, None, 0) {
            // Windows wants blue, green, red, alpha, premultiplied as egui's already are.
            let out = std::slice::from_raw_parts_mut(bits as *mut [u8; 4], frame.pixels.len());
            for (to, from) in out.iter_mut().zip(&frame.pixels) {
                *to = [from.b(), from.g(), from.r(), from.a()];
            }
            let old = SelectObject(memory, bitmap.into());
            let blend = BLENDFUNCTION { BlendOp: AC_SRC_OVER as u8, BlendFlags: 0, SourceConstantAlpha: 255, AlphaFormat: AC_SRC_ALPHA as u8 };
            let size = Extent { cx: frame.width as i32, cy: frame.height as i32 };
            let _ = UpdateLayeredWindow(window, Some(screen), Some(&at), Some(&size), Some(memory), Some(&POINT::default()), COLORREF(0), Some(&blend), ULW_ALPHA);
            SelectObject(memory, old);
            let _ = DeleteObject(bitmap.into());
        }
        let _ = DeleteDC(memory);
        ReleaseDC(None, screen);
    }
}

/// A made-up view with something in every tile, for tests.
#[cfg(test)]
pub fn sample() -> View {
    View {
        recording: Some(72),
        paused: false,
        live: None,
        replay: true,
        kept: Some(120),
        clip: 120,
        mic: true,
        stage: true,
        programs: vec!["discord".into(), "fortnite".into(), "spotify".into(), String::new()],
        current: Some(Choice::Show(StagePick::One(StageSource::Program("fortnite".into())))),
        switch_keys: "Win + Alt + O / P".into(),
        keys: ["Alt + C", "Alt + R", "Alt + S", "Alt + T", "Alt + X", "Alt + B", "Alt + 1", "Alt + 2", "Alt + 3", "Alt + 4", "Alt + 0", "Alt + Z"].map(String::from).to_vec(),
        problem: None,
        source: "Display 1".into(),
        encoding: "2560×1440 · 60 fps · NVENC H.264".into(),
        length: 120,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The overlay as Windows is handed it: the whole display, dimmed; a click
    /// on a big tile opens its menu, a click on a row picks what it stands for,
    /// and a click on the dim shuts an open menu, then the overlay.
    #[test]
    fn the_overlay_dims_the_display_and_its_menus_pick() {
        let mut painter = Painter::new();
        painter.still = true;
        let view = sample();
        let size = vec2(1920.0, 1080.0);
        let frame = painter.paint(&view, size, Vec::new(), 1.0);
        assert_eq!((frame.width, frame.height), (1920, 1080));
        let corner = frame.pixels[1060 * 1920 + 5];
        assert!(corner.a() > 150 && corner.r() < 10, "the game is dimmed: {corner:?}");
        let l = layout(Rect::from_min_size(Pos2::ZERO, size));
        let click = |painter: &mut Painter, at: Pos2| {
            painter.paint(&view, size, vec![egui::Event::PointerMoved(at)], 1.0);
            painter.paint(&view, size, vec![egui::Event::PointerButton { pos: at, button: PointerButton::Primary, pressed: true, modifiers: Modifiers::NONE }], 1.0);
            painter.paint(&view, size, vec![egui::Event::PointerButton { pos: at, button: PointerButton::Primary, pressed: false, modifiers: Modifiers::NONE }], 1.0).pick
        };
        // The screenshot tile opens its menu; its second row shoots the window in front.
        assert_eq!(click(&mut painter, l.tiles[2].center()), None);
        let (_, rows) = menu_rects(l.tiles[2], &menu_kinds(&view, 2));
        assert_eq!(click(&mut painter, rows[1].center()), Some(Pick::Hotkey(5)));
        // The Discord tile's rows: on and off, a line, then the programs set.
        assert_eq!(click(&mut painter, l.tiles[3].center()), None);
        let (_, rows) = menu_rects(l.tiles[3], &menu_kinds(&view, 3));
        assert_eq!(click(&mut painter, rows[0].center()), Some(Pick::Flip("stage.on")));
        assert_eq!(click(&mut painter, rows[3].center()), Some(Pick::Hotkey(8)), "fortnite is program 2");
        // The small tiles; a click on the dim shuts an open menu, then the overlay.
        assert_eq!(click(&mut painter, l.smalls[0].center()), Some(Pick::Flip("audio.mic")));
        assert_eq!(click(&mut painter, l.smalls[3].center()), Some(Pick::Open(2)));
        assert_eq!(click(&mut painter, l.tiles[0].center()), None);
        assert_eq!(click(&mut painter, pos2(100.0, 900.0)), None, "the first click shuts the menu");
        assert_eq!(click(&mut painter, pos2(100.0, 900.0)), Some(Pick::Close));
    }

    /// The window itself, off every display and without taking the keyboard,
    /// so nothing shows while the test runs: kept out of capture, above other
    /// windows, off the taskbar, and a click posted to it picks and closes.
    #[test]
    fn the_overlay_window_is_kept_out_of_capture_and_hears_clicks() {
        let mut overlay = Overlay::new().expect("this Windows can keep a window out of capture");
        let away = RECT { left: -32000, top: -32000, right: -32000 + 1920, bottom: -32000 + 1080 };
        overlay.painter.still = true;
        overlay.open_on(away, 1.0, false);
        assert_eq!(overlay.step(&sample()), None);
        unsafe {
            assert!(IsWindowVisible(overlay.window).as_bool());
            let mut kept_out = 0;
            GetWindowDisplayAffinity(overlay.window, &mut kept_out).unwrap();
            assert_eq!(kept_out, WDA_EXCLUDEFROMCAPTURE.0, "the overlay must not be recorded");
            let style = GetWindowLongW(overlay.window, GWL_EXSTYLE) as u32;
            for needed in [WS_EX_TOPMOST, WS_EX_TOOLWINDOW, WS_EX_LAYERED] {
                assert!(style & needed.0 != 0);
            }
            assert!(style & WS_EX_TRANSPARENT.0 == 0, "clicks are the overlay's own");
            assert_ne!(GetForegroundWindow(), overlay.window, "the test must not take the keyboard");
            // The screenshot tile, then its first row, in the window's own pixels, posted as Windows would send them.
            let l = layout(Rect::from_min_size(Pos2::ZERO, overlay.size));
            let (_, rows) = menu_rects(l.tiles[2], &menu_kinds(&sample(), 2));
            let mut picked = None;
            for at in [l.tiles[2].center(), rows[0].center()] {
                let at = LPARAM((at.x as isize) | ((at.y as isize) << 16));
                for message in [WM_MOUSEMOVE, WM_LBUTTONDOWN, WM_LBUTTONUP] {
                    PostMessageW(Some(overlay.window), message, WPARAM(0), at).unwrap();
                    let mut got = MSG::default();
                    while PeekMessageW(&mut got, Some(overlay.window), 0, 0, PM_REMOVE).as_bool() {
                        DispatchMessageW(&got);
                    }
                    picked = picked.or(overlay.step(&sample()));
                }
            }
            if let Some(pick) = picked {
                assert_eq!(pick, Pick::Hotkey(3));
                assert!(!overlay.is_open() && !IsWindowVisible(overlay.window).as_bool(), "a screenshot puts the overlay away first");
                return;
            }
        }
        panic!("the clicks did not reach the screenshot menu");
    }
}
