//! The stage: a window of Kaleido's own that shows what is being captured, for
//! Discord's screen share (or any program that shares one window) to pick up.
//!
//! Windows only hands out the picture of a window that has been drawn, so the
//! stage is a real window on a display. It may sit behind other windows or on
//! another display: window capture takes its picture whatever covers it. A
//! minimised window gives nothing, so the stage has no minimise button, and no
//! close button either: the setting turns it off.
//!
//! The window outlives the pipeline, so a share that has picked it goes on when
//! capture starts again. What it shows is one of two things ([`StageMode`]):
//!
//! - What is recorded: each pipeline draws into it through a swap chain of its
//!   own, on the GPU the capture runs on, so the picture never leaves the GPU.
//! - The program in front, out of a list: a feed of its own ([`StageFeed`])
//!   captures that program's window. When the user turns to a program that is
//!   not listed (a browser, say), the stage goes on showing the last listed one,
//!   so what is shared is only ever what the user chose to share. Or what the
//!   user picked ([`StagePick`]): a program, a window, a display, or two of
//!   them side by side, whatever is in front.
use crate::{
    alert::{self, Board},
    capture::{self, Capture},
    convert::Converter,
    desktop,
};
use std::{
    sync::{
        Arc, Mutex,
        atomic::{AtomicBool, Ordering::Relaxed},
    },
    thread::JoinHandle,
    time::{Duration, Instant},
};
use windows::{
    Win32::{
        Foundation::{COLORREF, HWND, LPARAM, LRESULT, POINT, RECT, WPARAM},
        System::Com::{COINIT_MULTITHREADED, CoInitializeEx},
        Graphics::{
            Direct3D11::*,
            Dxgi::{Common::*, *},
            Gdi::CreateSolidBrush,
        },
        UI::WindowsAndMessaging::*,
    },
    core::{Interface, Result, w},
};

/// The window's title, which is what Discord lists it by.
pub const TITLE: &str = "Kaleido Output";
/// The size of the picture area when the window first opens.
const FIRST: (i32, i32) = (1280, 720);
/// Asks the window's own thread to close it.
const CLOSE: u32 = WM_APP + 1;
/// How often the feed looks at which program is in front.
const LOOK: Duration = Duration::from_millis(100);
/// The feed's frame rate: what Discord takes at most.
const FEED_FPS: u32 = 60;
/// How long the feed waits before it tries again to capture what it could not.
const AGAIN: Duration = Duration::from_secs(5);

/// What the stage window shows.
#[derive(Clone, PartialEq, Eq, Debug, Default)]
pub enum StageMode {
    /// No stage window.
    #[default]
    Off,
    /// What is being recorded.
    Recorded,
    /// The program in front, if it is one of these: program file names without
    /// ".exe", in small letters. A name also stands for longer ones it begins,
    /// so "fortnite" takes in "fortniteclient-win64-shipping". With another
    /// program in front, the last listed one stays on show. Or what was
    /// picked with [`crate::Command::StageShow`].
    Programs(Vec<String>),
}

/// The stage window open now, by its handle; 0 for none. The window program
/// places it (off screen, at full size) and asks for it here.
static OPEN: std::sync::atomic::AtomicIsize = std::sync::atomic::AtomicIsize::new(0);

/// The output window, while there is one.
pub fn window() -> Option<isize> {
    Some(OPEN.load(Relaxed)).filter(|handle| *handle != 0)
}

/// The stage window and the thread that answers Windows for it.
pub struct StageWindow {
    pub handle: isize,
    thread: Option<JoinHandle<()>>,
}

