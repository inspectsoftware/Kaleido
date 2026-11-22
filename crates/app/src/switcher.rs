//! The switcher: Alt + Tab for the output window Discord shares, laid out as
//! concept 07 lays it: a panel of cards, each with a still of what it shows.
//! "Follow me" (the output window shows the listed program you are in, and
//! follows you to the next), "Same as recording" (it shows what Kaleido
//! records), every window that can be shown, most recently used first, every
//! display, and pairs of them side by side, the ones used last and "Screen 1 +
//! Screen 2". What is on show is marked On air.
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
    kit::{self, bold, f, sb},
    overlay::{Painted, Painter},
    wall::{CHIP, DIM as W_DIM, FNT, INK, LIT, SOFT, TXT, al, caps, caps_w, edge, glow, glyph, ico as w_ico, rrect, text, wid},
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
        Graphics::Gdi::*,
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
    /// These windows' programs and displays, whichever the user is in shown:
    /// the output window follows the user from one to another, never two at once.
    Follow(Vec<StageSource>),
}

/// A pick, for the window to carry out: what to show, what to call it in the
/// message that says so, and a pair to remember, as the settings keep it.
#[derive(Clone, PartialEq, Debug)]
pub struct Picked {
    pub choice: Choice,
    pub name: String,
    pub pair: Option<String>,
    /// For which mode it was picked: 0 what Discord sees, 1 what instant
    /// replay captures, 2 what recording captures.
    pub mode: usize,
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
    /// For a display: the programs with a window on it, each of which can be
    /// muted for the stream from its card.
    pub programs: Vec<String>,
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
    /// The programs with a window on each screen.
    pub on_screens: Vec<Vec<String>>,
}

impl Desk {
    pub fn now() -> Self {
        let screens: Vec<(u32, u32)> = kaleido_engine::sources().into_iter().filter(|source| matches!(source.target, Target::Display(_))).map(|source| (source.width, source.height)).collect();
        let on_screens = (0..screens.len()).map(kaleido_engine::programs_on_display).collect();
        Self { windows: kaleido_engine::open_windows(), screens, on_screens }
    }
}

/// A program's name when no window of it is open to say: its file name with a capital.
pub fn named(program: &str) -> String {
    let mut letters = program.chars();
    letters.next().map_or(String::new(), |first| first.to_uppercase().chain(letters).collect())
}

/// Every card, in order: Follow me, Same as recording, the windows (most
/// recently used first), then the displays. Never two side by side: that
/// halves the picture each gets, and Discord's quality with it (the owner,
/// 2026-11-21). Follow me is how the output window goes from one program to
/// another. `pairs` is kept for a pair picked before.
pub fn entries(desk: &Desk, _pairs: &[String]) -> Vec<Entry> {
    let mut all = vec![
        // The two that are not one window: what they do, in the words the owner asked for (2026-11-21).
        Entry { choice: Choice::Show(StagePick::Front), name: "Follow me".into(), note: "The listed program you are in".into(), looks: vec![Look::Front], half: None, programs: Vec::new() },
        Entry { choice: Choice::Recorded, name: "Same as recording".into(), note: "Whatever Kaleido records".into(), looks: vec![Look::Recorded], half: None, programs: Vec::new() },
    ];
    for window in &desk.windows {
        let note = if window.title == window.name { String::new() } else { window.title.clone() };
        let half = Half { show: StageSource::Window(window.handle), keep: StageSource::Program(window.program.clone()) };
        all.push(Entry { choice: Choice::Show(StagePick::One(StageSource::Window(window.handle))), name: window.name.clone(), note, looks: vec![Look::Icon(window.path.clone())], half: Some(half), programs: Vec::new() });
    }
    for (at, (width, height)) in desk.screens.iter().enumerate() {
        let half = Half { show: StageSource::Display(at), keep: StageSource::Display(at) };
        all.push(Entry { choice: Choice::Show(StagePick::One(StageSource::Display(at))), name: format!("Screen {}", at + 1), note: format!("{width}×{height}"), looks: vec![Look::Screen], half: Some(half), programs: desk.on_screens.get(at).cloned().unwrap_or_default() });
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
    /// Pick for this mode: 0 what Discord sees, 1 instant replay, 2 recording.
    Mode(usize),
    /// Put a window in the set to follow, or take it out (Ctrl + click, or its +).
    Choose(usize),
    /// Follow the windows in the set: the one in front is shown.
    Follow,
    /// Mute a program for the stream, or hear it again (its speaker).
    Mute(usize),
    /// The same for one of the programs on a screen: the card, then the program's place.
    MuteOn(usize, usize),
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
    /// The mode a pick is for: 0 what Discord sees, 1 instant replay, 2 recording.
    pub mode: usize,
    /// Every card, and which stood for what Discord sees: instant replay and
    /// recording are offered the windows and displays among them.
    pub all: Vec<Entry>,
    pub all_current: Option<usize>,
    /// The windows put in the set to follow, by their place in `entries`.
    pub chosen: Vec<usize>,
    /// Ctrl is held: a click puts a window in the set instead of showing it.
    pub ctrl: bool,
    /// The programs muted for the stream.
    pub muted: Vec<String>,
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
        Self { selected: current.unwrap_or(0), current, marked: None, first: 0, keys, mode: 0, all: entries.clone(), all_current: current, chosen: Vec::new(), ctrl: false, muted: Vec::new(), entries }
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
        Some(Picked { choice: entry.choice.clone(), name: entry.name.clone(), pair, mode: self.mode })
    }

    /// What a card stands for in a set to follow: a window's program, or a
    /// display. Only in the output's mode.
    pub fn followable(&self, at: usize) -> Option<StageSource> {
        match &self.entries.get(at)?.half {
            Some(Half { keep: keep @ (StageSource::Program(_) | StageSource::Display(_)), .. }) if self.mode == 0 && *keep != StageSource::Program(String::new()) => Some(keep.clone()),
            _ => None,
        }
    }

    /// A window card's program, which can be muted for the stream.
    pub fn program(&self, at: usize) -> Option<&str> {
        match &self.entries.get(at)?.half {
            Some(Half { keep: StageSource::Program(program), .. }) if !program.is_empty() => Some(program),
            _ => None,
        }
    }

    /// The program a mute click is for: a window's, or one on a screen.
    pub fn muting(&self, click: Click) -> Option<String> {
        match click {
            Click::Mute(at) => self.program(at).map(str::to_owned),
            Click::MuteOn(at, k) => self.entries.get(at)?.programs.get(k).cloned(),
            _ => None,
        }
    }

    /// Whether a program is muted for the stream.
    pub fn is_muted(&self, program: &str) -> bool {
        self.muted.iter().any(|muted| !muted.is_empty() && program.starts_with(muted.as_str()))
    }

    /// Follow the set chosen: its windows' programs and its displays, each once.
    pub fn follow_chosen(&self) -> Option<Picked> {
        let mut set: Vec<StageSource> = Vec::new();
        let mut names: Vec<&str> = Vec::new();
        for &at in &self.chosen {
            if let Some(source) = self.followable(at).filter(|source| !set.contains(source)) {
                set.push(source);
                names.push(&self.entries[at].name);
            }
        }
        (!set.is_empty()).then(|| Picked { choice: Choice::Follow(set), name: format!("whichever you are in of {}", names.join(", ")), pair: None, mode: 0 })
    }

    /// Two tiles side by side, the first on the left.
    pub fn pair(&self, one: usize, two: usize) -> Option<Picked> {
        let (first, second) = (self.entries.get(one)?, self.entries.get(two)?);
        let (a, b) = (first.half.as_ref()?, second.half.as_ref()?);
        Some(Picked { choice: Choice::Show(StagePick::Two(a.show.clone(), b.show.clone())), name: format!("{} + {}", first.name, second.name), pair: pair_text(&a.keep, &b.keep), mode: self.mode })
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
            Click::Mode(mode) => {
                self.mode = mode;
                (self.entries, self.current) = match mode {
                    0 => (self.all.clone(), self.all_current),
                    _ => (self.all.iter().filter(|entry| entry.half.is_some()).cloned().collect(), None),
                };
                (self.selected, self.first, self.marked) = (self.current.unwrap_or(0), 0, None);
                self.chosen.clear();
                None
            }
            Click::Choose(at) => {
                if self.followable(at).is_some() {
                    match self.chosen.iter().position(|&was| was == at) {
                        Some(there) => drop(self.chosen.remove(there)),
                        None => self.chosen.push(at),
                    }
                }
                None
            }
            Click::Follow => self.follow_chosen(),
            // The window carries a mute out; the switcher only shows it at once.
            Click::Mute(at) | Click::MuteOn(at, _) => {
                if let Some(program) = self.muting(click) {
                    match self.muted.iter().position(|muted| program.starts_with(muted.as_str())) {
                        Some(there) => drop(self.muted.remove(there)),
                        None => self.muted.push(program),
                    }
                }
                let _ = at;
                None
            }
            Click::Scroll(by) => {
                let most = self.entries.len().saturating_sub(visible.max(1)) as i32;
                self.first = (self.first as i32 + by * visible as i32).clamp(0, most) as usize;
                None
            }
        }
    }
}

