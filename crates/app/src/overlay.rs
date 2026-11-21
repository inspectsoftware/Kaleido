//! The overlay: a hotkey (Alt + Z unless the user changes it) brings up a panel
//! over the game on the display in front, with recording, instant replay,
//! screenshots, the microphone and the output window's programs at hand, as
//! GeForce Experience's does. Esc, the hotkey again or a click elsewhere puts
//! it away.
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
use crate::{kit::*, raster, switcher::Choice};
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

/// The panel's size in points. It is drawn at the display's own scale.
pub const SIZE: Vec2 = vec2(800.0, 296.0);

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
}

/// What a click in the overlay asks for.
#[derive(Clone, Copy, PartialEq, Debug)]
pub enum Pick {
    /// What the hotkey of this number does.
    Hotkey(usize),
    /// Turn a setting on or off: `replay.on` or `audio.mic`. The window owns
    /// the settings, so it carries this out.
    Flip(&'static str),
}

impl Pick {
    /// These put the overlay away before they are carried out: files are named
    /// after the program in front, which must be the game and not the overlay,
    /// and after them the user wants the game back.
    fn closes(self) -> bool {
        matches!(self, Pick::Hotkey(1 | 2 | 3 | 5 | 6 | crate::background::CHOOSE))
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
    }
}

/// The whole panel for one pass, and what was clicked in it.
pub fn draw(root: &mut Ui, view: &View) -> Option<Pick> {
    let full = root.ctx().content_rect();
    let ui = &mut root.new_child(UiBuilder::new().max_rect(full));
    ui.set_clip_rect(full);
    ui.painter().rect_filled(full, 10.0, BG);
    let inner = full.shrink(12.0);
    let key = |number: usize| view.keys.get(number - 1).map_or("", String::as_str);
    let mut pick = None;

    // The name, what is running, and how to put it away.
    let head = Rect::from_min_size(inner.min, vec2(inner.width(), 26.0));
    let p = ui.painter();
    p.text(head.left_center() + vec2(2.0, -1.0), Align2::LEFT_CENTER, "Kaleido", sb(14.0), TEXT);
    let close = format!("Esc or {} closes", key(12));
    p.text(head.right_center() - vec2(2.0, 1.0), Align2::RIGHT_CENTER, &close, f(12.0), FAINT);
    let mut x = head.left() + text_w(ui, "Kaleido", sb(14.0)) + 16.0;
    let mut running = Vec::new();
    if let Some(time) = view.recording {
        running.push((if view.paused { DIM } else { ACCENT }, format!("{} {}", if view.paused { "PAUSED" } else { "REC" }, mmss(time as u32))));
    }
    if let Some(time) = view.live {
        running.push((ACCENT, format!("LIVE {}", mmss(time as u32))));
    }
    if let Some(kept) = view.kept {
        running.push((TEXT, format!("REPLAY {}", mmss(kept as u32))));
    }
    for (dot, words) in running {
        x += badge(ui, pos2(x, head.center().y - 12.0), dot, &words) + GAP;
    }
    if let Some(problem) = &view.problem {
        let room = head.right() - text_w(ui, &close, f(12.0)) - 24.0 - x;
        ui.painter().text(pos2(x + 4.0, head.center().y - 1.0), Align2::LEFT_CENTER, elide(ui, problem, f(12.5), room), f(12.5), DIM);
    }

    let top = Rect::from_min_max(pos2(inner.left(), head.bottom() + 8.0), pos2(inner.right(), head.bottom() + 148.0));
    let bottom = Rect::from_min_max(pos2(inner.left(), top.bottom() + GAP), inner.max);
    let w = top.width() - 4.0 * GAP;
    let mut row = Row(top);
    let big = |body: Rect| Rect::from_min_max(pos2(body.left(), body.bottom() - 40.0), body.max);

    // Recording: its time, and the buttons that start, stop and hold it.
    let body = tile(ui, row.left(w * 0.24), "Recording", key(2), true);
    let time = view.recording.map_or("0:00".to_owned(), |time| mmss(time as u32));
    let shown = digits(ui, body.left_top() + vec2(0.0, 2.0), Align2::LEFT_TOP, &time, 3.34, if view.recording.is_none() { FAINT } else if view.paused { DIM } else { TEXT });
    if view.paused {
        ui.painter().text(pos2(shown.right() + 8.0, shown.bottom() + 1.0), Align2::LEFT_BOTTOM, "held", sb(12.0), FAINT);
    }
    let mut buttons = Row(big(body));
    if view.recording.is_some() {
        let (glyph, words) = if view.paused { (ico::PLAY, "Go on") } else { (ico::PAUSE, "Pause") };
        let half = (buttons.0.width() - GAP) / 2.0;
        if button(ui, buttons.right(half), "pause", glyph, words, false, Kind::Plain).clicked() {
            pick = Some(Pick::Hotkey(4));
        }
    }
    let words = if view.recording.is_some() { "Stop" } else { "Start recording" };
    if button(ui, buttons.0, "record", ico::DOT, words, false, Kind::Plain).clicked() {
        pick = Some(Pick::Hotkey(2));
    }

    // Instant replay: how much it holds, saving a clip, and on or off.
    let r = row.left(w * 0.27);
    let body = tile(ui, r, "Instant replay", "", true);
    let switch = Rect::from_min_size(pos2(r.right() - 48.0, r.top() + 9.0), vec2(36.0, 20.0));
    ui.painter().text(pos2(switch.left() - 8.0, r.top() + 13.0), Align2::RIGHT_TOP, key(1), sb(10.0), FAINT);
    if toggle(ui, switch, "replay", view.replay) {
        pick = Some(Pick::Flip("replay.on"));
    }
    let held = view.kept.map_or("0:00".to_owned(), |kept| mmss(kept as u32));
    let shown = digits(ui, body.left_top() + vec2(0.0, 2.0), Align2::LEFT_TOP, &held, 3.34, if view.kept.is_some() { TEXT } else { FAINT });
    ui.painter().text(pos2(shown.right() + 8.0, shown.bottom() + 1.0), Align2::LEFT_BOTTOM, "kept", sb(12.0), FAINT);
    match (view.replay, view.kept) {
        (true, Some(_)) => {
            let words = format!("Save the last {}", mmss(view.clip.max(1) as u32));
            if button(ui, big(body), "clip", ico::HISTORY, &words, false, Kind::Plain).clicked() {
                pick = Some(Pick::Hotkey(1));
            }
        }
        (true, None) => note(ui, big(body), "Starting"),
        (false, _) => note(ui, big(body), "Off: turn it on to keep the last minutes"),
    }

    // Screenshot and bookmark: one big button each.
    // Their tiles are too narrow for a hotkey beside the name: it goes under the picture.
    let body = tile(ui, row.left(w * 0.15), "Screenshot", "", true);
    ui.painter().text(pos2(body.center().x, body.top() + 8.0), Align2::CENTER_CENTER, ico::CAMERA, icon(22.0), DIM);
    ui.painter().text(pos2(body.center().x, body.top() + 30.0), Align2::CENTER_CENTER, key(3), sb(10.0), FAINT);
    if button(ui, big(body), "shot", "", "Take", false, Kind::Plain).clicked() {
        pick = Some(Pick::Hotkey(3));
    }
    let body = tile(ui, row.left(w * 0.15), "Bookmark", "", true);
    ui.painter().text(pos2(body.center().x, body.top() + 8.0), Align2::CENTER_CENTER, ico::FLAG, icon(22.0), DIM);
    ui.painter().text(pos2(body.center().x, body.top() + 30.0), Align2::CENTER_CENTER, key(6), sb(10.0), FAINT);
    // A bookmark needs something running to mark: a recording or instant replay.
    if view.recording.is_some() || view.kept.is_some() {
        if button(ui, big(body), "mark", "", "Mark", false, Kind::Plain).clicked() {
            pick = Some(Pick::Hotkey(6));
        }
    } else {
        note(ui, big(body), "Nothing to mark");
    }

    // The microphone, on or off.
    let r = row.0;
    let body = tile(ui, r, "Microphone", "", true);
    let switch = Rect::from_min_size(pos2(r.right() - 48.0, r.top() + 9.0), vec2(36.0, 20.0));
    if toggle(ui, switch, "mic", view.mic) {
        pick = Some(Pick::Flip("audio.mic"));
    }
    ui.painter().text(body.left_top() + vec2(0.0, -2.0), Align2::LEFT_TOP, if view.mic { "On" } else { "Off" }, sb(22.0), if view.mic { TEXT } else { FAINT });
    note(ui, big(body), if view.mic { "Recorded" } else { "Left out of recordings" });

    // The output window: what Discord is shown. A pick turns it on, to listed
    // programs, if it was not.
    let body = tile(ui, bottom, "Output window", if view.stage { "WHAT DISCORD SEES" } else { "OFF · A PICK TURNS IT ON" }, false);
    let cells = (body.width() - 5.0 * GAP) / 6.0;
    let mut row = Row(body);
    for slot in 0..6 {
        let r = row.left(cells);
        let (number, name) = match slot {
            0..4 => (7 + slot, view.programs.get(slot).map_or("", String::as_str)),
            4 => (11, "Program in front"),
            _ => (crate::background::CHOOSE, "Choose…"),
        };
        let picked = match number {
            11 => view.current == Some(Choice::Show(StagePick::Front)),
            7..=10 => !name.is_empty() && view.current == Some(Choice::Show(StagePick::One(StageSource::Program(name.to_owned())))),
            _ => false,
        };
        let key = if number == crate::background::CHOOSE { view.switch_keys.as_str() } else { key(number) };
        if name.is_empty() {
            card(ui, r, SUNK);
            ui.painter().text(r.left_center() + vec2(12.0, -1.0), Align2::LEFT_CENTER, format!("Program {} not set", slot + 1), f(13.0), FAINT);
        } else if program(ui, r, name, key, picked) {
            pick = Some(Pick::Hotkey(number));
        }
    }
    pick
}

/// A grey line where a control would be, saying why there is none.
fn note(ui: &Ui, r: Rect, words: &str) {
    let text = ui.painter().layout(words.to_owned(), f(12.5), FAINT, r.width());
    ui.painter().galley(pos2(r.left(), r.center().y - text.size().y / 2.0), text, FAINT);
}

/// One of the output window's programs: its name, its hotkey under it, and a
/// red outline while it is the one shown. Returns true when clicked.
fn program(ui: &Ui, r: Rect, name: &str, key: &str, picked: bool) -> bool {
    let resp = ui.interact(r, ui.scope_id().with(("program", name)), Sense::click());
    let p = ui.painter();
    p.rect(r, R, if resp.hovered() { RAISED } else { PANEL }, Stroke::new(1.0, if picked { ACCENT } else { LINE }), StrokeKind::Inside);
    let mut x = r.left() + 12.0;
    if picked {
        p.circle_filled(pos2(x + 4.0, r.center().y - 7.0), 4.0, ACCENT);
        x += 16.0;
    }
    let name = elide(ui, name, f(13.5), r.right() - 10.0 - x);
    p.text(pos2(x, r.center().y - 8.0), Align2::LEFT_CENTER, name, f(13.5), TEXT);
    p.text(pos2(x, r.center().y + 10.0), Align2::LEFT_CENTER, key, sb(10.0), FAINT);
    resp.clicked()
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

    /// The overlay drawn from `view`, with these pointer events, at this many
    /// pixels to a point.
    pub fn paint(&mut self, view: &View, events: Vec<egui::Event>, pixels_per_point: f32) -> Painted {
        self.paint_with(SIZE, events, pixels_per_point, &mut |ui| draw(ui, view))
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
            Some(Self { window, painter: Painter::new(), place: None, before: HWND::default(), drawn: None, again: false, shown: false })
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

    /// Opens the panel in the middle of `area`, a display's rectangle.
    fn open_on(&mut self, area: RECT, scale: f32, focus: bool) {
        // Never wider than the display.
        let scale = scale.min((area.right - area.left) as f32 * 0.96 / SIZE.x).max(0.5);
        let (wide, high) = ((SIZE.x * scale).round() as i32, (SIZE.y * scale).round() as i32);
        let x = area.left + (area.right - area.left - wide) / 2;
        let y = area.top + (area.bottom - area.top - high) / 2;
        INPUT.with_borrow_mut(Vec::clear);
        self.place = Some(Place { x, y, scale, focus });
        (self.drawn, self.shown, self.before) = (None, false, HWND::default());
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
        let frame = self.painter.paint(view, events, scale);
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
        frame.pick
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
        keys: ["Alt + F10", "Alt + F9", "Alt + F1", "Alt + F8", "Alt + F2", "Alt + F3", "Ctrl + Alt + 1", "Ctrl + Alt + 2", "Ctrl + Alt + 3", "Ctrl + Alt + 4", "Ctrl + Alt + 0", "Alt + Z"].map(String::from).to_vec(),
        problem: None,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The panel as Windows is handed it: a click on a button picks what the
    /// button stands for, the corners are see-through and the rest is not.
    #[test]
    fn the_panel_paints_and_its_buttons_pick() {
        let mut painter = Painter::new();
        painter.still = true;
        let view = sample();
        let frame = painter.paint(&view, Vec::new(), 1.0);
        assert_eq!((frame.width, frame.height), (800, 296));
        assert_eq!(frame.pixels[0].a(), 0, "the corners are rounded off");
        assert_eq!(frame.pixels[150 * 800 + 400].a(), 255);
        // The Take button is the bottom of the Screenshot tile.
        let click = |painter: &mut Painter, at: Pos2| {
            painter.paint(&view, vec![egui::Event::PointerMoved(at)], 1.0);
            painter.paint(&view, vec![egui::Event::PointerButton { pos: at, button: PointerButton::Primary, pressed: true, modifiers: Modifiers::NONE }], 1.0);
            painter.paint(&view, vec![egui::Event::PointerButton { pos: at, button: PointerButton::Primary, pressed: false, modifiers: Modifiers::NONE }], 1.0).pick
        };
        let inner_w = 800.0 - 24.0 - 4.0 * GAP;
        let shot_x = 12.0 + inner_w * 0.51 + 2.0 * GAP + inner_w * 0.075;
        assert_eq!(click(&mut painter, pos2(shot_x, 154.0)), Some(Pick::Hotkey(3)));
        // The second program in the bottom row is fortnite, hotkey 8; the last
        // cell opens the switcher.
        let cells = (800.0 - 24.0 - 24.0 - 5.0 * GAP) / 6.0;
        assert_eq!(click(&mut painter, pos2(24.0 + cells * 1.5 + GAP, 250.0)), Some(Pick::Hotkey(8)));
        assert_eq!(click(&mut painter, pos2(24.0 + cells * 5.5 + 5.0 * GAP, 250.0)), Some(Pick::Hotkey(crate::background::CHOOSE)));
        assert_eq!(click(&mut painter, pos2(20.0, 20.0)), None, "the header is not a button");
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
            // A click on Take, in the window's own pixels, posted as Windows would send it.
            let inner_w = 800.0 - 24.0 - 4.0 * GAP;
            let at = (((12.0 + inner_w * 0.51 + 2.0 * GAP + inner_w * 0.075) as isize) | (154 << 16)) as isize;
            for message in [WM_MOUSEMOVE, WM_LBUTTONDOWN, WM_LBUTTONUP] {
                PostMessageW(Some(overlay.window), message, WPARAM(0), LPARAM(at)).unwrap();
                let mut got = MSG::default();
                while PeekMessageW(&mut got, Some(overlay.window), 0, 0, PM_REMOVE).as_bool() {
                    DispatchMessageW(&got);
                }
                if let Some(pick) = overlay.step(&sample()) {
                    assert_eq!(pick, Pick::Hotkey(3));
                    assert!(!overlay.is_open() && !IsWindowVisible(overlay.window).as_bool(), "a screenshot puts the overlay away first");
                    return;
                }
            }
        }
        panic!("the click did not reach the Take button");
    }
}