impl StageWindow {
    pub fn open() -> Option<Self> {
        unsafe extern "system" fn handle(window: HWND, message: u32, wparam: WPARAM, lparam: LPARAM) -> LRESULT {
            unsafe {
                match message {
                    CLOSE => {
                        let _ = DestroyWindow(window);
                        LRESULT(0)
                    }
                    // Not the user's to close: the setting is.
                    WM_CLOSE => LRESULT(0),
                    WM_DESTROY => {
                        PostQuitMessage(0);
                        LRESULT(0)
                    }
                    WM_GETMINMAXINFO => {
                        let info = &mut *(lparam.0 as *mut MINMAXINFO);
                        info.ptMinTrackSize = POINT { x: 320, y: 200 };
                        // As large as the largest display, off screen, whatever its frame.
                        info.ptMaxTrackSize = POINT { x: 8192, y: 8192 };
                        LRESULT(0)
                    }
                    _ => DefWindowProcW(window, message, wparam, lparam),
                }
            }
        }
        let (tell, told) = std::sync::mpsc::channel();
        let thread = std::thread::Builder::new()
            .name("kaleido-stage".into())
            .spawn(move || unsafe {
                let class = WNDCLASSW { lpfnWndProc: Some(handle), lpszClassName: w!("KaleidoStage"), hbrBackground: CreateSolidBrush(COLORREF(0)), hCursor: LoadCursorW(None, IDC_ARROW).unwrap_or_default(), ..Default::default() };
                RegisterClassW(&class);
                // A caption and a frame to size it by; no system menu, so no
                // minimise and no close button.
                let style = WS_OVERLAPPED | WS_CAPTION | WS_THICKFRAME;
                let mut frame = RECT { left: 0, top: 0, right: FIRST.0, bottom: FIRST.1 };
                let _ = AdjustWindowRect(&mut frame, style, false);
                let title: Vec<u16> = TITLE.encode_utf16().chain([0]).collect();
                let window = CreateWindowExW(WINDOW_EX_STYLE(0), w!("KaleidoStage"), windows::core::PCWSTR(title.as_ptr()), style, CW_USEDEFAULT, CW_USEDEFAULT, frame.right - frame.left, frame.bottom - frame.top, None, None, None, None);
                let Ok(window) = window else {
                    let _ = tell.send(None);
                    return;
                };
                // Shown without taking the focus from whatever the user is doing.
                let _ = ShowWindow(window, SW_SHOWNOACTIVATE);
                let _ = tell.send(Some(window.0 as isize));
                let mut message = MSG::default();
                while GetMessageW(&mut message, None, 0, 0).as_bool() {
                    DispatchMessageW(&message);
                }
            })
            .ok()?;
        match told.recv() {
            Ok(Some(handle)) => {
                OPEN.store(handle, Relaxed);
                Some(Self { handle, thread: Some(thread) })
            }
            _ => {
                let _ = thread.join();
                None
            }
        }
    }
}

impl Drop for StageWindow {
    fn drop(&mut self) {
        let _ = OPEN.compare_exchange(self.handle, 0, Relaxed, Relaxed);
        unsafe {
            let _ = PostMessageW(Some(HWND(self.handle as _)), CLOSE, WPARAM(0), LPARAM(0));
        }
        if let Some(thread) = self.thread.take() {
            let _ = thread.join();
        }
    }
}

/// Size of a window's picture area.
fn client_size(handle: isize) -> (u32, u32) {
    let mut rect = RECT::default();
    let _ = unsafe { GetClientRect(HWND(handle as _), &mut rect) };
    ((rect.right - rect.left).max(0) as u32, (rect.bottom - rect.top).max(0) as u32)
}

/// Where a picture of size `from` goes in `to`: as large as fits, in the middle,
/// with black bars on the sides that are left over.
pub(crate) fn fit(from: (u32, u32), to: (u32, u32)) -> RECT {
    let scale = (to.0 as f64 / from.0.max(1) as f64).min(to.1 as f64 / from.1.max(1) as f64);
    let (width, height) = ((from.0 as f64 * scale).round() as i32, (from.1 as f64 * scale).round() as i32);
    let (left, top) = ((to.0 as i32 - width) / 2, (to.1 as i32 - height) / 2);
    RECT { left, top, right: left + width, bottom: top + height }
}

/// Where each of the pictures goes in an output `to` large: one fills it; two
/// stand side by side, each in its half. For each, the part of the output it
/// owns, and the rectangle the picture takes in that part, fitted as `fit` does.
pub(crate) fn places(pictures: &[(u32, u32)], to: (u32, u32)) -> Vec<(RECT, RECT)> {
    let count = pictures.len().max(1) as u32;
    pictures
        .iter()
        .enumerate()
        .map(|(at, picture)| {
            // Whole pixels, and every column owned by one picture only: no gap, no overlap.
            let (left, right) = (to.0 * at as u32 / count, to.0 * (at as u32 + 1) / count);
            let area = RECT { left: left as i32, top: 0, right: right as i32, bottom: to.1 as i32 };
            let inside = fit(*picture, (right - left, to.1));
            (area, RECT { left: inside.left + area.left, right: inside.right + area.left, ..inside })
        })
        .collect()
}

/// A picture to draw into the stage: a texture of the drawing device, its
/// size, and the part of it to take (`None` takes all of it).
pub struct Input {
    pub texture: ID3D11Texture2D,
    pub from: (u32, u32),
    pub part: Option<[u32; 4]>,
}