/// Whether a + on a card makes a pair. Off: see `entries`.
const PAIRS_OFFERED: bool = false;

/// A card's size in points: a 16:9 picture, the name and a note under it.
const CELL: Vec2 = vec2(244.0, 196.0);
/// The picture's height on a card.
const PICTURE: f32 = 128.0;
/// Room round the cards, and between them.
const PAD: f32 = 24.0;
const SPACE: f32 = 14.0;
/// The header above the cards and the line of hints under them.
const HEAD: f32 = 82.0;
const FOOT: f32 = 58.0;
/// At most this many cards across, and rows of them.
const MOST_ACROSS: usize = 6;
const MOST_ROWS: usize = 3;
/// The message after a pick, in points.
pub const TOAST: Vec2 = vec2(480.0, 48.0);

/// How many cards go across a panel at most `width` points wide.
pub fn columns(width: f32) -> usize {
    (((width - 2.0 * PAD + SPACE) / (CELL.x + SPACE)).floor() as usize).clamp(1, MOST_ACROSS)
}

/// How many cards fit at once in a panel at most `width` points wide, out of `count`.
pub fn fits(width: f32, count: usize) -> usize {
    (columns(width) * MOST_ROWS).min(count.max(1))
}

/// The panel's size for `visible` cards in view, at most `width` points wide.
pub fn size(width: f32, visible: usize) -> Vec2 {
    let across = columns(width).min(visible.max(1));
    let rows = visible.max(1).div_ceil(across);
    vec2(2.0 * PAD + across as f32 * (CELL.x + SPACE) - SPACE, HEAD + rows as f32 * (CELL.y + SPACE) - SPACE + FOOT)
}

/// Where the `k`th card in view is, in a panel with `across` cards to a row.
pub fn cell(across: usize, k: usize) -> Rect {
    Rect::from_min_size(pos2(PAD + (k % across) as f32 * (CELL.x + SPACE), HEAD + (k / across) as f32 * (CELL.y + SPACE)), CELL)
}

/// What a still is asked for by, through `icons`: a made-up path, as icons are
/// kept by their program file. A window's by its handle, a display's by its place.
pub fn picture_key(handle: isize) -> PathBuf {
    PathBuf::from(format!("kaleido-window:{handle}"))
}

pub fn screen_key(at: usize) -> PathBuf {
    PathBuf::from(format!("kaleido-screen:{at}"))
}

