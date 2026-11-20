//! The switcher: Alt + Tab for the output window Discord shares. A row of
//! tiles: the program in front (the listed one, as the output window follows
//! it), what is recorded, every window that can be shown, most recently used
//! first, every display, and pairs of them side by side, the ones used last
//! and "Screen 1 + Screen 2". What is on show is outlined in the accent colour.
//!
//! It opens two ways. With its keys (`hook.rs`): hold the modifier, press one
//! of the two keys, and the selection moves; letting go of the modifier puts
//! the selected tile on show. Or from the overlay or the tray menu, without
//! keys: then it stays until a click or Esc. Either way a click on a tile puts
//! it on show at once. A pair is made with the mouse: + on one tile, then a
//! click on another shows the two side by side, and is remembered.
//!
//! Like the overlay it is a window of the background thread's, painted on the
//! CPU and kept out of capture, so it is in no recording and not in the output
//! window itself. Opened by its keys it never takes the keyboard, nor does a
//! click on it: the game keeps the focus. After a pick it shows for a moment
//! what the output window shows now ("Kaleido Output: Discord").
use crate::{
    kit::*,
    overlay::{Painted, Painter},
};
use eframe::egui::{self, *};
use kaleido_engine::{OpenWindow, StagePick, StageSource, Target};
use std::{
    cell::RefCell,
    collections::HashMap,
    path::{Path, PathBuf},
    sync::mpsc::Receiver,
    time::{Duration, Instant},
};
use windows::{
    Win32::{
        Foundation::{HWND, LPARAM, LRESULT, POINT, RECT, WPARAM},
        Graphics::Gdi::{GetMonitorInfoW, MONITOR_DEFAULTTOPRIMARY, MONITORINFO, MonitorFromWindow},
        UI::{
            HiDpi::{GetDpiForMonitor, MDT_EFFECTIVE_DPI},
            Input::KeyboardAndMouse::{TME_LEAVE, TRACKMOUSEEVENT, TrackMouseEvent, VK_ESCAPE},
            WindowsAndMessaging::*,
        },
    },
    core::w,
};

/// What the output window can be asked to show.
#[derive(Clone, PartialEq, Eq, Debug)]
pub enum Choice {
    /// What is recorded: the output window's other mode.
    Recorded,
    /// Listed programs, and this picked among them.
    Show(StagePick),
}

/// A pick, for the window to carry out: what to show, what to call it in the
/// message that says so, and a pair to remember, as the settings keep it.
#[derive(Clone, PartialEq, Debug)]
pub struct Picked {
    pub choice: Choice,
    pub name: String,
    pub pair: Option<String>,
}

/// The picture on a tile.
#[derive(Clone, PartialEq, Debug)]
pub enum Look {
    Front,
    Recorded,
    /// A program's icon, from its program file; a letter where there is none.
    Icon(Option<PathBuf>),
    Screen,
}

/// What a tile is as one half of a pair: what to show now, and what to
/// remember the pair by. A window's handle means nothing after it closes, so
/// a pair is remembered by its windows' programs.
#[derive(Clone, PartialEq, Debug)]
pub struct Half {
    pub show: StageSource,
    pub keep: StageSource,
}

/// One tile.
#[derive(Clone, PartialEq, Debug)]
pub struct Entry {
    pub choice: Choice,
    /// What it is called: "Discord", "Screen 1", "Discord + Fortnite".
    pub name: String,
    /// Under the name: a window's title, a display's size.
    pub note: String,
    /// A picture for each part: two for a pair.
    pub looks: Vec<Look>,
    /// `Some` for what can be one half of a pair: a window, a display.
    pub half: Option<Half>,
}

/// How a remembered half reads in the settings file: a program's file name
/// ("discord"), or a display counted from 1 ("screen:2"). A program's file
/// name cannot hold a colon.
fn half_text(source: &StageSource) -> Option<String> {
    match source {
        StageSource::Program(program) if !program.is_empty() && !program.contains([':', '+']) => Some(program.clone()),
        StageSource::Display(at) => Some(format!("screen:{}", at + 1)),
        _ => None,
    }
}

fn half_from(text: &str) -> Option<StageSource> {
    let text = text.trim().to_lowercase();
    match text.strip_prefix("screen:") {
        Some(number) => number.parse::<usize>().ok().filter(|number| *number > 0).map(|number| StageSource::Display(number - 1)),
        None => (!text.is_empty()).then_some(StageSource::Program(text)),
    }
}

/// A pair as the settings file keeps it: "discord + fortnite", "screen:1 + screen:2".
pub fn pair_text(one: &StageSource, two: &StageSource) -> Option<String> {
    Some(format!("{} + {}", half_text(one)?, half_text(two)?))
}

pub fn pair_from(text: &str) -> Option<(StageSource, StageSource)> {
    let (one, two) = text.split_once('+')?;
    Some((half_from(one)?, half_from(two)?))
}

/// How many pairs are remembered.
pub const PAIRS: usize = 4;

/// The pairs remembered, with `used` put first, at most `PAIRS` of them.
pub fn remember(pairs: &[String], used: &str) -> Vec<String> {
    std::iter::once(used.to_owned()).chain(pairs.iter().filter(|pair| pair.as_str() != used).cloned()).take(PAIRS).collect()
}

/// What can be shown, as plain data: the windows, front to back, and the
/// displays' sizes, the primary one first.
#[derive(Clone, Default, Debug)]
pub struct Desk {
    pub windows: Vec<OpenWindow>,
    pub screens: Vec<(u32, u32)>,
}

impl Desk {
    pub fn now() -> Self {
        let screens = kaleido_engine::sources().into_iter().filter(|source| matches!(source.target, Target::Display(_))).map(|source| (source.width, source.height)).collect();
        Self { windows: kaleido_engine::open_windows(), screens }
    }
}