/// Drawing into the stage window: one picture, or two side by side, all on
/// one device.
pub struct Stage {
    pub handle: isize,
    swap: IDXGISwapChain1,
    device: ID3D11Device,
    context: ID3D11DeviceContext,
    inputs: Vec<Input>,
    fps: u32,
    size: (u32, u32),
    /// Rebuilt with the size: the back buffer, and a converter and a view of
    /// the back buffer for each picture.
    drawing: Option<(ID3D11Texture2D, Vec<(Converter, ID3D11VideoProcessorOutputView)>)>,
    /// Alert pictures laid over the whole of what is drawn, for the stage's
    /// own feed; a pipeline's frame carries them already.
    alerts: Option<(alert::Drawer, Board)>,
}

impl Stage {
    /// One pipeline's picture, as it is captured.
    pub fn new(device: &ID3D11Device, context: &ID3D11DeviceContext, source: &ID3D11Texture2D, from: (u32, u32), part: Option<[u32; 4]>, fps: u32, handle: isize) -> Result<Self> {
        Self::of(device, context, vec![Input { texture: source.clone(), from, part }], fps, handle, None)
    }

    /// One or two pictures, each in its part of the window, with `alerts`
    /// laid over the whole.
    pub fn of(device: &ID3D11Device, context: &ID3D11DeviceContext, inputs: Vec<Input>, fps: u32, handle: isize, alerts: Option<Board>) -> Result<Self> {
        let size = client_size(handle);
        let size = (size.0.max(2), size.1.max(2));
        let swap = unsafe {
            let factory: IDXGIFactory2 = device.cast::<IDXGIDevice>()?.GetAdapter()?.GetParent()?;
            let desc = DXGI_SWAP_CHAIN_DESC1 {
                Width: size.0,
                Height: size.1,
                Format: DXGI_FORMAT_B8G8R8A8_UNORM,
                SampleDesc: DXGI_SAMPLE_DESC { Count: 1, Quality: 0 },
                BufferUsage: DXGI_USAGE_RENDER_TARGET_OUTPUT,
                BufferCount: 2,
                Scaling: DXGI_SCALING_STRETCH,
                SwapEffect: DXGI_SWAP_EFFECT_FLIP_DISCARD,
                AlphaMode: DXGI_ALPHA_MODE_IGNORE,
                ..Default::default()
            };
            let swap = factory.CreateSwapChainForHwnd(device, HWND(handle as _), &desc, None, None)?;
            let _ = factory.MakeWindowAssociation(HWND(handle as _), DXGI_MWA_NO_ALT_ENTER);
            swap
        };
        let alerts = alerts.and_then(|board| Some((alert::Drawer::new(device).ok()?, board)));
        Ok(Self { handle, swap, device: device.clone(), context: context.clone(), inputs, fps, size, drawing: None, alerts })
    }

    /// Draws the newest captured pictures into the window. Never waits: if the
    /// window still has a picture to show, this one is left out.
    pub fn show(&mut self) -> Result<()> {
        let size = client_size(self.handle);
        if size.0 < 2 || size.1 < 2 {
            return Ok(());
        }
        if size != self.size {
            // Every view of the old buffers has to go before they can change size.
            self.drawing = None;
            if let Some((drawer, _)) = &mut self.alerts {
                drawer.let_go();
            }
            unsafe { self.swap.ResizeBuffers(0, size.0, size.1, DXGI_FORMAT_UNKNOWN, DXGI_SWAP_CHAIN_FLAG(0))? };
            self.size = size;
        }
        if self.drawing.is_none() {
            let buffer: ID3D11Texture2D = unsafe { self.swap.GetBuffer(0)? };
            let converters = draw_into(&self.device, &self.context, &self.inputs, &buffer, self.size, self.fps)?;
            self.drawing = Some((buffer, converters));
        }
        let (buffer, converters) = self.drawing.as_ref().unwrap();
        for (converter, view) in converters {
            converter.convert(view)?;
        }
        if let Some((drawer, board)) = &mut self.alerts {
            drawer.draw(&self.context, buffer, self.size, board);
        }
        let presented = unsafe { self.swap.Present(0, DXGI_PRESENT_DO_NOT_WAIT) };
        if presented == DXGI_ERROR_WAS_STILL_DRAWING {
            return Ok(());
        }
        presented.ok()
    }
}

/// A converter for each picture, each set to draw into its own part of
/// `target`, which is `size` large, and to leave the other parts alone.
pub(crate) fn draw_into(device: &ID3D11Device, context: &ID3D11DeviceContext, inputs: &[Input], target: &ID3D11Texture2D, size: (u32, u32), fps: u32) -> Result<Vec<(Converter, ID3D11VideoProcessorOutputView)>> {
    let pictures: Vec<(u32, u32)> = inputs.iter().map(|input| input.part.map_or(input.from, |[.., width, height]| (width, height))).collect();
    inputs
        .iter()
        .zip(places(&pictures, size))
        .map(|(input, (area, rect))| {
            let converter = Converter::new(device, context, &input.texture, input.from, input.part, size, fps, false)?;
            converter.place_in(area, rect);
            let view = converter.target(target)?;
            Ok((converter, view))
        })
        .collect()
}