/// The still that stands for one half of what a card shows, if any can.
fn still_key(model: &Model, source: &StageSource) -> Option<PathBuf> {
    match source {
        StageSource::Window(handle) => Some(picture_key(*handle)),
        StageSource::Display(at) => Some(screen_key(*at)),
        // A program in a remembered pair: its window nearest the front.
        StageSource::Program(program) => model.entries.iter().find_map(|entry| match (&entry.half, &entry.choice) {
            (Some(Half { keep: StageSource::Program(of), .. }), Choice::Show(StagePick::One(StageSource::Window(handle)))) if of.starts_with(program.as_str()) => Some(picture_key(*handle)),
            _ => None,
        }),
    }
}

/// The whole panel for one pass, and what was clicked in it. `icons` gives a
/// program's icon, or a window's or display's still, once read.
pub fn draw(root: &mut Ui, model: &Model, visible: usize, hint: &str, icons: &dyn Fn(&Path) -> Option<TextureId>) -> Option<Click> {
    let full = root.ctx().content_rect();
    let ui = &mut root.new_child(UiBuilder::new().max_rect(full));
    ui.set_clip_rect(full);
    let p = ui.painter().clone();
    let mut click = None;
    // The panel: dark glass.
    rrect(&p, full, 18.0, Color32::from_rgba_unmultiplied(13, 13, 14, 248));
    edge(&p, full, 18.0, al(Color32::WHITE, 0.12), 1.0);
    p.line_segment([full.left_top() + vec2(18.0, 1.0), full.right_top() + vec2(-18.0, 1.0)], Stroke::new(1.0, al(Color32::WHITE, 0.08)));

    // What the pick is for, and what it is now.
    let now = match model.mode {
        0 => model.current.and_then(|at| model.entries.get(at)).map_or("Nothing picked yet", |entry| entry.name.as_str()),
        _ => "Click a window or a display",
    };
    let (g, words) = match model.mode {
        1 => (w_ico::REPLAY, "Instant replay captures"),
        2 => (w_ico::VIDEO, "Recording captures"),
        _ => (w_ico::SHARE, "Discord sees"),
    };
    glyph(&p, pos2(PAD + 10.0, 41.0), Align2::CENTER_CENTER, g, 17.0, LIT);
    caps(&p, pos2(PAD + 32.0, 30.0), Align2::LEFT_CENTER, words, 10.5, W_DIM);
    text(&p, pos2(PAD + 32.0, 52.0), Align2::LEFT_CENTER, &crate::wall::elide(&p, now, bold(19.0), full.width() * 0.3), bold(19.0), TXT);
    // The three modes a pick can be for, in the middle.
    let names = ["Output", "Instant replay", "Recording"];
    let widths: Vec<f32> = names.iter().map(|name| wid(&p, name, sb(13.0)) + 32.0).collect();
    let mut x = full.center().x - (widths.iter().sum::<f32>() + 8.0) / 2.0;
    let well = Rect::from_min_size(pos2(x - 4.0, 23.0), vec2(widths.iter().sum::<f32>() + 8.0, 36.0));
    rrect(&p, well, 18.0, Color32::from_rgb(9, 9, 10));
    edge(&p, well, 18.0, al(Color32::WHITE, 0.08), 1.0);
    for (i, (name, w)) in names.iter().zip(&widths).enumerate() {
        let cell = Rect::from_min_size(pos2(x, 27.0), vec2(*w, 28.0));
        let resp = ui.interact(cell, Id::NULL.with(("switcher-mode", i)), Sense::click());
        if i == model.mode {
            rrect(&p, cell, 14.0, LIT);
        } else if resp.hovered() {
            rrect(&p, cell, 14.0, CHIP);
        }
        text(&p, cell.center(), Align2::CENTER_CENTER, name, sb(13.0), if i == model.mode { INK } else { TXT });
        if resp.clicked() && i != model.mode {
            click = Some(Click::Mode(i));
        }
        x += w;
    }
    // More cards than fit: pages, at the right.
    let count = model.entries.len();
    if visible < count {
        let right = full.right() - PAD;
        let later = Rect::from_center_size(pos2(right - 16.0, 41.0), vec2(32.0, 32.0));
        let earlier = later.translate(vec2(-40.0, 0.0));
        for (r, g, by, can) in [(earlier, "\u{E76B}", -1, model.first > 0), (later, "\u{E76C}", 1, model.first + visible < count)] {
            let resp = ui.interact(r, Id::NULL.with(("switcher-page", by)), Sense::click());
            rrect(&p, r, 16.0, if resp.hovered() && can { CHIP } else { al(CHIP, 0.5) });
            glyph(&p, r.center(), Align2::CENTER_CENTER, g, 11.0, if can { TXT } else { FNT });
            if resp.clicked() && can {
                click = Some(Click::Scroll(by));
            }
        }
        let shown = format!("{}–{} of {count}", model.first + 1, (model.first + visible).min(count));
        text(&p, pos2(earlier.left() - 12.0, 41.0), Align2::RIGHT_CENTER, &shown, f(12.5), W_DIM);
    }

    let across = (((full.width() - 2.0 * PAD + SPACE) / (CELL.x + SPACE)).round() as usize).max(1);
    for (k, at) in (model.first..(model.first + visible).min(count)).enumerate() {
        if let Some(asked) = card(ui, cell(across, k).translate(full.min.to_vec2()), model, at, icons) {
            click = Some(asked);
        }
    }

    // The hints along the bottom, and what is on air.
    let foot = Rect::from_min_max(pos2(full.left() + PAD, full.bottom() - FOOT), pos2(full.right() - PAD, full.bottom()));
    p.hline(foot.x_range(), foot.top() + 4.0, Stroke::new(1.0, al(Color32::WHITE, 0.08)));
    let words = match (model.marked.and_then(|at| model.entries.get(at)), model.chosen.len()) {
        (Some(first), _) => format!("Now click what to show beside {} · Esc closes", first.name),
        (None, 0) if model.mode == 0 => format!("{hint} · Ctrl + click or + adds windows to follow"),
        (None, 0) => hint.to_owned(),
        (None, count) => format!("{count} chosen: Discord sees the one you are in · Ctrl + click adds or takes away"),
    };
    // With a set chosen: the button that follows it, where "on air" would be.
    if !model.chosen.is_empty() {
        let words = format!("Follow these {}", model.chosen.len());
        let b = Rect::from_min_size(pos2(full.right() - PAD - wid(&p, &words, sb(13.0)) - 36.0, full.bottom() - FOOT + 14.0), vec2(wid(&p, &words, sb(13.0)) + 36.0, 34.0));
        let resp = ui.interact(b, Id::NULL.with("switcher-follow"), Sense::click());
        rrect(&p, b, 17.0, if resp.hovered() { Color32::WHITE } else { LIT });
        text(&p, b.center(), Align2::CENTER_CENTER, &words, sb(13.0), INK);
        if resp.clicked() {
            click = Some(Click::Follow);
        }
    }
    let air_w = caps_w(&p, "On air", 9.0) + 20.0 + wid(&p, now, sb(13.0)) + 12.0;
    text(&p, pos2(foot.left(), foot.center().y + 2.0), Align2::LEFT_CENTER, &crate::wall::elide(&p, &words, f(12.5), foot.width() - air_w - 24.0), f(12.5), W_DIM);
    if model.current.is_some() && model.mode == 0 && model.chosen.is_empty() {
        let name = text(&p, pos2(foot.right(), foot.center().y + 2.0), Align2::RIGHT_CENTER, now, sb(13.0), TXT);
        let air = Rect::from_center_size(pos2(name.left() - 12.0 - (caps_w(&p, "On air", 9.0) + 20.0) / 2.0, foot.center().y + 2.0), vec2(caps_w(&p, "On air", 9.0) + 20.0, 20.0));
        rrect(&p, air, 10.0, LIT);
        caps(&p, air.center(), Align2::CENTER_CENTER, "On air", 9.0, INK);
    }
    click
}