/// A program's name when no window of it is open to say: its file name with a capital.
pub fn named(program: &str) -> String {
    let mut letters = program.chars();
    letters.next().map_or(String::new(), |first| first.to_uppercase().chain(letters).collect())
}

/// Every tile, in order: the program in front, what is recorded, the windows
/// (most recently used first), the displays, then the pairs remembered and
/// "Screen 1 + Screen 2" when there are two displays.
pub fn entries(desk: &Desk, pairs: &[String]) -> Vec<Entry> {
    let mut all = vec![
        Entry { choice: Choice::Show(StagePick::Front), name: "Program in front".into(), note: "The listed one you are in".into(), looks: vec![Look::Front], half: None },
        Entry { choice: Choice::Recorded, name: "What is recorded".into(), note: "As in the recording".into(), looks: vec![Look::Recorded], half: None },
    ];
    for window in &desk.windows {
        let note = if window.title == window.name { String::new() } else { window.title.clone() };
        let half = Half { show: StageSource::Window(window.handle), keep: StageSource::Program(window.program.clone()) };
        all.push(Entry { choice: Choice::Show(StagePick::One(StageSource::Window(window.handle))), name: window.name.clone(), note, looks: vec![Look::Icon(window.path.clone())], half: Some(half) });
    }
    for (at, (width, height)) in desk.screens.iter().enumerate() {
        let half = Half { show: StageSource::Display(at), keep: StageSource::Display(at) };
        all.push(Entry { choice: Choice::Show(StagePick::One(StageSource::Display(at))), name: format!("Screen {}", at + 1), note: format!("{width}×{height}"), looks: vec![Look::Screen], half: Some(half) });
    }
    // A half as a tile shows it: a program by an open window of its, a display by its number.
    let part = |source: &StageSource| -> (String, Look, bool) {
        match source {
            StageSource::Program(program) => match desk.windows.iter().find(|window| window.program.starts_with(program.as_str())) {
                Some(window) => (window.name.clone(), Look::Icon(window.path.clone()), true),
                None => (named(program), Look::Icon(None), false),
            },
            StageSource::Display(at) => (format!("Screen {}", at + 1), Look::Screen, *at < desk.screens.len()),
            StageSource::Window(_) => (String::new(), Look::Icon(None), false),
        }
    };
    let mut remembered: Vec<String> = pairs.to_vec();
    let both = "screen:1 + screen:2".to_owned();
    if desk.screens.len() >= 2 && !remembered.contains(&both) {
        remembered.push(both);
    }
    for text in remembered {
        let Some((one, two)) = pair_from(&text) else { continue };
        let ((first, first_look, first_there), (second, second_look, second_there)) = (part(&one), part(&two));
        let note = match (first_there, second_there) {
            (true, true) => "Side by side".to_owned(),
            (false, true) => format!("{first} is not open"),
            (true, false) => format!("{second} is not open"),
            (false, false) => "Neither is open".to_owned(),
        };
        all.push(Entry { choice: Choice::Show(StagePick::Two(one, two)), name: format!("{first} + {second}"), note, looks: vec![first_look, second_look], half: None });
    }
    all
}

/// What a click in the switcher asks for.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Click {
    /// Show this tile, or with one marked by +, the two side by side.
    Pick(usize),
    /// The + on a tile: it is the first of a pair (again: it is not).
    Mark(usize),
    /// Show the next tiles along, or the ones before.
    Scroll(i32),
}

/// The tiles and where the switcher is among them. Plain logic, tested.
#[derive(Clone, Debug)]
pub struct Model {
    pub entries: Vec<Entry>,
    pub selected: usize,
    /// The tile that stands for what the output window shows now.
    pub current: Option<usize>,
    /// The tile + was clicked on: the first of a pair.
    pub marked: Option<usize>,
    /// The first tile in view, when there are more than fit.
    pub first: usize,
    /// Opened by its keys: letting go of the modifier picks.
    pub keys: bool,
}

impl Model {
    /// The selection starts on what is on show.
    pub fn new(entries: Vec<Entry>, current: Option<&Choice>, keys: bool) -> Self {
        let current = current.and_then(|choice| {
            entries.iter().position(|entry| entry.choice == *choice).or_else(|| match choice {
                // A program picked by its hotkey stands for its window nearest the front.
                Choice::Show(StagePick::One(StageSource::Program(name))) => entries.iter().position(|entry| matches!(&entry.half, Some(Half { keep: StageSource::Program(program), .. }) if program.starts_with(name.as_str()))),
                _ => None,
            })
        });
        Self { selected: current.unwrap_or(0), current, marked: None, first: 0, keys, entries }
    }

    /// Moves the selection, round from one end to the other.
    pub fn step(&mut self, by: i32) {
        let count = self.entries.len() as i32;
        if count > 0 {
            self.selected = (self.selected as i32 + by).rem_euclid(count) as usize;
        }
    }

    /// Keeps the selection among the `visible` tiles in view.
    pub fn follow(&mut self, visible: usize) {
        let visible = visible.max(1);
        if self.selected < self.first {
            self.first = self.selected;
        } else if self.selected >= self.first + visible {
            self.first = self.selected + 1 - visible;
        }
        self.first = self.first.min(self.entries.len().saturating_sub(visible));
    }

    /// What showing this tile asks for.
    pub fn picked(&self, at: usize) -> Option<Picked> {
        let entry = self.entries.get(at)?;
        let pair = match &entry.choice {
            Choice::Show(StagePick::Two(one, two)) => pair_text(one, two),
            _ => None,
        };
        Some(Picked { choice: entry.choice.clone(), name: entry.name.clone(), pair })
    }