/// One thing the output window can show.
#[derive(Clone, PartialEq, Eq, Hash, Debug)]
pub enum StageSource {
    /// A program, by its file name without ".exe" in small letters, or the
    /// start of it: its window nearest the front, listed or not. A minimised
    /// window gives no pictures, so a program whose windows are all
    /// minimised is not found.
    Program(String),
    /// One window, by its handle.
    Window(isize),
    /// A display, by its place among the displays: 0 is the primary one.
    Display(usize),
}

/// What the output window shows while it shows listed programs.
#[derive(Clone, PartialEq, Eq, Hash, Debug, Default)]
pub enum StagePick {
    /// The listed program in front, as the user turns from one to another.
    #[default]
    Front,
    /// This, whatever is in front.
    One(StageSource),
    /// These two side by side, each in its half of the window.
    Two(StageSource, StageSource),
    /// Whichever of these the user is in, one at a time: a program whose
    /// window is in front, or else the display the window in front is on.
    /// When the user is in none of them, what is on show stays.
    Follow(Vec<StageSource>),
}

impl StagePick {
    fn sources(&self) -> Vec<&StageSource> {
        match self {
            StagePick::Front => Vec::new(),
            StagePick::One(one) => vec![one],
            StagePick::Two(one, two) => vec![one, two],
            StagePick::Follow(_) => Vec::new(),
        }
    }
}

/// Something found on the desktop to capture for the stage.
#[derive(Clone, PartialEq, Eq, Debug)]
enum Found {
    /// A window, with its program's file name.
    Window(isize, String),
    Display(usize),
}

impl Found {
    /// Whether this stands for `source`. A window found for a program stays
    /// the one shown while it is open, even when another of the program's
    /// windows comes nearer the front.
    fn is(&self, source: &StageSource) -> bool {
        match (self, source) {
            (Found::Window(_, program), StageSource::Program(name)) => !name.is_empty() && program.starts_with(name.as_str()),
            (Found::Window(handle, _), StageSource::Window(wanted)) => handle == wanted,
            (Found::Display(at), StageSource::Display(wanted)) => at == wanted,
            _ => false,
        }
    }
}

/// What should be on show for these sources, given what is on show now
/// (`now`) and a way to find a source on the desktop (`find`, leaving out the
/// windows it is given, so two of one program's windows can stand side by
/// side). A source already on show stays as it is. `None` when nothing needs
/// to change: what is wanted is on show, or none of it can be found, and
/// then the last picture stays rather than a black one.
fn wanted(sources: &[&StageSource], now: &[Found], find: impl Fn(&StageSource, &[isize]) -> Option<Found>) -> Option<Vec<Found>> {
    let mut chosen: Vec<Found> = Vec::new();
    for source in sources {
        let taken: Vec<isize> = chosen.iter().filter_map(|found| if let Found::Window(handle, _) = found { Some(*handle) } else { None }).collect();
        let kept = now.iter().find(|found| found.is(source) && !chosen.contains(found)).cloned();
        if let Some(found) = kept.or_else(|| find(source, &taken)) {
            chosen.push(found);
        }
    }
    (!chosen.is_empty() && chosen != now).then_some(chosen)
}

/// What a source is on the desktop now: a program's window nearest the front,
/// a window that is still there, a display that is still attached.
fn find(source: &StageSource, skip: &[isize], displays: usize) -> Option<Found> {
    match source {
        StageSource::Program(name) if !name.is_empty() => desktop::window_of(name, skip).map(|(handle, program)| Found::Window(handle, program)),
        StageSource::Program(_) => None,
        StageSource::Window(handle) => (desktop::is_window(*handle) && !skip.contains(handle)).then(|| Found::Window(*handle, desktop::program_of(*handle).unwrap_or_default())),
        StageSource::Display(at) => (*at < displays).then_some(Found::Display(*at)),
    }
}

/// What a set followed shows, given the window in front (its handle and
/// program) and where a window is (`display_of`): the program's window if it
/// is in the set, else the display the window is on if that is. `None`: the
/// user is in none of them.
fn followed(set: &[StageSource], front: Option<(isize, String)>, display_of: impl Fn(isize) -> Option<usize>) -> Option<Vec<Found>> {
    let (window, program) = front?;
    if set.iter().any(|source| matches!(source, StageSource::Program(name) if !name.is_empty() && program.starts_with(name.as_str()))) {
        return Some(vec![Found::Window(window, program)]);
    }
    let display = display_of(window)?;
    set.contains(&StageSource::Display(display)).then(|| vec![Found::Display(display)])
}