/// One card: its picture (a still of the window or display, two for a pair),
/// its icon, name and note. Lit while pointed at, outlined white while selected,
/// marked "On air" while on show. A + on a window or display starts a pair.
fn card(ui: &Ui, r: Rect, model: &Model, at: usize, icons: &dyn Fn(&Path) -> Option<TextureId>) -> Option<Click> {
    let entry = &model.entries[at];
    let resp = ui.interact(r, Id::NULL.with(("switcher-card", at)), Sense::click());
    let (selected, current, marked) = (model.selected == at, model.current == Some(at), model.marked == Some(at));
    let hot = resp.hovered();
    let p = ui.painter().clone();
    if selected {
        glow(&p, r, 14.0, al(LIT, 0.18), 18);
    }
    rrect(&p, r, 14.0, if hot || selected { Color32::from_rgb(34, 34, 37) } else { Color32::from_rgb(24, 24, 26) });
    edge(&p, r, 14.0, if selected { LIT } else if hot { al(LIT, 0.4) } else { al(Color32::WHITE, 0.08) }, if selected { 2.0 } else { 1.0 });
    let pic = Rect::from_min_size(r.min + vec2(8.0, 8.0), vec2(r.width() - 16.0, PICTURE));
    let source = |n: usize| match &entry.choice {
        Choice::Show(StagePick::One(source)) => (n == 0).then_some(source),
        Choice::Show(StagePick::Two(one, two)) => Some(if n == 0 { one } else { two }),
        _ => None,
    };
    let parts = entry.looks.len().max(1);
    let part_w = (pic.width() - (parts as f32 - 1.0) * 4.0) / parts as f32;
    for n in 0..parts {
        let part = Rect::from_min_size(pic.min + vec2(n as f32 * (part_w + 4.0), 0.0), vec2(part_w, pic.height()));
        let still = source(n).and_then(|source| still_key(model, source)).and_then(|key| icons(&key));
        match still {
            Some(texture) => crate::wall::image(&p, part, 6.0, texture, crate::wall::cover_uv(part, 16.0 / 9.0)),
            None => {
                rrect(&p, part, 6.0, Color32::from_rgb(10, 10, 11));
                let big = match entry.looks.get(n) {
                    Some(Look::Front) => Some(w_ico::GAME),
                    Some(Look::Recorded) => Some(w_ico::VIDEO),
                    Some(Look::Screen) => Some(w_ico::MONITOR),
                    _ => None,
                };
                match big {
                    Some(g) => {
                        p.circle_filled(part.center(), 30.0, al(Color32::WHITE, 0.05));
                        p.circle_stroke(part.center(), 30.0, Stroke::new(1.0, al(Color32::WHITE, 0.14)));
                        glyph(&p, part.center(), Align2::CENTER_CENTER, g, 24.0, SOFT);
                    }
                    None => drop(glyph(&p, part.center(), Align2::CENTER_CENTER, w_ico::WINDOW, 26.0, FNT)),
                }
            }
        }
        edge(&p, part, 6.0, al(Color32::WHITE, 0.06), 1.0);
    }
    if parts == 2 {
        let link = pos2(pic.center().x, pic.center().y);
        p.circle_filled(link, 12.0, Color32::from_rgb(22, 22, 24));
        p.circle_stroke(link, 12.0, Stroke::new(1.0, al(Color32::WHITE, 0.2)));
        text(&p, link, Align2::CENTER_CENTER, "+", sb(14.0), TXT);
    }
    // The icons, overlapping the picture's bottom left.
    for (n, look) in entry.looks.iter().enumerate() {
        let badge = Rect::from_min_size(pos2(pic.left() + 8.0 + n as f32 * 38.0, pic.bottom() - 26.0), vec2(34.0, 34.0));
        match look {
            Look::Icon(path) => match path.as_deref().and_then(icons) {
                Some(texture) => {
                    rrect(&p, badge.expand(2.0), 9.0, Color32::from_rgb(20, 20, 22));
                    p.image(texture, badge.shrink(2.0), Rect::from_min_max(Pos2::ZERO, pos2(1.0, 1.0)), Color32::WHITE);
                }
                None => crate::wall::avatar(&p, badge, &entry.name),
            },
            Look::Screen => {
                let number = match source(n) {
                    Some(StageSource::Display(at)) => (at + 1).to_string(),
                    _ => String::new(),
                };
                rrect(&p, badge.expand(2.0), 9.0, Color32::from_rgb(20, 20, 22));
                rrect(&p, badge, 8.0, Color32::from_rgb(236, 236, 238));
                text(&p, badge.center(), Align2::CENTER_CENTER, &number, bold(17.0), INK);
            }
            Look::Front | Look::Recorded => {}
        }
    }
    if current {
        let air = Rect::from_min_size(pic.min + vec2(8.0, 8.0), vec2(caps_w(&p, "On air", 9.0) + 20.0, 20.0));
        rrect(&p, air, 10.0, LIT);
        caps(&p, air.center(), Align2::CENTER_CENTER, "On air", 9.0, INK);
    }
    let text_x = r.left() + 14.0;
    let program = if model.mode == 0 { model.program(at) } else { None };
    let wide = r.width() - 28.0 - if program.is_some() { 34.0 } else { 0.0 };
    text(&p, pos2(text_x, pic.bottom() + 24.0), Align2::LEFT_CENTER, &crate::wall::elide(&p, &entry.name, bold(15.0), wide), bold(15.0), TXT);
    text(&p, pos2(text_x, pic.bottom() + 44.0), Align2::LEFT_CENTER, &crate::wall::elide(&p, &entry.note, f(12.0), wide), f(12.0), W_DIM);

    // A screen's programs, each with its speaker, over the bottom of its picture.
    let mut screen_mute = None;
    if model.mode == 0 && !entry.programs.is_empty() {
        let mut x = pic.left() + 52.0;
        let y = pic.bottom() - 14.0;
        for (k, name) in entry.programs.iter().enumerate() {
            let muted = model.is_muted(name);
            let shown = crate::wall::elide(&p, &named(name), sb(11.5), 90.0);
            let w = wid(&p, &shown, sb(11.5)) + 34.0;
            if x + w > pic.right() - 6.0 {
                break;
            }
            let chip = Rect::from_min_size(pos2(x, y - 12.0), vec2(w, 24.0));
            let button = ui.interact(chip, Id::NULL.with(("switcher-mute-on", at, k)), Sense::click());
            rrect(&p, chip, 12.0, if button.hovered() { Color32::from_rgba_unmultiplied(40, 40, 44, 240) } else { al(Color32::BLACK, 0.75) });
            edge(&p, chip, 12.0, if muted { al(kit::ACCENT, 0.7) } else { al(Color32::WHITE, 0.16) }, 1.0);
            glyph(&p, pos2(chip.left() + 13.0, y), Align2::CENTER_CENTER, if muted { "\u{E74F}" } else { "\u{E767}" }, 11.0, if muted { kit::ACCENT } else { TXT });
            text(&p, pos2(chip.left() + 25.0, y), Align2::LEFT_CENTER, &shown, sb(11.5), if muted { W_DIM } else { TXT });
            if button.on_hover_text(if muted { "Muted for the stream: click to hear it" } else { "Mute for the stream" }).clicked() {
                screen_mute = Some(Click::MuteOn(at, k));
            }
            x = chip.right() + 6.0;
        }
    }
    let chosen = model.chosen.contains(&at);
    let can_follow = model.followable(at).is_some();
    let mut asked = resp.clicked().then_some(if model.ctrl && can_follow { Click::Choose(at) } else { Click::Pick(at) });
    if screen_mute.is_some() {
        asked = screen_mute;
    }
    // The ⋯ on a window: muted for the stream, or heard.
    if let Some(program) = program {
        let muted = model.is_muted(program);
        let dots = Rect::from_center_size(pos2(r.right() - 24.0, pic.bottom() + 34.0), vec2(30.0, 30.0));
        let button = ui.interact(dots, Id::NULL.with(("switcher-mute", at)), Sense::click());
        if button.hovered() || muted {
            p.circle_filled(dots.center(), 15.0, if button.hovered() { CHIP } else { al(CHIP, 0.6) });
        }
        // A speaker: heard, or crossed out in red, muted for the stream.
        glyph(&p, dots.center(), Align2::CENTER_CENTER, if muted { "\u{E74F}" } else { "\u{E767}" }, 14.0, if muted { kit::ACCENT } else if button.hovered() { TXT } else { W_DIM });
        let tip = if muted { "Muted for the stream: click to hear it" } else { "Mute for the stream" };
        if button.on_hover_text(tip).clicked() {
            asked = Some(Click::Mute(at));
        }
    }
    if chosen {
        edge(&p, r, 14.0, LIT, 2.5);
        let tick = Rect::from_center_size(pos2(pic.left() + 20.0, pic.top() + 20.0), vec2(26.0, 26.0));
        p.circle_filled(tick.center(), 13.0, LIT);
        glyph(&p, tick.center(), Align2::CENTER_CENTER, "\u{E73E}", 13.0, INK);
    }
    // In the output's mode, a window's + puts it in the set to follow.
    if can_follow && (hot || chosen || ui.rect_contains_pointer(r)) {
        let plus = Rect::from_center_size(pos2(pic.right() - 20.0, pic.top() + 20.0), vec2(28.0, 28.0));
        let button = ui.interact(plus, Id::NULL.with(("switcher-choose", at)), Sense::click());
        p.circle_filled(plus.center(), 14.0, if chosen { LIT } else if button.hovered() { CHIP } else { al(Color32::BLACK, 0.7) });
        p.circle_stroke(plus.center(), 14.0, Stroke::new(1.0, al(Color32::WHITE, 0.3)));
        text(&p, plus.center() - vec2(0.0, 1.0), Align2::CENTER_CENTER, if chosen { "−" } else { "+" }, sb(17.0), if chosen { INK } else { TXT });
        if button.on_hover_text("Follow this with others: Discord sees the one you are in, a window or the screen it is on").clicked() {
            asked = Some(Click::Choose(at));
        }
    }
    // The + for a pair, where the pointer is, or on the card marked.
    if PAIRS_OFFERED && entry.half.is_some() && (hot || marked || ui.rect_contains_pointer(r)) {
        let plus = Rect::from_center_size(pos2(pic.right() - 20.0, pic.top() + 20.0), vec2(28.0, 28.0));
        let button = ui.interact(plus, Id::NULL.with(("switcher-pair", at)), Sense::click());
        p.circle_filled(plus.center(), 14.0, if marked { LIT } else if button.hovered() { CHIP } else { al(Color32::BLACK, 0.7) });
        p.circle_stroke(plus.center(), 14.0, Stroke::new(1.0, al(Color32::WHITE, 0.3)));
        text(&p, plus.center() - vec2(0.0, 1.0), Align2::CENTER_CENTER, "+", sb(17.0), if marked { INK } else { TXT });
        if button.on_hover_text("Show beside another: click this, then the other").clicked() {
            asked = Some(Click::Mark(at));
        }
    }
    asked
}

