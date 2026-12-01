//! The overlay: a hotkey (Alt + X unless the user changes it) brings it up over
//! the game on the display in front, laid out as the owner drew it (variant A,
//! chosen 2026-12-01): the game shows through the middle, lightly dimmed, and
//! trays sit round the edges. A status line at the top; recording at the top
//! left, screenshots at the top right, going live and the scene under them, the
//! output window for Discord at the bottom right, the microphone, a bookmark,
//! the library and the settings at the bottom left, and instant replay along
//! the bottom. Esc, the hotkey again or a click on the game puts it away.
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
    kit::{self, BODY, CLIP, CORNER, FAINT, GROUND, INK, LIT, MUTED, NESTED, PRESSED, RAISED, REC, RED, SHOT, SMALL, STREAM, STROKE_HI, TEXT, f, install, mmss, sb},
    raster,
    switcher::Choice,
    wall::ico as w_ico,
};
use eframe::egui::{self, *};
use kaleido_engine::{Snapshot, StagePick, StageSource};
use std::{cell::RefCell, sync::atomic::Ordering::Relaxed, time::Instant};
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
pub const LEAST: Vec2 = vec2(1520.0, 930.0);

/// What the overlay shows. Plain data, so `draw` can be tested off screen.
#[derive(Clone, PartialEq, Default, Debug)]
pub struct View {
    /// How long the running recording is, in seconds, and whether it is held.
    pub recording: Option<u64>,
    pub paused: bool,
    /// A stream is on, live or still connecting.
    pub streaming: bool,
    /// How long the stream has been live, once the service takes it.
    pub live: Option<u64>,
    /// A stream key is set, so going live can start.
    pub stream_ready: bool,
    /// The scenes, and the one on air.
    pub scenes: Vec<String>,
    pub scene: usize,
    /// Instant replay as set, and how much it holds now, in seconds.
    pub replay: bool,
    pub kept: Option<u64>,
    /// What instant replay holds, in bytes, and whether on disk rather than in memory.
    pub bytes: usize,
    pub on_disk: bool,
    /// How much a clip saved now holds: the clip hotkey's length, at most what is kept.
    pub clip: u64,
    pub mic: bool,
    /// The output window is on.
    pub stage: bool,
    /// The output window's four programs (empty where none is set), and what
    /// it shows as last asked for (`None` while it is off).
    pub programs: Vec<String>,
    pub current: Option<Choice>,
    /// The switcher's keys, as "Win + Alt + O / P", for the row that opens it.
    pub switch_keys: String,
    /// Each hotkey's text, by its number less one (see `background::start`).
    pub keys: Vec<String>,
    /// Why capture is not running, when it is not.
    pub problem: Option<String>,
    /// What is captured, and how it is encoded, for the status line.
    pub source: String,
    pub encoding: String,
    /// How long instant replay keeps, in seconds: the length its ticks stand for.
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
    /// Show Kaleido's window on this view: 1 the library, 2 every option, 3 the Stream settings.
    Open(usize),
    /// Save this many seconds of instant replay as a clip.
    Clip(u64),
    /// Go live, or end the stream.
    Live,
    /// Put the scene of this number on air.
    Scene(usize),
    /// Put the overlay away: a click on the game.
    Close,
}