/// Whether a program is one the stage may show.
fn listed(program: &str, programs: &[String]) -> bool {
    programs.iter().any(|name| !name.is_empty() && program.starts_with(name.as_str()))
}

/// The stage's own capture, for [`StageMode::Programs`]: the listed program
/// the user last had in front, or what was picked, on a thread of its own.
pub struct StageFeed {
    programs: Arc<Mutex<Vec<String>>>,
    /// What was picked by hand (a hotkey, the switcher): shown whatever is in
    /// front, until [`StagePick::Front`] hands back to the program in front.
    pinned: Arc<Mutex<StagePick>>,
    /// The programs whose windows are on show, for the output window's sound.
    pub on_show: Arc<Mutex<Vec<String>>>,
    quit: Arc<AtomicBool>,
    thread: Option<JoinHandle<()>>,
}

impl StageFeed {
    /// `alerts` are the pictures to lay over what is shown; `tell` says to the
    /// user what could not be shown.
    pub fn start(stage: isize, programs: Vec<String>, alerts: Board, tell: impl Fn(String) + Send + 'static) -> Self {
        let (programs, pinned, quit) = (Arc::new(Mutex::new(programs)), Arc::new(Mutex::new(StagePick::Front)), Arc::new(AtomicBool::new(false)));
        let (list, pick, stop, on_show) = (programs.clone(), pinned.clone(), quit.clone(), Arc::new(Mutex::new(Vec::new())));
        let shows = on_show.clone();
        let thread = std::thread::Builder::new().name("kaleido-stage-feed".into()).spawn(move || feed(stage, &list, &pick, &stop, &alerts, &tell, &shows)).ok();
        Self { programs, pinned, on_show, quit, thread }
    }

    /// Show this, whatever is in front; [`StagePick::Front`] follows the
    /// program in front again.
    pub fn pin(&self, pick: StagePick) {
        *self.pinned.lock().unwrap() = pick;
    }

    /// Another list of programs, without starting again.
    pub fn set_programs(&self, programs: Vec<String>) {
        *self.programs.lock().unwrap() = programs;
    }
}

impl Drop for StageFeed {
    fn drop(&mut self) {
        self.quit.store(true, Relaxed);
        if let Some(thread) = self.thread.take() {
            let _ = thread.join();
        }
    }
}

/// What is captured and drawn into the stage: one window or display, or two.
struct Shown {
    parts: Vec<(Found, Capture)>,
    stage: Stage,
}

impl Shown {
    /// Captures each of `found` on one device and draws them side by side.
    /// Desktop Duplication takes only a device on the graphics card that
    /// drives the display, so the device is on the first display's card; a
    /// window can be captured on any. What cannot be captured is left out,
    /// and said.
    fn open(found: &[Found], stage: isize, alerts: &Board, tell: &dyn Fn(String)) -> Option<Self> {
        let displays = capture::displays().ok()?;
        let lends = found.iter().find_map(|found| if let Found::Display(at) = found { displays.get(*at) } else { None }).or(displays.first())?;
        let (device, context) = lends.device().ok()?;
        let mut parts = Vec::new();
        for (at, wanted) in found.iter().enumerate() {
            let opened = match wanted {
                Found::Window(handle, _) => Capture::window_with(*handle, device.clone(), context.clone()),
                Found::Display(index) => match displays.get(*index) {
                    Some(display) => Capture::display_with(display, device.clone(), context.clone()),
                    None => continue,
                },
            };
            match opened {
                Ok(capture) => parts.push((wanted.clone(), capture)),
                Err(e) if at > 0 => tell(format!("The output window shows the first of the two only: the second could not be captured beside it, on the same graphics card ({})", e.message())),
                Err(e) => tell(format!("The output window could not capture what was picked: {}", e.message())),
            }
        }
        if parts.is_empty() {
            return None;
        }
        let inputs = parts.iter().map(|(_, capture)| Input { texture: capture.frame.clone(), from: (capture.width, capture.height), part: None }).collect();
        let stage = Stage::of(&device, &context, inputs, FEED_FPS, stage, Some(alerts.clone())).ok()?;
        Some(Self { parts, stage })
    }

    fn found(&self) -> Vec<Found> {
        self.parts.iter().map(|(found, _)| found.clone()).collect()
    }
}