/// The message after a pick: what the output window shows now.
pub fn draw_toast(root: &mut Ui, text_: &str) {
    let full = root.ctx().content_rect();
    let ui = &mut root.new_child(UiBuilder::new().max_rect(full));
    let p = ui.painter().clone();
    rrect(&p, full, full.height() / 2.0, Color32::from_rgba_unmultiplied(18, 18, 20, 245));
    edge(&p, full, full.height() / 2.0, al(Color32::WHITE, 0.14), 1.0);
    let air_w = caps_w(&p, "On air", 9.0) + 20.0;
    let air = Rect::from_min_size(pos2(full.left() + 14.0, full.center().y - 10.0), vec2(air_w, 20.0));
    rrect(&p, air, 10.0, LIT);
    caps(&p, air.center(), Align2::CENTER_CENTER, "On air", 9.0, INK);
    let words = crate::wall::elide(&p, text_, sb(13.5), full.width() - air_w - 44.0);
    text(&p, pos2(air.right() + 12.0, full.center().y), Align2::LEFT_CENTER, &words, sb(13.5), TXT);
}

/// Takes a still of every window and display among `entries`, a thread each
/// (a still takes up to a tenth of a second, mostly waiting on Windows), and
/// hands each over as it is taken, under its key.
fn read_stills(entries: &[Entry]) -> std::sync::mpsc::Receiver<(PathBuf, Option<ColorImage>)> {
    let wanted: Vec<StageSource> = entries
        .iter()
        .filter_map(|entry| match &entry.choice {
            Choice::Show(StagePick::One(source @ (StageSource::Window(_) | StageSource::Display(_)))) => Some(source.clone()),
            _ => None,
        })
        .collect();
    let (give, take) = std::sync::mpsc::channel();
    for source in wanted {
        let give = give.clone();
        let _ = std::thread::Builder::new().name("kaleido-still".into()).spawn(move || {
            let (key, picture) = match source {
                StageSource::Window(handle) => (picture_key(handle), window_picture(handle, STILL)),
                StageSource::Display(at) => (screen_key(at), screen_picture(at, STILL)),
                StageSource::Program(_) => return,
            };
            let image = picture.map(|(width, height, rgba)| ColorImage::from_rgba_premultiplied([width, height], &rgba));
            let _ = give.send((key, image));
        });
    }
    take
}