    /// Two tiles side by side, the first on the left.
    pub fn pair(&self, one: usize, two: usize) -> Option<Picked> {
        let (first, second) = (self.entries.get(one)?, self.entries.get(two)?);
        let (a, b) = (first.half.as_ref()?, second.half.as_ref()?);
        Some(Picked { choice: Choice::Show(StagePick::Two(a.show.clone(), b.show.clone())), name: format!("{} + {}", first.name, second.name), pair: pair_text(&a.keep, &b.keep) })
    }

    /// What a click does: a pick to carry out, or a change in the switcher.
    pub fn click(&mut self, click: Click, visible: usize) -> Option<Picked> {
        match click {
            Click::Pick(at) => match self.marked {
                Some(first) if first == at => {
                    self.marked = None;
                    None
                }
                Some(first) if self.entries.get(at).is_some_and(|entry| entry.half.is_some()) => self.pair(first, at),
                _ => self.picked(at),
            },
            Click::Mark(at) => match self.marked {
                Some(first) if first == at => {
                    self.marked = None;
                    None
                }
                Some(first) => self.pair(first, at),
                None => {
                    self.marked = self.entries.get(at).filter(|entry| entry.half.is_some()).map(|_| at);
                    None
                }
            },
            Click::Scroll(by) => {
                let most = self.entries.len().saturating_sub(visible.max(1)) as i32;
                self.first = (self.first as i32 + by * visible as i32).clamp(0, most) as usize;
                None
            }
        }
    }
}

/// A tile's size in points.
const TILE: Vec2 = vec2(150.0, 112.0);
/// The room an arrow takes at each end of the row, when not every tile fits.
const ARROW: f32 = 24.0;
/// The panel's height in points.
const HIGH: f32 = 12.0 + 26.0 + 8.0 + TILE.y + 8.0 + 18.0 + 12.0;
/// The message after a pick, in points.
pub const TOAST: Vec2 = vec2(440.0, 44.0);

/// How many tiles fit in this many points across.
pub fn fits(width: f32, count: usize) -> usize {
    let each = TILE.x + GAP;
    let all = ((width - 24.0 + GAP) / each).floor().max(1.0) as usize;
    if all >= count { count.max(1) } else { ((width - 24.0 - 2.0 * (ARROW + GAP) + GAP) / each).floor().max(1.0) as usize }
}

/// The panel's size for this many tiles in view out of `count`.
pub fn size(visible: usize, count: usize) -> Vec2 {
    let arrows = if visible < count { 2.0 * (ARROW + GAP) } else { 0.0 };
    vec2(24.0 + visible as f32 * (TILE.x + GAP) - GAP + arrows, HIGH)
}

/// The whole panel for one pass, and what was clicked in it. `icons` gives
/// the picture of a program's icon that has been read.
pub fn draw(root: &mut Ui, model: &Model, visible: usize, hint: &str, icons: &dyn Fn(&Path) -> Option<TextureId>) -> Option<Click> {
    let full = root.ctx().content_rect();
    let ui = &mut root.new_child(UiBuilder::new().max_rect(full));
    ui.set_clip_rect(full);
    ui.painter().rect_filled(full, 10.0, BG);
    let inner = full.shrink(12.0);
    let mut click = None;

    let head = Rect::from_min_size(inner.min, vec2(inner.width(), 26.0));
    let p = ui.painter();
    p.text(head.left_center() + vec2(2.0, -1.0), Align2::LEFT_CENTER, "Kaleido Output", sb(14.0), TEXT);
    p.text(head.right_center() - vec2(2.0, 1.0), Align2::RIGHT_CENTER, "WHAT DISCORD SEES", sb(10.0), FAINT);

    let mut row = Rect::from_min_size(pos2(inner.left(), head.bottom() + 8.0), vec2(inner.width(), TILE.y));
    let count = model.entries.len();
    if visible < count {
        let mut ends = Row(row);
        let (before, after) = (ends.left(ARROW), ends.right(ARROW));
        row = ends.0;
        if model.first > 0 && icon_button(ui, before, "earlier", "\u{E76B}").clicked() {
            click = Some(Click::Scroll(-1));
        }
        if model.first + visible < count && icon_button(ui, after, "later", "\u{E76C}").clicked() {
            click = Some(Click::Scroll(1));
        }
    }
    let mut tiles = Row(row);
    for at in model.first..(model.first + visible).min(count) {
        let r = tiles.left(TILE.x);
        if let Some(asked) = tile(ui, r, model, at, icons) {
            click = Some(asked);
        }
    }

    let foot = Rect::from_min_max(pos2(inner.left(), inner.bottom() - 18.0), inner.max);
    let words = match model.marked.and_then(|at| model.entries.get(at)) {
        Some(first) => format!("Now click what to show beside {} · Esc closes", first.name),
        None => hint.to_owned(),
    };
    let words = elide(ui, &words, f(12.0), foot.width());
    ui.painter().text(foot.left_center(), Align2::LEFT_CENTER, words, f(12.0), DIM);
    click
}