fn feed(stage: isize, programs: &Mutex<Vec<String>>, pinned: &Mutex<StagePick>, quit: &AtomicBool, alerts: &Board, tell: &dyn Fn(String), on_show: &Mutex<Vec<String>>) {
    unsafe {
        let _ = CoInitializeEx(None, COINIT_MULTITHREADED);
    }
    let period = Duration::from_secs_f64(1.0 / FEED_FPS as f64);
    let mut shown: Option<Shown> = None;
    let mut looked = Instant::now() - LOOK;
    let mut list_before: Option<Vec<String>> = None;
    // What could not all be captured, and when: it is not tried again at every look.
    let mut refused: Option<(Vec<Found>, Instant)> = None;
    // When whose sound goes with what is shown was last worked out: a display's
    // windows come and go, so once a second.
    let mut heard_looked: Option<Instant> = None;
    while !quit.load(Relaxed) {
        if heard_looked.is_none_or(|when| when.elapsed() >= Duration::from_secs(1)) {
            heard_looked = Some(Instant::now());
            let heard: Vec<String> = shown.as_ref().map_or(Vec::new(), |opened| {
                opened
                    .found()
                    .into_iter()
                    .flat_map(|found| match found {
                        Found::Window(_, program) => vec![program],
                        Found::Display(at) => desktop::programs_of(crate::Target::Display(at)),
                    })
                    .collect()
            });
            *on_show.lock().unwrap() = heard;
        }
        if looked.elapsed() >= LOOK {
            looked = Instant::now();
            let list = programs.lock().unwrap().clone();
            let pick = pinned.lock().unwrap().clone();
            let want = match &pick {
                StagePick::Follow(set) => {
                    let now = shown.as_ref().map(Shown::found).unwrap_or_default();
                    followed(set, desktop::front_window(), desktop::display_of).filter(|want| *want != now)
                }
                StagePick::Front => {
                    // A program the user has just taken off the list is not shown any more.
                    let unlisted = shown.as_ref().is_some_and(|now| now.found().iter().any(|found| matches!(found, Found::Window(_, program) if !listed(program, &list))));
                    if list_before.as_ref().is_some_and(|before| *before != list) && unlisted {
                        shown = None;
                    }
                    let now = shown.as_ref().map(Shown::found).unwrap_or_default();
                    desktop::front_window().filter(|(window, program)| listed(program, &list) && now != [Found::Window(*window, program.clone())]).map(|(window, program)| vec![Found::Window(window, program)])
                }
                pick => {
                    let now = shown.as_ref().map(Shown::found).unwrap_or_default();
                    // Displays are counted only for a pick that has one: it asks every graphics card.
                    let counted = pick.sources().iter().any(|source| matches!(source, StageSource::Display(_)));
                    let displays = if counted { capture::displays().map_or(0, |displays| displays.len()) } else { 0 };
                    wanted(&pick.sources(), &now, |source, skip| find(source, skip, displays))
                }
            };
            let again = refused.as_ref().is_some_and(|(what, _)| Some(what) == want.as_ref());
            // Part of a pair on show stays, rather than going black every few
            // seconds for another try; nothing on show is tried again in a while.
            let tried = again && (shown.is_some() || refused.as_ref().is_some_and(|(_, when)| when.elapsed() < AGAIN));
            if let Some(want) = want.filter(|_| !tried) {
                // One swap chain to a window at a time: the old one goes first.
                drop(shown.take());
                // What could not be captured is said once, not at every try.
                let quiet: &dyn Fn(String) = &|_| {};
                shown = Shown::open(&want, stage, alerts, if again { quiet } else { tell });
                let whole = shown.as_ref().is_some_and(|opened| opened.found() == want);
                refused = (!whole).then(|| (want, Instant::now()));
                heard_looked = None;
            }
            list_before = Some(list);
        }
        let Some(now) = &mut shown else {
            std::thread::sleep(period);
            continue;
        };
        // The first picture paces the feed; the second takes whatever it has.
        let mut drawn = Ok(());
        for (at, (_, capture)) in now.parts.iter_mut().enumerate() {
            drawn = drawn.and_then(|()| capture.poll(if at == 0 { period } else { Duration::ZERO }));
            capture.compose(true, false);
        }
        drawn = drawn.and_then(|()| now.stage.show());
        if drawn.is_err() {
            // A window has gone, or settled on another size: what is still there is opened again.
            let still: Vec<Found> = now.found().into_iter().filter(|found| !matches!(found, Found::Window(handle, _) if !desktop::is_window(*handle))).collect();
            shown = None;
            if !still.is_empty() {
                shown = Shown::open(&still, stage, alerts, tell);
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Screen 1 and Discord followed: Discord's window when it is in front, and
    /// screen 1 when the game on it is; a window on screen 2 changes nothing.
    #[test]
    fn a_set_followed_shows_the_window_or_the_screen_the_user_is_in() {
        let set = vec![StageSource::Display(0), StageSource::Program("discord".into())];
        let on = |window: isize| if window == 3 { Some(1) } else { Some(0) };
        assert_eq!(followed(&set, Some((1, "discord".into())), on), Some(vec![Found::Window(1, "discord".into())]));
        assert_eq!(followed(&set, Some((2, "dota2".into())), on), Some(vec![Found::Display(0)]));
        assert_eq!(followed(&set, Some((3, "spotify".into())), on), None, "on screen 2: what is on show stays");
        assert_eq!(followed(&set, None, on), None);
    }

    #[test]
    fn a_listed_name_takes_in_longer_program_names_it_begins() {
        let list = vec!["fortnite".to_owned(), "discord".to_owned()];
        assert!(listed("fortniteclient-win64-shipping", &list));
        assert!(listed("discord", &list));
        assert!(!listed("chrome", &list));
        assert!(!listed("chrome", &[String::new()]), "an empty name lists nothing");
    }

    #[test]
    fn a_wide_picture_gets_bars_above_and_below() {
        let rect = fit((1920, 1080), (1280, 1024));
        assert_eq!((rect.left, rect.top, rect.right, rect.bottom), (0, 152, 1280, 872));
    }

    #[test]
    fn a_four_by_three_picture_gets_bars_at_the_sides() {
        let rect = fit((1440, 1080), (1920, 1080));
        assert_eq!((rect.left, rect.top, rect.right, rect.bottom), (240, 0, 1680, 1080));
    }

    fn sides(rect: RECT) -> (i32, i32, i32, i32) {
        (rect.left, rect.top, rect.right, rect.bottom)
    }

    #[test]
    fn one_picture_has_the_whole_window() {
        let placed = places(&[(1920, 1080)], (1280, 1024));
        assert_eq!(placed.len(), 1);
        assert_eq!(sides(placed[0].0), (0, 0, 1280, 1024));
        assert_eq!(sides(placed[0].1), (0, 152, 1280, 872));
    }

    #[test]
    fn two_pictures_stand_side_by_side_each_fitted_in_its_half() {
        // Discord's window beside a game at 16:9, in a 1280×720 output window.
        let placed = places(&[(1600, 900), (2560, 1440)], (1281, 720));
        let (left, right) = (placed[0], placed[1]);
        assert_eq!(sides(left.0), (0, 0, 640, 720));
        assert_eq!(sides(right.0), (640, 0, 1281, 720), "every column belongs to one half");
        // 640 wide at 16:9 is 360 high: bars above and below, in the middle.
        // The right half, a column wider, is 361 high.
        assert_eq!(sides(left.1), (0, 180, 640, 540));
        assert_eq!(sides(right.1), (640, 179, 1281, 540));
        // A tall picture in its half: bars at its sides, inside its half.
        let tall = places(&[(1920, 1080), (600, 1000)], (1280, 720))[1].1;
        assert_eq!(sides(tall), (640 + (640 - 432) / 2, 0, 640 + (640 - 432) / 2 + 432, 720));
    }

    /// Two pictures drawn side by side into one texture on the GPU, as into the
    /// output window's back buffer: the second converter must not paint over
    /// the first's half, and each half has its own black bars. No window, no
    /// capture: two plain textures, red and blue.
    /// cargo test -p kaleido-engine two_pictures_share -- --ignored
    #[test]
    #[ignore = "needs a graphics card"]
    fn two_pictures_share_one_target_on_the_gpu() {
        let displays = capture::displays().unwrap();
        let (device, context) = displays[0].device().unwrap();
        let filled = |width: u32, height: u32, colour: [f32; 4]| {
            let texture = capture::texture(&device, width, height, DXGI_FORMAT_B8G8R8A8_UNORM, D3D11_BIND_RENDER_TARGET, 0).unwrap();
            let mut view = None;
            unsafe {
                device.CreateRenderTargetView(&texture, None, Some(&mut view)).unwrap();
                context.ClearRenderTargetView(view.as_ref().unwrap(), &colour);
            }
            texture
        };
        let (red, blue) = (filled(160, 90, [1.0, 0.0, 0.0, 1.0]), filled(90, 160, [0.0, 0.0, 1.0, 1.0]));
        let size = (400, 200);
        let target = filled(size.0, size.1, [0.0, 1.0, 0.0, 1.0]);
        let inputs = vec![Input { texture: red, from: (160, 90), part: None }, Input { texture: blue, from: (90, 160), part: None }];
        for (converter, view) in draw_into(&device, &context, &inputs, &target, size, 60).unwrap() {
            converter.convert(&view).unwrap();
        }
        // An alert in the middle, over the whole: across both halves. A white
        // square a fifth of the height, drawn as the stage draws it after the pictures.
        let white = alert::Picture { width: 8, height: 8, frames: vec![(vec![255; 8 * 8 * 4], Duration::from_millis(100))] };
        let board = alert::on_show(white, alert::Alert { file: Default::default(), seconds: 5.0, place: alert::Place::Middle, size: 0.2, chroma_key: false });
        alert::Drawer::new(&device).unwrap().draw(&context, &target, size, &board);
        let staging = capture::staging_like(&device, &target).unwrap();
        let (_, _, rgba) = capture::read_rgba(&context, &staging, &target).unwrap();
        let at = |x: u32, y: u32| {
            let i = ((y * size.0 + x) * 4) as usize;
            [rgba[i], rgba[i + 1], rgba[i + 2]]
        };
        let near = |got: [u8; 3], want: [u8; 3]| got.iter().zip(want).all(|(a, b)| a.abs_diff(b) < 40);
        // The left half: 200×113 of red in the middle, bars above and below.
        assert!(near(at(100, 100), [255, 0, 0]), "the left picture: {:?}", at(100, 100));
        assert!(near(at(100, 5), [0, 0, 0]), "the bar above the left picture: {:?}", at(100, 5));
        // The right half: 113×200 of blue in the middle, bars at its sides.
        assert!(near(at(300, 100), [0, 0, 255]), "the right picture: {:?}", at(300, 100));
        assert!(near(at(210, 30), [0, 0, 0]), "the bar beside the right picture: {:?}", at(210, 30));
        // The alert straddles the line between the halves.
        assert!(near(at(197, 100), [255, 255, 255]) && near(at(203, 100), [255, 255, 255]), "the alert over both: {:?} {:?}", at(197, 100), at(203, 100));
        // Nothing of the green the target was filled with is left: both halves are drawn whole.
        assert!(rgba.chunks_exact(4).all(|pixel| pixel[1] < 40 || pixel[0] > 200), "a part of the window was not drawn");
    }

    /// A made-up desktop: Discord's two windows, Fortnite's, and two displays.
    fn desk(source: &StageSource, skip: &[isize]) -> Option<Found> {
        let windows = [(1, "discord"), (2, "fortniteclient-win64-shipping"), (3, "discord")];
        match source {
            StageSource::Program(name) => windows.iter().find(|(handle, program)| program.starts_with(name.as_str()) && !skip.contains(handle)).map(|(handle, program)| Found::Window(*handle, program.to_string())),
            StageSource::Window(handle) => windows.iter().find(|(at, _)| at == handle && !skip.contains(at)).map(|(at, program)| Found::Window(*at, program.to_string())),
            StageSource::Display(at) => (*at < 2).then_some(Found::Display(*at)),
        }
    }

    #[test]
    fn a_pick_is_found_on_the_desktop_and_kept_while_it_is_on_show() {
        let (discord, fortnite) = (StageSource::Program("discord".into()), StageSource::Program("fortnite".into()));
        let shown = wanted(&[&discord, &fortnite], &[], desk).expect("both are open");
        assert_eq!(shown, [Found::Window(1, "discord".into()), Found::Window(2, "fortniteclient-win64-shipping".into())]);
        assert_eq!(wanted(&[&discord, &fortnite], &shown, desk), None, "on show already: nothing to do");
        // Discord's other window on show stays: it is Discord's.
        let other = [Found::Window(3, "discord".into())];
        assert_eq!(wanted(&[&discord], &other, desk), None);
        // Two windows of one program stand side by side, not the same one twice.
        assert_eq!(wanted(&[&discord, &discord], &[], desk), Some(vec![Found::Window(1, "discord".into()), Found::Window(3, "discord".into())]));
        // Screen 1 + Screen 2, and a display that is not attached is left out.
        assert_eq!(wanted(&[&StageSource::Display(0), &StageSource::Display(1)], &[], desk), Some(vec![Found::Display(0), Found::Display(1)]));
        assert_eq!(wanted(&[&StageSource::Display(0), &StageSource::Display(5)], &[], desk), Some(vec![Found::Display(0)]), "what can be found is shown");
        // Nothing of the pick is there: the last picture stays.
        assert_eq!(wanted(&[&StageSource::Program("spotify".into())], &shown, desk), None);
        // A window by its handle.
        assert_eq!(wanted(&[&StageSource::Window(2)], &shown, desk), Some(vec![Found::Window(2, "fortniteclient-win64-shipping".into())]));
    }
}