/// A still's width in pixels: a card's picture is 228 points across, at 150 %.
const STILL: u32 = 360;

/// A still of a window's inside, at most `most` pixels across, RGBA: what the
/// window has drawn, wherever it is and whatever covers it, as Windows composes
/// it (`PrintWindow` with `PW_RENDERFULLCONTENT`). Nothing is shown, moved or
/// focused. `None` for a window gone, or one with nothing to show: a game in
/// exclusive full screen gives black.
pub fn window_picture(handle: isize, most: u32) -> Option<(usize, usize, Vec<u8>)> {
    use windows::Win32::{Foundation::RECT, UI::WindowsAndMessaging::GetClientRect};
    #[link(name = "user32")]
    unsafe extern "system" {
        fn PrintWindow(window: HWND, dc: HDC, flags: u32) -> i32;
    }
    /// The inside only (no frame, no see-through resize edge), composed as on screen.
    const PW_CLIENTONLY: u32 = 1;
    const PW_RENDERFULLCONTENT: u32 = 2;
    unsafe {
        let window = HWND(handle as _);
        let mut inside = RECT::default();
        GetClientRect(window, &mut inside).ok()?;
        let (w, h) = (inside.right - inside.left, inside.bottom - inside.top);
        if w < 16 || h < 16 {
            return None;
        }
        let screen = GetDC(None);
        let dc = CreateCompatibleDC(Some(screen));
        let full = CreateCompatibleBitmap(screen, w, h);
        ReleaseDC(None, screen);
        let old = SelectObject(dc, full.into());
        let printed = PrintWindow(window, dc, PW_CLIENTONLY | PW_RENDERFULLCONTENT) != 0;
        SelectObject(dc, old);
        let _ = DeleteDC(dc);
        let picture = printed.then(|| shrink(full, w, h, most)).flatten();
        let _ = DeleteObject(full.into());
        picture.filter(lit)
    }
}