/// One tile: its picture, name and note; lit while the pointer is on it,
/// raised and outlined white while selected, outlined in the accent colour
/// while on show. A + in its corner starts a pair.
fn tile(ui: &Ui, r: Rect, model: &Model, at: usize, icons: &dyn Fn(&Path) -> Option<TextureId>) -> Option<Click> {
    let entry = &model.entries[at];
    let resp = ui.interact(r, ui.scope_id().with(("tile", at)), Sense::click());
    let (selected, current, marked) = (model.selected == at, model.current == Some(at), model.marked == Some(at));
    let p = ui.painter();
    p.rect_filled(r, R, if selected || resp.hovered() { RAISED } else { PANEL });
    if current {
        p.rect_stroke(r, R, Stroke::new(1.5, ACCENT), StrokeKind::Inside);
    } else if selected {
        p.rect_stroke(r, R, Stroke::new(1.5, TEXT), StrokeKind::Inside);
    }
    // The + for a pair takes the top right corner where the pointer is, or on
    // the tile marked; the dot that says "on show" then stands beside it.
    let plus_shown = entry.half.is_some() && (resp.hovered() || marked || ui.rect_contains_pointer(r));
    if current {
        p.circle_filled(pos2(r.right() - if plus_shown { 48.0 } else { 16.0 }, r.top() + 22.0), 4.0, ACCENT);
    }
    // The pictures: one, or two with a + between.
    let mut x = r.left() + 12.0;
    let picture = |x: f32, look: &Look| {
        let at = Rect::from_min_size(pos2(x, r.top() + 12.0), vec2(36.0, 36.0));
        match look {
            Look::Front => drop(p.text(at.center(), Align2::CENTER_CENTER, "\u{E7C4}", icon(26.0), DIM)),
            Look::Recorded => drop(p.text(at.center(), Align2::CENTER_CENTER, ico::VIDEO, icon(26.0), DIM)),
            Look::Screen => drop(p.text(at.center(), Align2::CENTER_CENTER, ico::MONITOR, icon(26.0), DIM)),
            Look::Icon(path) => match path.as_deref().and_then(icons) {
                Some(texture) => drop(p.image(texture, at, Rect::from_min_max(Pos2::ZERO, pos2(1.0, 1.0)), Color32::WHITE)),
                None => {
                    p.rect_filled(at.shrink(2.0), R, SUNK);
                    let letter: String = entry.name.chars().next().map(|first| first.to_uppercase().collect()).unwrap_or_default();
                    p.text(at.center(), Align2::CENTER_CENTER, letter, sb(17.0), DIM);
                }
            },
        }
    };
    for (n, look) in entry.looks.iter().enumerate() {
        if n > 0 {
            p.text(pos2(x + 2.0, r.top() + 30.0), Align2::LEFT_CENTER, "+", sb(16.0), FAINT);
            x += 16.0;
        }
        picture(x, look);
        x += 40.0;
    }
    let wide = r.width() - 24.0;
    p.text(pos2(r.left() + 12.0, r.top() + 66.0), Align2::LEFT_CENTER, elide(ui, &entry.name, sb(13.5), wide), sb(13.5), TEXT);
    p.text(pos2(r.left() + 12.0, r.top() + 86.0), Align2::LEFT_CENTER, elide(ui, &entry.note, f(11.5), wide), f(11.5), DIM);

    let mut asked = resp.clicked().then_some(Click::Pick(at));
    if plus_shown {
        let plus = Rect::from_min_size(pos2(r.right() - 34.0, r.top() + 10.0), vec2(26.0, 24.0));
        let button = ui.interact(plus, ui.scope_id().with(("pair", at)), Sense::click());
        let fill = if marked { ACCENT } else if button.hovered() { LINE } else { SUNK };
        ui.painter().rect_filled(plus, 4.0, fill);
        ui.painter().text(plus.center() - vec2(0.0, 1.0), Align2::CENTER_CENTER, "+", sb(15.0), TEXT);
        if button.on_hover_text("Show beside another: click this, then the other").clicked() {
            asked = Some(Click::Mark(at));
        }
    }
    asked
}

/// The message after a pick: what the output window shows now.
pub fn draw_toast(root: &mut Ui, text: &str) {
    let full = root.ctx().content_rect();
    let ui = &mut root.new_child(UiBuilder::new().max_rect(full));
    ui.painter().rect_filled(full, full.height() / 2.0, RAISED);
    ui.painter().circle_filled(full.left_center() + vec2(20.0, 0.0), 4.0, ACCENT);
    let words = elide(ui, text, sb(13.5), full.width() - 52.0);
    ui.painter().text(full.left_center() + vec2(34.0, -1.0), Align2::LEFT_CENTER, words, sb(13.5), TEXT);
}

thread_local! {
    /// What the switcher's window was told, for `Switcher::step` to take in.
    static INPUT: RefCell<Vec<Input>> = const { RefCell::new(Vec::new()) };
}

/// Mouse and keyboard, as the switcher's window hears them: in its pixels.
enum Input {
    Move(i32, i32),
    Button(i32, i32, bool),
    Gone,
    Escape,
    /// Another window was brought up.
    Away,
}

/// Windows' "the pointer has left", which the windows crate keeps with the common controls.
const WM_MOUSELEAVE: u32 = 0x02A3;