impl Pick {
    fn closes(self) -> bool {
        matches!(self, Pick::Hotkey(1 | 2 | 3 | 5 | 6 | 21 | 22 | crate::background::CHOOSE) | Pick::Clip(_) | Pick::Open(_) | Pick::Close)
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
    let (scenes, scene) = shared.scenes.lock().unwrap().clone();
    View {
        recording: snap.recording.map(|time| time.as_secs()),
        paused: snap.paused,
        streaming: snap.streaming.is_some(),
        live: snap.streaming.filter(|_| snap.stream_live).map(|time| time.as_secs()),
        stream_ready: shared.stream_ready.load(Relaxed),
        scenes,
        scene,
        replay: switches.replay,
        kept,
        bytes: snap.replay.map_or(0, |(_, bytes)| bytes),
        on_disk: snap.replay_on_disk,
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

const EDGE: f32 = 24.0;
/// A row in a tray, and a button.
pub const ROW: f32 = 40.0;
/// From a tray's top to its first row: its title line.
pub const HEAD: f32 = 42.0;
const RULE: f32 = 9.0;
const SCENES: usize = 5;
const STATUS_H: f32 = 48.0;
const TICKS_H: f32 = 56.0;

/// Where the overlay's trays are on a display this large, in points.
pub struct Layout {
    pub record: Rect,
    pub shot: Rect,
    pub live: Rect,
    pub stage: Rect,
    pub quick: Rect,
    pub replay: Rect,
}

fn programs(view: &View) -> impl Iterator<Item = (usize, &String)> {
    view.programs.iter().enumerate().filter(|(_, name)| !name.is_empty())
}

pub fn layout(full: Rect, view: &View) -> Layout {
    let (left, top, right, bottom) = (full.left() + EDGE, full.top() + EDGE, full.right() - EDGE, full.bottom() - EDGE);
    let record = Rect::from_min_size(pos2(left, top), vec2(420.0, HEAD + 2.0 * ROW + 8.0 + 34.0));
    let shot = Rect::from_min_size(pos2(right - 440.0, top), vec2(440.0, HEAD + 4.0 * ROW + 8.0));
    let live = Rect::from_min_size(pos2(right - 360.0, shot.bottom() + EDGE), vec2(360.0, HEAD + ROW + 32.0 + view.scenes.len().min(SCENES) as f32 * ROW + 8.0));
    let stage_h = HEAD + (programs(view).count() + 2) as f32 * ROW + RULE + 8.0;
    let stage = Rect::from_min_max(pos2(right - 360.0, bottom - stage_h), pos2(right, bottom));
    let quick = Rect::from_min_max(pos2(left, bottom - (HEAD + 4.0 * ROW + RULE + 8.0)), pos2(left + 340.0, bottom));
    let replay = Rect::from_min_max(pos2(quick.right() + EDGE, bottom - (HEAD + TICKS_H + 12.0 + ROW + 14.0)), pos2(stage.left() - EDGE, bottom));
    Layout { record, shot, live, stage, quick, replay }
}

/// The row `below` points under a tray's top, as wide as the tray less its edges.
pub fn slot(tray: Rect, below: f32) -> Rect {
    Rect::from_min_size(pos2(tray.left() + 8.0, tray.top() + below), vec2(tray.width() - 16.0, ROW))
}

fn wide(tray: Rect, below: f32) -> Rect {
    Rect::from_min_size(pos2(tray.left() + 14.0, tray.top() + below), vec2(tray.width() - 28.0, ROW))
}

fn key(view: &View, number: usize) -> &str {
    view.keys.get(number - 1).map_or("", String::as_str)
}

fn hit(ui: &Ui, r: Rect, salt: impl kit::Salt) -> Response {
    let resp = ui.interact(r, Id::NULL.with(("overlay", salt)), Sense::click());
    if resp.hovered() {
        ui.ctx().set_cursor_icon(CursorIcon::PointingHand);
    }
    resp
}

fn tray(p: &egui::Painter, r: Rect, mark: Color32, title: &str, note: &str, room: f32) -> Rect {
    p.add(epaint::Shadow { offset: [0, 14], blur: 36, spread: 0, color: Color32::from_black_alpha(130) }.as_shape(r, CORNER));
    kit::Head { mark, title, note, room, ..Default::default() }.draw(p, r).0
}

fn head_switch(ui: &Ui, tray: Rect, salt: &str, on: bool) -> bool {
    let r = Rect::from_min_size(pos2(tray.right() - 14.0 - kit::SWITCH.x, tray.top() + 25.0 - kit::SWITCH.y / 2.0), kit::SWITCH);
    switch_look(ui.painter(), r, on);
    hit(ui, r.expand(6.0), salt).clicked()
}

fn switch_look(p: &egui::Painter, r: Rect, on: bool) {
    let k = r.height() / 2.0;
    p.rect_filled(r, CORNER, if on { TEXT } else { NESTED });
    let x = if on { r.right() - k } else { r.left() + k };
    p.rect_filled(Rect::from_center_size(pos2(x, r.center().y), Vec2::splat(2.0 * (k - 3.0))), CORNER, if on { GROUND } else { FAINT });
}

fn row(ui: &Ui, r: Rect, salt: impl kit::Salt, glyph: &str, words: &str, keys: &str, enabled: bool, on: bool) -> bool {
    let resp = hit(ui, r, salt);
    let hot = enabled && resp.hovered();
    let p = ui.painter();
    if on || hot {
        p.rect_filled(r, CORNER, if on { NESTED } else { RAISED });
    }
    let y = r.center().y;
    p.text(pos2(r.left() + 20.0, y), Align2::CENTER_CENTER, glyph, kit::icon(16.0), if !enabled { FAINT } else if hot || on { TEXT } else { MUTED });
    let keys_w = if keys.is_empty() { 0.0 } else { kit::keycaps_w(ui, keys) + 12.0 };
    let words = kit::elide(ui, words, f(BODY), r.width() - 50.0 - keys_w);
    p.text(pos2(r.left() + 40.0, y - 1.0), Align2::LEFT_CENTER, words, f(BODY), if enabled { TEXT } else { FAINT });
    if !keys.is_empty() {
        kit::keycaps(p, pos2(r.right() - keys_w + 2.0, y), keys, false);
    }
    resp.clicked() && enabled
}

#[derive(Clone, Copy, PartialEq)]
enum Look {
    Raised,
    White,
    Red,
}

fn button(ui: &Ui, r: Rect, salt: impl kit::Salt, glyph: &str, words: &str, keys: &str, look: Look, enabled: bool) -> bool {
    let resp = hit(ui, r, salt);
    let (hot, held) = (enabled && resp.hovered(), enabled && resp.is_pointer_button_down_on());
    let (fill, fg) = match (enabled, look) {
        (false, _) => (RAISED, FAINT),
        (true, Look::Raised) => (if held { PRESSED } else if hot { NESTED } else { RAISED }, TEXT),
        (true, Look::White) => (if held { Color32::from_rgb(217, 217, 219) } else if hot { Color32::WHITE } else { TEXT }, INK),
        (true, Look::Red) => (if held { Color32::from_rgb(222, 44, 56) } else if hot { Color32::from_rgb(255, 84, 94) } else { RED }, Color32::WHITE),
    };
    let p = ui.painter();
    p.rect_filled(r, CORNER, fill);
    let y = r.center().y;
    p.text(pos2(r.left() + 20.0, y), Align2::CENTER_CENTER, glyph, kit::icon(15.0), fg);
    let font = if look == Look::White { sb(BODY) } else { f(BODY) };
    p.text(pos2(r.left() + 38.0, y - 1.0), Align2::LEFT_CENTER, words, font, fg);
    if !keys.is_empty() {
        kit::keycaps(p, pos2(r.right() - 10.0 - kit::keycaps_w(ui, keys), y), keys, look == Look::White);
    }
    resp.clicked() && enabled
}

fn button_w(ui: &Ui, words: &str, keys: &str) -> f32 {
    38.0 + kit::text_w(ui, words, sb(BODY)) + if keys.is_empty() { 14.0 } else { 20.0 + kit::keycaps_w(ui, keys) }
}

fn status(ui: &Ui, full: Rect, room: f32, view: &View) {
    let p = ui.painter();
    let mut chips: Vec<(Color32, &str, String)> = Vec::new();
    if let Some(time) = view.recording {
        chips.push(if view.paused { (MUTED, "Paused", mmss(time as u32)) } else { (RED, "Recording", mmss(time as u32)) });
    }
    match (view.streaming, view.live) {
        (_, Some(time)) => chips.push((RED, "Live", mmss(time as u32))),
        (true, None) => chips.push((RED, "Connecting", String::new())),
        _ => {}
    }
    chips.push(match (view.replay, view.kept) {
        (true, Some(kept)) => (LIT, "Replay", mmss(kept as u32)),
        (true, None) => (FAINT, "Replay starting", String::new()),
        (false, _) => (FAINT, "Replay off", String::new()),
    });
    let chip_w = |(_, words, time): &(Color32, &str, String)| 32.0 + kit::text_w(ui, words, f(SMALL)) + if time.is_empty() { 0.0 } else { 6.0 + kit::text_w(ui, time, kit::din(SMALL)) };
    let chips_w: f32 = chips.iter().map(|chip| chip_w(chip) + 6.0).sum();
    let name_w = kit::text_w(ui, "Kaleido", sb(BODY));
    let fixed = 14.0 + 22.0 + 10.0 + name_w + 14.0 + 14.0 + chips_w + 2.0;
    let about = match &view.problem {
        Some(problem) => problem.clone(),
        None => [view.source.as_str(), view.encoding.as_str()].iter().filter(|part| !part.is_empty()).copied().collect::<Vec<_>>().join(" · "),
    };
    let about = kit::elide(ui, &about, f(SMALL), (room - fixed).max(0.0));
    let width = fixed + kit::text_w(ui, &about, f(SMALL));
    let r = Rect::from_center_size(pos2(full.center().x, full.top() + EDGE + STATUS_H / 2.0), vec2(width, STATUS_H));
    p.add(epaint::Shadow { offset: [0, 14], blur: 36, spread: 0, color: Color32::from_black_alpha(130) }.as_shape(r, CORNER));
    kit::trayline(p, r);
    let y = r.center().y;
    crate::wall::logo(ui, pos2(r.left() + 25.0, y), 22.0);
    let name = p.text(pos2(r.left() + 46.0, y - 1.0), Align2::LEFT_CENTER, "Kaleido", sb(BODY), TEXT);
    let about_r = p.text(pos2(name.right() + 14.0, y - 1.0), Align2::LEFT_CENTER, &about, f(SMALL), if view.problem.is_some() { RED } else { MUTED });
    let mut x = about_r.right() + 14.0;
    for chip in &chips {
        let c = Rect::from_min_size(pos2(x, y - 14.0), vec2(chip_w(chip), 28.0));
        p.rect_filled(c, CORNER, RAISED);
        kit::outline(p, c, 1.0, STROKE_HI);
        kit::dot(p, pos2(c.left() + 14.0, y), chip.0);
        let words = p.text(pos2(c.left() + 25.0, y - 1.0), Align2::LEFT_CENTER, chip.1, f(SMALL), MUTED);
        if !chip.2.is_empty() {
            kit::num(p, pos2(words.right() + 6.0, y), Align2::LEFT_CENTER, &chip.2, SMALL, TEXT);
        }
        x = c.right() + 6.0;
    }

    let hy = r.bottom() + 20.0;
    let parts = [("Esc", "back to the game"), (key(view, 12), "open and close"), ("", "never in the recording")];
    let part_w = |(keys, words): &(&str, &str)| (if keys.is_empty() { 0.0 } else { kit::keycaps_w(ui, keys) + 8.0 }) + kit::text_w(ui, words, f(SMALL));
    let mut x = full.center().x - (parts.iter().map(part_w).sum::<f32>() + 2.0 * 24.0) / 2.0;
    for (i, (keys, words)) in parts.iter().enumerate() {
        if !keys.is_empty() {
            x = kit::keycaps(p, pos2(x, hy), keys, false).right() + 8.0;
        }
        x = p.text(pos2(x, hy - 1.0), Align2::LEFT_CENTER, *words, f(SMALL), if i == 2 { FAINT } else { MUTED }).right() + 24.0;
    }
}

fn record(ui: &Ui, r: Rect, view: &View) -> Option<Pick> {
    let p = ui.painter();
    tray(p, r, REC, "Record", "", 0.0);
    let time = view.recording.map_or_else(|| "0:00".to_owned(), |time| mmss(time as u32));
    kit::num(p, pos2(r.right() - 16.0, r.top() + 25.0), Align2::RIGHT_CENTER, &time, 20.0, if view.recording.is_some() { TEXT } else { FAINT });
    let recording = view.recording.is_some();
    let mut pick = None;
    let (glyph, words, look) = if recording { (w_ico::STOP, "Stop recording", Look::Red) } else { ("\u{E7C8}", "Start recording", Look::Raised) };
    if button(ui, wide(r, HEAD), "record", glyph, words, key(view, 2), look, true) {
        pick = Some(Pick::Hotkey(2));
    }
    let (glyph, words) = if view.paused { (w_ico::PLAY, "Resume") } else { (w_ico::PAUSE, "Pause") };
    let pause = wide(r, HEAD + ROW + 8.0);
    if button(ui, pause, "pause", glyph, words, key(view, 4), Look::Raised, recording) {
        pick = Some(Pick::Hotkey(4));
    }
    let note = match view.recording {
        None => "Saved to your Kaleido folder, named after the game",
        Some(_) if view.paused => "Paused: nothing is written until you resume",
        Some(_) => view.encoding.as_str(),
    };
    p.text(pos2(pause.left(), pause.bottom() + 17.0), Align2::LEFT_CENTER, kit::elide(ui, note, f(SMALL), pause.width()), f(SMALL), MUTED);
    pick
}

fn shot(ui: &Ui, r: Rect, view: &View) -> Option<Pick> {
    tray(ui.painter(), r, SHOT, "Screenshot", "", 0.0);
    let rows = [(kit::ico::MONITOR, "The whole display", 3), (w_ico::WINDOW, "The window in front", 5), (kit::ico::CROP, "A part you drag out", 21), (w_ico::FONT, "Text off the screen, copied", 22)];
    let mut pick = None;
    for (i, (glyph, words, number)) in rows.into_iter().enumerate() {
        if row(ui, slot(r, HEAD + i as f32 * ROW), ("shot", i), glyph, words, key(view, number), true, false) {
            pick = Some(Pick::Hotkey(number));
        }
    }
    pick
}

fn live(ui: &Ui, r: Rect, view: &View) -> Option<Pick> {
    let p = ui.painter();
    let note = match (view.live, view.streaming, view.stream_ready) {
        (Some(_), ..) => "On air",
        (None, true, _) => "Connecting",
        (None, false, false) => "No stream key yet",
        (None, false, true) => "Off air",
    };
    tray(p, r, STREAM, "Live", note, 0.0);
    let mut pick = None;
    let go = wide(r, HEAD);
    if view.streaming {
        if button(ui, go, "live", kit::ico::ON_AIR, "End stream", "", Look::Red, true) {
            pick = Some(Pick::Live);
        }
        if let Some(time) = view.live {
            kit::num(p, pos2(go.right() - 12.0, go.center().y), Align2::RIGHT_CENTER, &mmss(time as u32), BODY, Color32::WHITE);
        }
    } else if view.stream_ready {
        if button(ui, go, "live", kit::ico::ON_AIR, "Go live", "", Look::Raised, true) {
            pick = Some(Pick::Live);
        }
    } else if button(ui, go, "live", kit::ico::ON_AIR, "Set a stream key", "", Look::Raised, true) {
        pick = Some(Pick::Open(3));
    }
    p.text(pos2(r.left() + 18.0, go.bottom() + 20.0), Align2::LEFT_CENTER, "Scene", f(SMALL), FAINT);
    for (i, name) in view.scenes.iter().take(SCENES).enumerate() {
        let on = i == view.scene;
        if row(ui, slot(r, HEAD + ROW + 32.0 + i as f32 * ROW), ("scene", i), kit::ico::LAYERS, name, "", true, on) && !on {
            pick = Some(Pick::Scene(i));
        }
    }
    pick
}

fn stage(ui: &Ui, r: Rect, view: &View) -> Option<Pick> {
    let p = ui.painter();
    tray(p, r, MUTED, "Discord output", "", kit::SWITCH.x);
    let mut pick = head_switch(ui, r, "stage-on", view.stage).then_some(Pick::Flip("stage.on"));
    let shows = |pick: StagePick| view.current == Some(Choice::Show(pick));
    let mut below = HEAD;
    for (place, name) in programs(view) {
        let on = shows(StagePick::One(StageSource::Program(name.clone())));
        if row(ui, slot(r, below), ("program", place), w_ico::GAME, &crate::switcher::named(name), key(view, 7 + place), true, on) {
            pick = Some(Pick::Hotkey(7 + place));
        }
        below += ROW;
    }
    p.hline((r.left() + 18.0)..=(r.right() - 18.0), r.top() + below + RULE / 2.0, Stroke::new(1.0, STROKE_HI));
    below += RULE;
    if row(ui, slot(r, below), "follow", w_ico::WINDOW, "Follow me: the listed program you are in", key(view, 11), true, shows(StagePick::Front)) {
        pick = Some(Pick::Hotkey(11));
    }
    let switch = view.switch_keys.split(" / ").next().unwrap_or_default();
    if row(ui, slot(r, below + ROW), "choose", w_ico::TILES, "Choose what Discord sees", switch, true, false) {
        pick = Some(Pick::Hotkey(crate::background::CHOOSE));
    }
    pick
}

fn quick(ui: &Ui, r: Rect, view: &View) -> Option<Pick> {
    let p = ui.painter();
    tray(p, r, FAINT, "Quick", "", 0.0);
    let mut pick = None;
    let mic = slot(r, HEAD);
    if row(ui, mic, "mic", if view.mic { w_ico::MIC } else { w_ico::MUTED }, "Microphone", "", true, false) {
        pick = Some(Pick::Flip("audio.mic"));
    }
    switch_look(p, Rect::from_min_size(pos2(mic.right() - 10.0 - kit::SWITCH.x, mic.center().y - kit::SWITCH.y / 2.0), kit::SWITCH), view.mic);
    let running = view.recording.is_some() || view.kept.is_some();
    if row(ui, slot(r, HEAD + ROW), "mark", w_ico::FLAG, "Bookmark this moment", key(view, 6), running, false) {
        pick = Some(Pick::Hotkey(6));
    }
    p.hline((r.left() + 18.0)..=(r.right() - 18.0), r.top() + HEAD + 2.0 * ROW + RULE / 2.0, Stroke::new(1.0, STROKE_HI));
    if row(ui, slot(r, HEAD + 2.0 * ROW + RULE), "library", w_ico::PHOTO, "Library", "", true, false) {
        pick = Some(Pick::Open(1));
    }
    if row(ui, slot(r, HEAD + 3.0 * ROW + RULE), "settings", w_ico::SETTINGS, "Settings", "", true, false) {
        pick = Some(Pick::Open(2));
    }
    pick
}

/// Where instant replay's ticks are in its tray.
pub fn ticks_at(tray: Rect) -> Rect {
    Rect::from_min_size(pos2(tray.left() + 14.0, tray.top() + HEAD + 4.0), vec2(tray.width() - 28.0, TICKS_H))
}

fn replay(ui: &Ui, r: Rect, view: &View) -> Option<Pick> {
    let p = ui.painter();
    let note = match (view.replay, view.kept) {
        (true, Some(kept)) => format!("{} kept · {} MB {}", mmss(kept as u32), view.bytes >> 20, if view.on_disk { "on disk" } else { "in memory" }),
        (true, None) => "Starting".to_owned(),
        (false, _) => "Off".to_owned(),
    };
    tray(p, r, CLIP, "Instant replay", &note, kit::SWITCH.x);
    let mut pick = head_switch(ui, r, "replay-on", view.replay).then_some(Pick::Flip("replay.on"));

    let clip_id = Id::NULL.with("overlay-clip");
    let kept = view.kept.unwrap_or(0);
    let mut clip = ui.data(|data| data.get_temp::<u64>(clip_id)).unwrap_or(view.clip).clamp(1, kept.max(1));
    let length = view.length.max(1) as f32;
    let strip = ticks_at(r);
    let (lit, from) = (kept as f32 / length, kept.saturating_sub(clip) as f32 / length);
    for (tick, _) in crate::chrome::ticks(strip, 0.0, ui.pixels_per_point()) {
        let along = (tick.center().x - strip.left()) / strip.width();
        let colour = if along > lit { NESTED } else if along >= from { LIT } else { FAINT };
        p.rect_filled(tick, CORNER, colour);
    }
    if kept >= 2 {
        let resp = ui.interact(strip.expand2(vec2(0.0, 6.0)), Id::NULL.with(("overlay", "ticks")), Sense::click_and_drag());
        if resp.hovered() || resp.dragged() {
            ui.ctx().set_cursor_icon(CursorIcon::PointingHand);
        }
        if let Some(at) = resp.interact_pointer_pos().filter(|_| resp.clicked() || resp.dragged()) {
            clip = crate::chrome::moment_back((at.x - strip.left()) / strip.width(), kept, length).as_secs();
            ui.data_mut(|data| data.insert_temp(clip_id, clip));
        }
    }

    let words = format!("Save the last {}", mmss(clip as u32));
    let save = Rect::from_min_size(pos2(strip.left(), strip.bottom() + 12.0), vec2(button_w(ui, &words, key(view, 1)), ROW));
    let saves = view.kept.is_some();
    if button(ui, save, "save-clip", kit::ico::SAVE, &words, key(view, 1), Look::White, saves) {
        pick = Some(Pick::Clip(clip));
    }
    let hint = match (view.replay, saves) {
        (_, true) => "Click or drag along it to save from that moment".to_owned(),
        (true, false) => "Filling".to_owned(),
        (false, false) => format!("Turn it on to keep the last {}", mmss(view.length as u32)),
    };
    p.text(pos2(save.right() + 14.0, save.center().y - 1.0), Align2::LEFT_CENTER, kit::elide(ui, &hint, f(SMALL), strip.right() - save.right() - 14.0), f(SMALL), MUTED);
    pick
}

/// The overlay for one pass, over a display `content_rect` points large, and what was clicked.
pub fn draw(root: &mut Ui, view: &View) -> Option<Pick> {
    let full = root.ctx().content_rect();
    let ui = &mut root.new_child(UiBuilder::new().max_rect(full));
    ui.set_clip_rect(full);
    let l = layout(full, view);
    let away = ui.interact(full, Id::NULL.with("overlay-dim"), Sense::click());
    status(ui, full, l.shot.left() - l.record.right() - 2.0 * EDGE, view);
    let picks = [record(ui, l.record, view), shot(ui, l.shot, view), live(ui, l.live, view), stage(ui, l.stage, view), quick(ui, l.quick, view), replay(ui, l.replay, view)];
    picks.into_iter().flatten().last().or(away.clicked().then_some(Pick::Close))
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
                    let alpha = 0.42 + 0.3 * t * t * (3.0 - 2.0 * t);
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
        self.painter.ctx.data_mut(|data| data.remove::<u64>(Id::NULL.with("overlay-clip")));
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


/// A made-up view with something in every tray, for tests.
#[cfg(test)]
pub fn sample() -> View {
    let mut keys: Vec<String> = ["Alt + C", "Alt + R", "Alt + S", "Alt + T", "Alt + Z", "Alt + B", "Alt + 1", "Alt + 2", "Alt + 3", "Alt + 4", "Alt + 0", "Alt + X"].map(String::from).to_vec();
    keys.extend((1..=8).map(|n| format!("Ctrl + Alt + {n}")));
    keys.extend(["Alt + A", "Alt + O"].map(String::from));
    View {
        recording: Some(72),
        paused: false,
        streaming: false,
        live: None,
        stream_ready: true,
        scenes: vec!["Main".into(), "Just chatting".into(), "Be right back".into()],
        scene: 0,
        replay: true,
        kept: Some(120),
        bytes: 412 << 20,
        on_disk: false,
        clip: 30,
        mic: true,
        stage: true,
        programs: vec!["discord".into(), "fortnite".into(), "spotify".into(), String::new()],
        current: Some(Choice::Show(StagePick::One(StageSource::Program("fortnite".into())))),
        switch_keys: "Win + Alt + O / P".into(),
        keys,
        problem: None,
        source: "Display 1".into(),
        encoding: "2560×1440 · 60 fps · NVENC H.264".into(),
        length: 120,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn click(painter: &mut Painter, view: &View, size: Vec2, at: Pos2) -> Option<Pick> {
        painter.paint(view, size, vec![egui::Event::PointerMoved(at)], 1.0);
        painter.paint(view, size, vec![egui::Event::PointerButton { pos: at, button: PointerButton::Primary, pressed: true, modifiers: Modifiers::NONE }], 1.0);
        painter.paint(view, size, vec![egui::Event::PointerButton { pos: at, button: PointerButton::Primary, pressed: false, modifiers: Modifiers::NONE }], 1.0).pick
    }

    fn trays(l: &Layout) -> [Rect; 6] {
        [l.record, l.shot, l.live, l.stage, l.quick, l.replay]
    }

    /// The overlay as Windows is handed it: the whole display, the game dimmed
    /// least in the middle; a click on a row or a button picks what it stands
    /// for, the ticks move where a clip starts, and a click on the game puts it away.
    #[test]
    fn the_overlay_dims_the_game_and_its_trays_pick() {
        let mut painter = Painter::new();
        painter.still = true;
        let view = sample();
        let size = vec2(1920.0, 1080.0);
        let frame = painter.paint(&view, size, Vec::new(), 1.0);
        assert_eq!((frame.width, frame.height), (1920, 1080));
        let middle = frame.pixels[540 * 1920 + 960];
        assert!((90..150).contains(&middle.a()) && middle.r() < 10, "the game shows through the middle, dimmed: {middle:?}");
        let corner = frame.pixels[540 * 1920 + 5];
        assert!(corner.a() > middle.a(), "and more at the edges: {corner:?}");
        let l = layout(Rect::from_min_size(Pos2::ZERO, size), &view);
        let mut at = |at: Pos2| click(&mut painter, &view, size, at);
        assert_eq!(at(slot(l.shot, HEAD + ROW).center()), Some(Pick::Hotkey(5)), "the window in front");
        assert_eq!(at(slot(l.stage, HEAD + ROW).center()), Some(Pick::Hotkey(8)), "fortnite is program 2");
        assert_eq!(at(slot(l.quick, HEAD).center()), Some(Pick::Flip("audio.mic")));
        assert_eq!(at(slot(l.quick, HEAD + 3.0 * ROW + RULE).center()), Some(Pick::Open(2)));
        assert_eq!(at(slot(l.live, HEAD + ROW + 32.0 + ROW).center()), Some(Pick::Scene(1)));
        assert_eq!(at(slot(l.live, HEAD).center()), Some(Pick::Live));
        let strip = ticks_at(l.replay);
        let save = pos2(strip.left() + 60.0, strip.bottom() + 12.0 + ROW / 2.0);
        assert_eq!(at(save), Some(Pick::Clip(30)), "as much as the clip hotkey saves");
        assert_eq!(at(pos2(strip.left() + strip.width() * 0.25, strip.center().y)), None);
        assert_eq!(at(save), Some(Pick::Clip(90)), "from a quarter along two minutes");
        assert_eq!(at(pos2(960.0, 540.0)), Some(Pick::Close));
    }

    #[test]
    fn the_trays_keep_apart_and_off_the_middle_even_on_the_least_display() {
        let busy = View { scenes: (1..=8).map(|n| format!("Scene {n}")).collect(), programs: ["discord", "fortnite", "spotify", "steam"].map(String::from).to_vec(), ..sample() };
        for size in [LEAST, vec2(1920.0, 1080.0), vec2(2560.0, 1440.0)] {
            let full = Rect::from_min_size(Pos2::ZERO, size);
            let middle = Rect::from_center_size(full.center(), vec2(400.0, 200.0));
            let trays = trays(&layout(full, &busy));
            for (i, a) in trays.iter().enumerate() {
                assert!(full.shrink(EDGE - 0.5).contains_rect(*a), "tray {i} inside at {size:?}");
                assert!(!a.intersects(middle), "tray {i} off the middle at {size:?}");
                for (j, b) in trays.iter().enumerate().skip(i + 1) {
                    assert!(!a.expand(EDGE / 2.0 - 0.5).intersects(*b), "trays {i} and {j} apart at {size:?}");
                }
            }
        }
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
            let display = slot(layout(Rect::from_min_size(Pos2::ZERO, overlay.size), &sample()).shot, HEAD).center();
            let at = LPARAM((display.x as isize) | ((display.y as isize) << 16));
            let mut picked = None;
            for message in [WM_MOUSEMOVE, WM_LBUTTONDOWN, WM_LBUTTONUP] {
                PostMessageW(Some(overlay.window), message, WPARAM(0), at).unwrap();
                let mut got = MSG::default();
                while PeekMessageW(&mut got, Some(overlay.window), 0, 0, PM_REMOVE).as_bool() {
                    DispatchMessageW(&got);
                }
                picked = picked.or(overlay.step(&sample()));
            }
            assert_eq!(picked, Some(Pick::Hotkey(3)), "the whole display");
            assert!(!overlay.is_open() && !IsWindowVisible(overlay.window).as_bool(), "a screenshot puts the overlay away first");
        }
    }
}