/// A still of a display, counted from 0 with the primary one first: what is on
/// it now, read from the desktop as a screenshot reads it. Kaleido's own
/// windows are kept out of capture, so they are not in it.
pub fn screen_picture(at: usize, most: u32) -> Option<(usize, usize, Vec<u8>)> {
    use windows::Win32::Foundation::{LPARAM, RECT};
    use windows::core::BOOL;
    unsafe extern "system" fn collect(display: HMONITOR, _: HDC, _: *mut RECT, list: LPARAM) -> BOOL {
        unsafe { (*(list.0 as *mut Vec<HMONITOR>)).push(display) };
        true.into()
    }
    unsafe {
        let mut all: Vec<HMONITOR> = Vec::new();
        let _ = EnumDisplayMonitors(None, None, Some(collect), LPARAM(&mut all as *mut _ as isize));
        let mut areas: Vec<RECT> = all
            .iter()
            .filter_map(|display| {
                let mut info = MONITORINFO { cbSize: size_of::<MONITORINFO>() as u32, ..Default::default() };
                GetMonitorInfoW(*display, &mut info).as_bool().then_some(info.rcMonitor)
            })
            .collect();
        areas.sort_by_key(|area| area.left != 0 || area.top != 0);
        let area = *areas.get(at)?;
        let (w, h) = (area.right - area.left, area.bottom - area.top);
        let screen = GetDC(None);
        let dc = CreateCompatibleDC(Some(screen));
        let full = CreateCompatibleBitmap(screen, w, h);
        let old = SelectObject(dc, full.into());
        let copied = BitBlt(dc, 0, 0, w, h, Some(screen), area.left, area.top, SRCCOPY).is_ok();
        SelectObject(dc, old);
        let _ = DeleteDC(dc);
        ReleaseDC(None, screen);
        let picture = copied.then(|| shrink(full, w, h, most)).flatten();
        let _ = DeleteObject(full.into());
        picture.filter(lit)
    }
}

/// A bitmap `w` × `h`, not selected into any DC, made at most `most` across, as RGBA.
unsafe fn shrink(full: HBITMAP, w: i32, h: i32, most: u32) -> Option<(usize, usize, Vec<u8>)> {
    unsafe {
        let scale = (most as f32 / w as f32).min(1.0);
        let (tw, th) = (((w as f32 * scale).round() as i32).max(1), ((h as f32 * scale).round() as i32).max(1));
        let screen = GetDC(None);
        let (from, to) = (CreateCompatibleDC(Some(screen)), CreateCompatibleDC(Some(screen)));
        let small = CreateCompatibleBitmap(screen, tw, th);
        ReleaseDC(None, screen);
        let (old_from, old_to) = (SelectObject(from, full.into()), SelectObject(to, small.into()));
        SetStretchBltMode(to, HALFTONE);
        let _ = SetBrushOrgEx(to, 0, 0, None);
        let shrunk = StretchBlt(to, 0, 0, tw, th, Some(from), 0, 0, w, h, SRCCOPY).as_bool();
        SelectObject(from, old_from);
        SelectObject(to, old_to);
        let mut wanted = BITMAPINFO { bmiHeader: BITMAPINFOHEADER { biSize: size_of::<BITMAPINFOHEADER>() as u32, biWidth: tw, biHeight: -th, biPlanes: 1, biBitCount: 32, ..Default::default() }, ..Default::default() };
        let mut pixels = vec![0u8; (tw * th * 4) as usize];
        let rows = GetDIBits(to, small, 0, th as u32, Some(pixels.as_mut_ptr() as _), &mut wanted, DIB_RGB_COLORS);
        let _ = DeleteObject(small.into());
        let _ = DeleteDC(from);
        let _ = DeleteDC(to);
        if !shrunk || rows != th {
            return None;
        }
        // GDI leaves alpha at nothing: BGR to RGB, opaque.
        for pixel in pixels.chunks_exact_mut(4) {
            pixel.swap(0, 2);
            pixel[3] = 255;
        }
        Some((tw as usize, th as usize, pixels))
    }
}

/// Not all black: a black still tells nothing, its icon says more.
fn lit(picture: &(usize, usize, Vec<u8>)) -> bool {
    let lit = picture.2.chunks_exact(4).filter(|pixel| pixel[..3].iter().any(|&colour| colour > 24)).count();
    lit * 50 > picture.0 * picture.1
}

thread_local! {
    /// What the switcher's window was told, for `Switcher::step` to take in.
    static INPUT: RefCell<Vec<Input>> = const { RefCell::new(Vec::new()) };
}