unsafe extern "system" fn handle(window: HWND, message: u32, wparam: WPARAM, lparam: LPARAM) -> LRESULT {
    let (x, y) = ((lparam.0 & 0xFFFF) as u16 as i16 as i32, ((lparam.0 >> 16) & 0xFFFF) as u16 as i16 as i32);
    let input = match message {
        WM_MOUSEMOVE => {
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

/// Where the switcher shows: the display's rectangle, and its pixels to a point.
#[derive(Clone, Copy)]
struct Place {
    area: RECT,
    scale: f32,
    /// Take the keyboard: opened from the overlay or the tray, not by the keys,
    /// and not in a test.
    focus: bool,
}

/// What became of the open switcher.
#[derive(Clone, PartialEq, Debug)]
pub enum Done {
    Picked(Picked),
    /// Closed with nothing picked.
    Closed,
}

/// How long the message after a pick stays.
const TOAST_FOR: Duration = Duration::from_millis(1800);

/// The switcher's window. The thread that makes it must hand out its window
/// messages and call `step` often.
pub struct Switcher {
    window: HWND,
    painter: Painter,
    /// Each program's icon, by its program file, once read; `None` where it has none.
    icons: HashMap<PathBuf, Option<TextureHandle>>,
    /// Icons being read on a thread of their own.
    reading: Option<Receiver<(PathBuf, Option<ColorImage>)>>,
    model: Option<Model>,
    place: Option<Place>,
    hint: String,
    /// The window in front before the switcher took the keyboard.
    before: HWND,
    /// The panel must be painted again.
    dirty: bool,
    again: bool,
    shown: bool,
    /// The message after a pick, and since when it shows.
    toast: Option<(String, Instant)>,
}

impl Switcher {
    /// Makes the switcher, hidden. `None` on a Windows that cannot keep a
    /// window out of what is captured: a switcher that ends up in the
    /// recording, or in the output window it switches, is worse than none.
    pub fn new() -> Option<Self> {
        unsafe {
            let cursor = LoadCursorW(None, IDC_ARROW).unwrap_or_default();
            RegisterClassW(&WNDCLASSW { lpfnWndProc: Some(handle), lpszClassName: w!("KaleidoSwitcher"), hCursor: cursor, ..Default::default() });
            // Not activated by a click: the game keeps the keyboard.
            let style = WS_EX_LAYERED | WS_EX_TOPMOST | WS_EX_TOOLWINDOW | WS_EX_NOACTIVATE;
            // Made layered after the affinity, which Windows 10 refuses an empty layered window.
            let window = CreateWindowExW(style & !WS_EX_LAYERED, w!("KaleidoSwitcher"), w!("Kaleido switcher"), WS_POPUP, -32000, -32000, 1, 1, None, None, None, None).ok()?;
            let kept_out = SetWindowDisplayAffinity(window, WDA_EXCLUDEFROMCAPTURE);
            SetWindowLongW(window, GWL_EXSTYLE, style.0 as i32);
            if kept_out.is_err() {
                let _ = DestroyWindow(window);
                return None;
            }
            Some(Self { window, painter: Painter::new(), icons: HashMap::new(), reading: None, model: None, place: None, hint: String::new(), before: HWND::default(), dirty: false, again: false, shown: false, toast: None })
        }
    }

    pub fn is_open(&self) -> bool {
        self.model.is_some()
    }

    /// Opened by its keys, so that letting go of the modifier picks.
    pub fn by_keys(&self) -> bool {
        self.model.as_ref().is_some_and(|model| model.keys)
    }

    /// The display in front, and its scale.
    fn front_display() -> (RECT, f32) {
        unsafe {
            let display = MonitorFromWindow(GetForegroundWindow(), MONITOR_DEFAULTTOPRIMARY);
            let mut info = MONITORINFO { cbSize: size_of::<MONITORINFO>() as u32, ..Default::default() };
            let _ = GetMonitorInfoW(display, &mut info);
            let (mut dpi, mut unused) = (96, 96);
            let _ = GetDpiForMonitor(display, MDT_EFFECTIVE_DPI, &mut dpi, &mut unused);
            (info.rcMonitor, dpi as f32 / 96.0)
        }
    }

    /// Opens over the display in front. `keys` is how far the keys that
    /// opened it moved the selection; `None` for a click in the overlay or
    /// the tray menu, which takes the keyboard so Esc and a click elsewhere
    /// close it. `hint` says how it is worked.
    pub fn open(&mut self, entries: Vec<Entry>, current: Option<&Choice>, keys: Option<i32>, hint: String) {
        let (area, scale) = Self::front_display();
        let before = unsafe { GetForegroundWindow() };
        self.open_on(entries, current, keys, hint, area, scale, keys.is_none());
        self.before = before;
    }

    fn open_on(&mut self, entries: Vec<Entry>, current: Option<&Choice>, keys: Option<i32>, hint: String, area: RECT, scale: f32, focus: bool) {
        let mut model = Model::new(entries, current, keys.is_some());
        model.step(keys.unwrap_or(0));
        self.read_icons(&model.entries);
        INPUT.with_borrow_mut(Vec::clear);
        self.model = Some(model);
        self.place = Some(Place { area, scale, focus });
        self.toast = None;
        self.hint = hint;
        (self.dirty, self.shown, self.before) = (true, false, HWND::default());
        unsafe {
            // Clicks are its own again, after a message that let them through.
            SetWindowLongW(self.window, GWL_EXSTYLE, (WS_EX_LAYERED | WS_EX_TOPMOST | WS_EX_TOOLWINDOW | WS_EX_NOACTIVATE).0 as i32);
        }
    }

    /// Reads the icons not yet read, on a thread of its own: the shell can
    /// take a while over a program file it has not seen before.
    fn read_icons(&mut self, entries: &[Entry]) {
        let wanted: Vec<PathBuf> = entries.iter().flat_map(|entry| &entry.looks).filter_map(|look| if let Look::Icon(Some(path)) = look { Some(path.clone()) } else { None }).filter(|path| !self.icons.contains_key(path)).collect();
        if wanted.is_empty() {
            return;
        }
        let (give, take) = std::sync::mpsc::channel();
        let _ = std::thread::Builder::new().name("kaleido-icons".into()).spawn(move || {
            for path in wanted {
                let image = crate::win::program_icon(&path, 64).map(|(width, height, rgba)| ColorImage::from_rgba_premultiplied([width, height], &rgba));
                if give.send((path, image)).is_err() {
                    return;
                }
            }
        });
        self.reading = Some(take);
    }

    /// What the keys said, while it is open.
    pub fn said(&mut self, said: crate::hook::Said) -> Option<Done> {
        use crate::hook::Said;
        let model = self.model.as_mut()?;
        match said {
            Said::Open(by) | Said::Move(by) => {
                model.step(by);
                model.keys = true;
                self.dirty = true;
                None
            }
            Said::Commit => {
                let picked = model.picked(model.selected);
                self.close(false);
                Some(picked.map_or(Done::Closed, Done::Picked))
            }
            Said::Cancel => {
                self.close(true);
                Some(Done::Closed)
            }
        }
    }

    /// Puts the switcher away. `give_back` hands the keyboard back to the
    /// window that had it, unless the user has gone to another one meanwhile.
    pub fn close(&mut self, give_back: bool) {
        unsafe {
            if give_back && GetForegroundWindow() == self.window && !self.before.is_invalid() {
                let _ = SetForegroundWindow(self.before);
            }
            let _ = ShowWindow(self.window, SW_HIDE);
        }
        self.model = None;
        self.shown = false;
    }

    /// Says for a moment what the output window shows now, at the top of the
    /// display in front. Clicks go through it.
    pub fn say(&mut self, text: String) {
        if self.is_open() {
            self.close(true);
        }
        let (area, scale) = Self::front_display();
        self.say_on(text, area, scale);
    }

    fn say_on(&mut self, text: String, area: RECT, scale: f32) {
        self.place = Some(Place { area, scale, focus: false });
        self.toast = Some((text, Instant::now()));
        self.dirty = true;
        self.shown = false;
        unsafe {
            SetWindowLongW(self.window, GWL_EXSTYLE, (WS_EX_LAYERED | WS_EX_TOPMOST | WS_EX_TOOLWINDOW | WS_EX_NOACTIVATE | WS_EX_TRANSPARENT).0 as i32);
        }
    }

    /// Takes in what the window heard and the icons read, paints the panel
    /// again if anything changed, and returns what became of it.
    pub fn step(&mut self) -> Option<Done> {
        if let Some((_, since)) = &self.toast {
            if since.elapsed() > TOAST_FOR {
                self.toast = None;
                unsafe {
                    let _ = ShowWindow(self.window, SW_HIDE);
                }
                self.shown = false;
            }
        }
        if let Some(reading) = &self.reading {
            for (path, image) in reading.try_iter() {
                let texture = image.map(|image| self.painter.ctx().load_texture(path.display().to_string(), image, TextureOptions::LINEAR));
                self.icons.insert(path, texture);
                self.dirty = true;
            }
        }
        let place = self.place?;
        if let Some((text, _)) = self.toast.clone() {
            self.paint_toast(&text, place);
            return None;
        }
        let model = self.model.as_mut()?;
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
                // Opened by its keys it never had the keyboard: only a click-opened one goes.
                Input::Away if place.focus => leave = leave.or(Some(false)),
                Input::Away => {}
            }
        }
        if let Some(give_back) = leave {
            self.close(give_back);
            return Some(Done::Closed);
        }
        let width = (place.area.right - place.area.left) as f32 / place.scale * 0.94;
        let visible = fits(width, model.entries.len());
        model.follow(visible);
        if self.shown && events.is_empty() && !self.dirty && !self.again {
            return None;
        }
        let panel = size(visible, model.entries.len());
        let icons = &self.icons;
        let lookup = |path: &Path| icons.get(path).and_then(|texture| texture.as_ref().map(TextureHandle::id));
        let hint = self.hint.clone();
        let snapshot = model.clone();
        let frame: Painted<Click> = self.painter.paint_with(panel, events, place.scale, &mut |ui| draw(ui, &snapshot, visible, &hint, &lookup));
        (self.again, self.dirty) = (frame.again, false);
        let model = self.model.as_mut()?;
        let picked = frame.pick.and_then(|click| {
            let picked = model.click(click, visible);
            self.dirty = true;
            picked
        });
        let (x, y) = (place.area.left + ((place.area.right - place.area.left) - frame.width as i32) / 2, place.area.top + ((place.area.bottom - place.area.top) - frame.height as i32) / 2);
        unsafe {
            crate::overlay::show(self.window, POINT { x, y }, &frame);
            if !self.shown {
                let _ = SetWindowPos(self.window, Some(HWND_TOPMOST), 0, 0, 0, 0, SWP_NOMOVE | SWP_NOSIZE | SWP_SHOWWINDOW | SWP_NOACTIVATE);
                if place.focus {
                    let _ = SetForegroundWindow(self.window);
                }
                self.shown = true;
            }
        }
        picked.map(|picked| {
            self.close(true);
            Done::Picked(picked)
        })
    }

    /// Paints the message after a pick, once.
    fn paint_toast(&mut self, text: &str, place: Place) {
        if self.shown && !self.dirty {
            return;
        }
        let frame: Painted<()> = self.painter.paint_with(TOAST, Vec::new(), place.scale, &mut |ui| {
            draw_toast(ui, text);
            None
        });
        self.dirty = false;
        let area = place.area;
        let (x, y) = (area.left + ((area.right - area.left) - frame.width as i32) / 2, area.top + (area.bottom - area.top) / 10);
        unsafe {
            crate::overlay::show(self.window, POINT { x, y }, &frame);
            let _ = SetWindowPos(self.window, Some(HWND_TOPMOST), 0, 0, 0, 0, SWP_NOMOVE | SWP_NOSIZE | SWP_SHOWWINDOW | SWP_NOACTIVATE);
        }
        self.shown = true;
    }
}

impl Drop for Switcher {
    fn drop(&mut self) {
        unsafe {
            let _ = DestroyWindow(self.window);
        }
    }
}

/// A made-up desktop for tests: Discord, Fortnite, Spotify and a browser,
/// and two displays.
#[cfg(test)]
pub fn sample_desk() -> Desk {
    let window = |handle: isize, program: &str, name: &str, title: &str| OpenWindow { handle, title: title.into(), program: program.into(), name: name.into(), path: Some(PathBuf::from(format!("C:\\Apps\\{program}.exe"))) };
    Desk {
        windows: vec![
            window(11, "fortniteclient-win64-shipping", "Fortnite", "Fortnite"),
            window(12, "discord", "Discord", "#general | Friends - Discord"),
            window(13, "spotify", "Spotify", "Spotify Premium"),
            window(14, "chrome", "Google Chrome", "Patch notes - Google Chrome"),
        ],
        screens: vec![(2560, 1440), (2560, 1440)],
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn program(name: &str) -> StageSource {
        StageSource::Program(name.into())
    }

    #[test]
    fn pairs_are_kept_as_words_and_read_back() {
        assert_eq!(pair_text(&program("discord"), &program("fortnite")).as_deref(), Some("discord + fortnite"));
        assert_eq!(pair_text(&StageSource::Display(0), &StageSource::Display(1)).as_deref(), Some("screen:1 + screen:2"));
        assert_eq!(pair_text(&StageSource::Window(7), &program("discord")), None, "a window is kept by its program");
        assert_eq!(pair_from("spotify + discord"), Some((program("spotify"), program("discord"))));
        assert_eq!(pair_from(" Screen:2+fortnite "), Some((StageSource::Display(1), program("fortnite"))));
        assert_eq!(pair_from("screen:0 + discord"), None, "screens count from 1");
        assert_eq!(pair_from("discord"), None);
        assert_eq!(pair_from(" + discord"), None);
    }

    #[test]
    fn the_pair_used_goes_first_and_only_a_few_are_kept() {
        let kept = vec!["a + b".to_owned(), "c + d".to_owned(), "e + f".to_owned(), "g + h".to_owned()];
        assert_eq!(remember(&kept, "c + d"), ["c + d", "a + b", "e + f", "g + h"]);
        assert_eq!(remember(&kept, "x + y"), ["x + y", "a + b", "c + d", "e + f"], "the oldest goes");
        assert_eq!(remember(&[], "x + y"), ["x + y"]);
    }

    #[test]
    fn the_tiles_are_the_front_what_is_recorded_windows_screens_and_pairs() {
        let pairs = vec!["discord + fortnite".to_owned(), "spotify + discord".to_owned(), "steam + discord".to_owned()];
        let tiles = entries(&sample_desk(), &pairs);
        let names: Vec<&str> = tiles.iter().map(|entry| entry.name.as_str()).collect();
        assert_eq!(names, ["Program in front", "What is recorded", "Fortnite", "Discord", "Spotify", "Google Chrome", "Screen 1", "Screen 2", "Discord + Fortnite", "Spotify + Discord", "Steam + Discord", "Screen 1 + Screen 2"]);
        assert_eq!(tiles[3].note, "#general | Friends - Discord");
        assert_eq!(tiles[3].choice, Choice::Show(StagePick::One(StageSource::Window(12))), "a window tile shows that very window");
        assert_eq!(tiles[8].choice, Choice::Show(StagePick::Two(program("discord"), program("fortnite"))));
        assert_eq!(tiles[8].note, "Side by side");
        assert_eq!(tiles[10].note, "Steam is not open");
        assert_eq!(tiles[11].choice, Choice::Show(StagePick::Two(StageSource::Display(0), StageSource::Display(1))));
        // With one display there is no Screen 1 + Screen 2, unless the user made it.
        let one = Desk { screens: vec![(1920, 1080)], ..sample_desk() };
        assert!(!entries(&one, &[]).iter().any(|entry| entry.name == "Screen 1 + Screen 2"));
    }

    #[test]
    fn the_selection_starts_on_what_is_on_show_and_goes_round() {
        let tiles = entries(&sample_desk(), &[]);
        let count = tiles.len();
        let shown = Choice::Show(StagePick::One(StageSource::Window(12)));
        let mut model = Model::new(tiles.clone(), Some(&shown), true);
        assert_eq!((model.current, model.selected), (Some(3), 3));
        model.step(1);
        assert_eq!(model.selected, 4);
        model.step(-5);
        assert_eq!(model.selected, count - 1, "round from the first to the last");
        model.step(1);
        assert_eq!(model.selected, 0);
        // A program picked by its hotkey is its window's tile.
        let by_hotkey = Choice::Show(StagePick::One(program("fortnite")));
        assert_eq!(Model::new(tiles.clone(), Some(&by_hotkey), true).current, Some(2));
        assert_eq!(Model::new(tiles.clone(), Some(&Choice::Recorded), true).current, Some(1));
        assert_eq!(Model::new(tiles, None, true).current, None, "the output window is off");
    }

    #[test]
    fn a_click_picks_and_plus_then_a_click_makes_a_pair() {
        let mut model = Model::new(entries(&sample_desk(), &[]), None, false);
        let picked = model.click(Click::Pick(4), 5).unwrap();
        assert_eq!(picked, Picked { choice: Choice::Show(StagePick::One(StageSource::Window(13))), name: "Spotify".into(), pair: None });
        // + on Discord, then a click on Fortnite: Discord on the left.
        assert_eq!(model.click(Click::Mark(3), 5), None);
        assert_eq!(model.marked, Some(3));
        let pair = model.click(Click::Pick(2), 5).unwrap();
        assert_eq!(pair.choice, Choice::Show(StagePick::Two(StageSource::Window(12), StageSource::Window(11))));
        assert_eq!(pair.name, "Discord + Fortnite");
        assert_eq!(pair.pair.as_deref(), Some("discord + fortniteclient-win64-shipping"), "remembered by the programs");
        // + twice on one tile takes it back; the program in front cannot be half of a pair.
        let mut model = Model::new(entries(&sample_desk(), &[]), None, false);
        model.click(Click::Mark(6), 5);
        assert_eq!(model.click(Click::Mark(6), 5), None);
        assert_eq!(model.marked, None);
        model.click(Click::Mark(0), 5);
        assert_eq!(model.marked, None, "not half of a pair");
        // Marked, a click on a tile that cannot be half of a pair picks it alone.
        model.click(Click::Mark(6), 5);
        assert_eq!(model.click(Click::Pick(1), 5).map(|picked| picked.choice), Some(Choice::Recorded));
        // A remembered pair, picked, is remembered again.
        let mut model = Model::new(entries(&sample_desk(), &["spotify + discord".into()]), None, false);
        let at = model.entries.iter().position(|entry| entry.name == "Spotify + Discord").unwrap();
        assert_eq!(model.click(Click::Pick(at), 5).and_then(|picked| picked.pair).as_deref(), Some("spotify + discord"));
    }

    #[test]
    fn the_row_follows_the_selection_and_scrolls() {
        let mut model = Model::new(entries(&sample_desk(), &[]), None, true);
        let count = model.entries.len();
        model.selected = 6;
        model.follow(4);
        assert_eq!(model.first, 3, "the selection is the last in view");
        model.selected = 1;
        model.follow(4);
        assert_eq!(model.first, 1);
        model.click(Click::Scroll(1), 4);
        assert_eq!(model.first, 5.min(count - 4));
        model.click(Click::Scroll(-1), 4);
        assert_eq!(model.first, 1);
        model.click(Click::Scroll(-1), 4);
        assert_eq!(model.first, 0, "not before the first");
        assert_eq!(fits(10_000.0, count), count, "all fit: no arrows");
        assert!(fits(700.0, count) < count);
        assert!(size(fits(700.0, count), count).x <= 700.0);
    }

    /// The window itself, off every display and without taking the keyboard:
    /// kept out of capture, above other windows, never activated by a click,
    /// and a click posted to it picks the tile and closes it.
    #[test]
    fn the_switcher_window_is_kept_out_of_capture_and_hears_clicks() {
        let mut switcher = Switcher::new().expect("this Windows can keep a window out of capture");
        switcher.painter.still = true;
        let away = RECT { left: -32000, top: -32000, right: -32000 + 1920, bottom: -32000 + 1080 };
        switcher.open_on(entries(&sample_desk(), &[]), None, Some(1), "Let go of Win to show it".into(), away, 1.0, false);
        assert_eq!(switcher.step(), None);
        unsafe {
            assert!(IsWindowVisible(switcher.window).as_bool());
            let mut kept_out = 0;
            GetWindowDisplayAffinity(switcher.window, &mut kept_out).unwrap();
            assert_eq!(kept_out, WDA_EXCLUDEFROMCAPTURE.0, "the switcher must not be recorded, nor be in the output window");
            let style = GetWindowLongW(switcher.window, GWL_EXSTYLE) as u32;
            for needed in [WS_EX_TOPMOST, WS_EX_TOOLWINDOW, WS_EX_LAYERED, WS_EX_NOACTIVATE] {
                assert!(style & needed.0 != 0);
            }
            assert_ne!(GetForegroundWindow(), switcher.window, "the test must not take the keyboard");
            // The third tile, Fortnite's window, in the window's own pixels.
            let (x, y) = (12.0 + 2.0 * (TILE.x + GAP) + TILE.x / 2.0, 12.0 + 26.0 + 8.0 + 30.0);
            let at = ((x as isize) | ((y as isize) << 16)) as isize;
            for message in [WM_MOUSEMOVE, WM_LBUTTONDOWN, WM_LBUTTONUP] {
                PostMessageW(Some(switcher.window), message, WPARAM(0), LPARAM(at)).unwrap();
                let mut got = MSG::default();
                while PeekMessageW(&mut got, Some(switcher.window), 0, 0, PM_REMOVE).as_bool() {
                    DispatchMessageW(&got);
                }
                if let Some(done) = switcher.step() {
                    assert_eq!(done, Done::Picked(Picked { choice: Choice::Show(StagePick::One(StageSource::Window(11))), name: "Fortnite".into(), pair: None }));
                    assert!(!switcher.is_open() && !IsWindowVisible(switcher.window).as_bool(), "a pick puts the switcher away");
                    // Then the message, through which clicks go.
                    switcher.say_on("Kaleido Output: Fortnite".into(), away, 1.0);
                    assert_eq!(switcher.step(), None);
                    assert!(IsWindowVisible(switcher.window).as_bool());
                    assert!(GetWindowLongW(switcher.window, GWL_EXSTYLE) as u32 & WS_EX_TRANSPARENT.0 != 0);
                    return;
                }
            }
        }
        panic!("the click did not reach the tile");
    }

    /// Keys that move and let go, as the hook hands them on.
    #[test]
    fn the_keys_move_the_selection_and_letting_go_picks() {
        use crate::hook::Said;
        let mut switcher = Switcher::new().unwrap();
        let away = RECT { left: -32000, top: -32000, right: -32000 + 1920, bottom: -32000 + 1080 };
        let shown = Choice::Show(StagePick::One(StageSource::Window(12)));
        // Opened by P with Discord on show: Spotify is selected.
        switcher.open_on(entries(&sample_desk(), &[]), Some(&shown), Some(1), String::new(), away, 1.0, false);
        assert_eq!(switcher.model.as_ref().unwrap().selected, 4);
        assert_eq!(switcher.said(Said::Move(1)), None);
        assert_eq!(switcher.said(Said::Move(-1)), None);
        assert_eq!(switcher.said(Said::Commit), Some(Done::Picked(Picked { choice: Choice::Show(StagePick::One(StageSource::Window(13))), name: "Spotify".into(), pair: None })));
        assert!(!switcher.is_open());
        switcher.open_on(entries(&sample_desk(), &[]), Some(&shown), Some(-1), String::new(), away, 1.0, false);
        assert_eq!(switcher.said(Said::Cancel), Some(Done::Closed));
        assert_eq!(switcher.said(Said::Commit), None, "closed: nothing to pick");
    }
}