/// Mouse and keyboard, as the switcher's window hears them: in its pixels.
enum Input {
    Move(i32, i32),
    Button(i32, i32, bool, bool),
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
        // MK_CONTROL: Ctrl was held with the click.
        WM_LBUTTONDOWN => Some(Input::Button(x, y, true, wparam.0 & 0x0008 != 0)),
        WM_LBUTTONUP => Some(Input::Button(x, y, false, wparam.0 & 0x0008 != 0)),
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
    /// A program muted for the stream, or heard again: the switcher stays open.
    Mute(String),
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
    /// Stills of the windows and displays, being taken, kept with the icons under keys of their own.
    stills: Option<Receiver<(PathBuf, Option<ColorImage>)>>,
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
            Some(Self { window, painter: Painter::new(), icons: HashMap::new(), reading: None, stills: None, model: None, place: None, hint: String::new(), before: HWND::default(), dirty: false, again: false, shown: false, toast: None })
        }
    }

    pub fn is_open(&self) -> bool {
        self.model.is_some()
    }

    /// The programs muted for the stream, for the ⋯ on each window.
    pub fn set_muted(&mut self, muted: Vec<String>) {
        if let Some(model) = &mut self.model {
            model.muted = muted;
            self.dirty = true;
        }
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
        self.stills = Some(read_stills(&model.entries));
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
                // With a set chosen, letting go follows the set.
                let picked = if model.chosen.is_empty() { model.picked(model.selected) } else { model.follow_chosen() };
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
        if self.toast.as_ref().is_some_and(|(_, since)| since.elapsed() > TOAST_FOR) {
            self.toast = None;
            unsafe {
                let _ = ShowWindow(self.window, SW_HIDE);
            }
            self.shown = false;
        }
        for reading in [&self.reading, &self.stills].into_iter().flatten() {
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
                Input::Button(x, y, pressed, ctrl) => {
                    model.ctrl = ctrl;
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
        let panel = size(width, visible);
        let icons = &self.icons;
        let lookup = |path: &Path| icons.get(path).and_then(|texture| texture.as_ref().map(TextureHandle::id));
        let hint = self.hint.clone();
        let snapshot = model.clone();
        let frame: Painted<Click> = self.painter.paint_with(panel, events, place.scale, &mut |ui| draw(ui, &snapshot, visible, &hint, &lookup));
        (self.again, self.dirty) = (frame.again, false);
        let model = self.model.as_mut()?;
        let muted = frame.pick.and_then(|click| model.muting(click));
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
        if let Some(program) = muted {
            return Some(Done::Mute(program));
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
        on_screens: vec![vec!["fortniteclient-win64-shipping".into(), "chrome".into()], vec!["discord".into(), "spotify".into()]],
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
    fn the_tiles_are_follow_me_same_as_recording_windows_and_screens() {
        let pairs = vec!["discord + fortnite".to_owned(), "spotify + discord".to_owned()];
        let tiles = entries(&sample_desk(), &pairs);
        let names: Vec<&str> = tiles.iter().map(|entry| entry.name.as_str()).collect();
        assert_eq!(names, ["Follow me", "Same as recording", "Fortnite", "Discord", "Spotify", "Google Chrome", "Screen 1", "Screen 2"], "no pairs side by side, even remembered ones");
        assert_eq!(tiles[3].note, "#general | Friends - Discord");
        assert_eq!(tiles[3].choice, Choice::Show(StagePick::One(StageSource::Window(12))), "a window tile shows that very window");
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
        assert_eq!(picked, Picked { choice: Choice::Show(StagePick::One(StageSource::Window(13))), name: "Spotify".into(), pair: None, mode: 0 });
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
    }

    /// Ctrl + click (or a window's +) puts windows in a set, a display cannot
    /// be in it, again takes one out, and following the set follows their programs.
    #[test]
    fn chosen_windows_and_screens_are_followed_together() {
        let mut model = Model::new(entries(&sample_desk(), &[]), None, false);
        assert_eq!(model.click(Click::Choose(2), 5), None);
        assert_eq!(model.click(Click::Choose(4), 5), None);
        assert_eq!(model.click(Click::Choose(6), 5), None);
        assert_eq!(model.click(Click::Choose(0), 5), None);
        assert_eq!(model.chosen, [2, 4, 6], "a screen can be in the set; Follow me cannot");
        let picked = model.click(Click::Follow, 5).expect("the set is followed");
        assert_eq!(picked.choice, Choice::Follow(vec![StageSource::Program("fortniteclient-win64-shipping".into()), StageSource::Program("spotify".into()), StageSource::Display(0)]));
        model.click(Click::Choose(2), 5);
        assert_eq!(model.chosen, [4, 6], "again takes it out");
        // The ⋯ mutes a window's program for the stream, and again hears it.
        model.click(Click::Mute(3), 5);
        assert!(model.is_muted("discord"));
        model.click(Click::Mute(3), 5);
        assert!(!model.is_muted("discord"));
        // A program on a screen, from the screen's card: Chrome on screen 1.
        model.click(Click::MuteOn(6, 1), 5);
        assert!(model.is_muted("chrome") && !model.is_muted("fortniteclient-win64-shipping"));
        model.click(Click::Mode(1), 5);
        assert!(model.chosen.is_empty() && model.followable(0).is_none(), "only the output's mode follows a set");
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
        assert_eq!(model.first, 5.min(count - 4), "not past the last");
        model.click(Click::Scroll(-1), 4);
        assert_eq!(model.first, 0);
        model.click(Click::Scroll(-1), 4);
        assert_eq!(model.first, 0, "not before the first");
        assert_eq!(fits(10_000.0, count), count, "all fit: no pages");
        assert!(fits(700.0, count) < count);
        assert!(size(700.0, fits(700.0, count)).x <= 700.0);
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
            // The third card, Fortnite's window, in the window's own pixels.
            let at = cell(columns(1920.0 * 0.94), 2).center();
            let (x, y) = (at.x, at.y + 30.0);
            let at = (x as isize) | ((y as isize) << 16);
            for message in [WM_MOUSEMOVE, WM_LBUTTONDOWN, WM_LBUTTONUP] {
                PostMessageW(Some(switcher.window), message, WPARAM(0), LPARAM(at)).unwrap();
                let mut got = MSG::default();
                while PeekMessageW(&mut got, Some(switcher.window), 0, 0, PM_REMOVE).as_bool() {
                    DispatchMessageW(&got);
                }
                if let Some(done) = switcher.step() {
                    assert_eq!(done, Done::Picked(Picked { choice: Choice::Show(StagePick::One(StageSource::Window(11))), name: "Fortnite".into(), pair: None, mode: 0 }));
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
        assert_eq!(switcher.said(Said::Commit), Some(Done::Picked(Picked { choice: Choice::Show(StagePick::One(StageSource::Window(13))), name: "Spotify".into(), pair: None, mode: 0 })));
        assert!(!switcher.is_open());
        switcher.open_on(entries(&sample_desk(), &[]), Some(&shown), Some(-1), String::new(), away, 1.0, false);
        assert_eq!(switcher.said(Said::Cancel), Some(Done::Closed));
        assert_eq!(switcher.said(Said::Commit), None, "closed: nothing to pick");
    }
}
