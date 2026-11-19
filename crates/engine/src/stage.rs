//! The stage: a window of Glassview's own that shows what is being captured, for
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
//!   so what is shared is only ever what the user chose to share.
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
pub const TITLE: &str = "Glassview Output";
/// The size of the picture area when the window first opens.
const FIRST: (i32, i32) = (1280, 720);
/// Asks the window's own thread to close it.
const CLOSE: u32 = WM_APP + 1;
/// How often the feed looks at which program is in front.
const LOOK: Duration = Duration::from_millis(100);
/// The feed's frame rate: what Discord takes at most.
const FEED_FPS: u32 = 60;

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
    /// program in front, the last listed one stays on show.
    Programs(Vec<String>),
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
                        LRESULT(0)
                    }
                    _ => DefWindowProcW(window, message, wparam, lparam),
                }
            }
        }
        let (tell, told) = std::sync::mpsc::channel();
        let thread = std::thread::Builder::new()
            .name("glassview-stage".into())
            .spawn(move || unsafe {
                let class = WNDCLASSW { lpfnWndProc: Some(handle), lpszClassName: w!("GlassviewStage"), hbrBackground: CreateSolidBrush(COLORREF(0)), hCursor: LoadCursorW(None, IDC_ARROW).unwrap_or_default(), ..Default::default() };
                RegisterClassW(&class);
                // A caption and a frame to size it by; no system menu, so no
                // minimise and no close button.
                let style = WS_OVERLAPPED | WS_CAPTION | WS_THICKFRAME;
                let mut frame = RECT { left: 0, top: 0, right: FIRST.0, bottom: FIRST.1 };
                let _ = AdjustWindowRect(&mut frame, style, false);
                let title: Vec<u16> = TITLE.encode_utf16().chain([0]).collect();
                let window = CreateWindowExW(WINDOW_EX_STYLE(0), w!("GlassviewStage"), windows::core::PCWSTR(title.as_ptr()), style, CW_USEDEFAULT, CW_USEDEFAULT, frame.right - frame.left, frame.bottom - frame.top, None, None, None, None);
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
            Ok(Some(handle)) => Some(Self { handle, thread: Some(thread) }),
            _ => {
                let _ = thread.join();
                None
            }
        }
    }
}

impl Drop for StageWindow {
    fn drop(&mut self) {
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

/// One pipeline's drawing into the stage window.
pub struct Stage {
    pub handle: isize,
    swap: IDXGISwapChain1,
    device: ID3D11Device,
    context: ID3D11DeviceContext,
    source: ID3D11Texture2D,
    from: (u32, u32),
    part: Option<[u32; 4]>,
    fps: u32,
    size: (u32, u32),
    /// Rebuilt with the size: the converter and the view of the back buffer.
    drawing: Option<(Converter, ID3D11VideoProcessorOutputView)>,
}

impl Stage {
    pub fn new(device: &ID3D11Device, context: &ID3D11DeviceContext, source: &ID3D11Texture2D, from: (u32, u32), part: Option<[u32; 4]>, fps: u32, handle: isize) -> Result<Self> {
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
        Ok(Self { handle, swap, device: device.clone(), context: context.clone(), source: source.clone(), from, part, fps, size, drawing: None })
    }

    /// Draws the newest captured picture into the window. Never waits: if the
    /// window still has a picture to show, this one is left out.
    pub fn show(&mut self) -> Result<()> {
        let size = client_size(self.handle);
        if size.0 < 2 || size.1 < 2 {
            return Ok(());
        }
        if size != self.size {
            // Every view of the old buffers has to go before they can change size.
            self.drawing = None;
            unsafe { self.swap.ResizeBuffers(0, size.0, size.1, DXGI_FORMAT_UNKNOWN, DXGI_SWAP_CHAIN_FLAG(0))? };
            self.size = size;
        }
        if self.drawing.is_none() {
            let converter = Converter::new(&self.device, &self.context, &self.source, self.from, self.part, self.size, self.fps, false)?;
            let picture = self.part.map_or(self.from, |[.., width, height]| (width, height));
            converter.place(fit(picture, self.size));
            let buffer: ID3D11Texture2D = unsafe { self.swap.GetBuffer(0)? };
            let view = converter.target(&buffer)?;
            self.drawing = Some((converter, view));
        }
        let (converter, view) = self.drawing.as_ref().unwrap();
        converter.convert(view)?;
        let presented = unsafe { self.swap.Present(0, DXGI_PRESENT_DO_NOT_WAIT) };
        if presented == DXGI_ERROR_WAS_STILL_DRAWING {
            return Ok(());
        }
        presented.ok()
    }
}

/// What a pick by hand leaves pinned: the same program twice lets go.
fn toggled(pinned: Option<String>, picked: Option<String>) -> Option<String> {
    match (pinned, picked) {
        (Some(old), Some(new)) if old == new => None,
        (_, picked) => picked,
    }
}

/// Whether a program is one the stage may show.
fn listed(program: &str, programs: &[String]) -> bool {
    programs.iter().any(|name| !name.is_empty() && program.starts_with(name.as_str()))
}

/// The stage's own capture, for [`StageMode::Programs`]: one window at a time,
/// the listed program the user last had in front, on a thread of its own.
pub struct StageFeed {
    programs: Arc<Mutex<Vec<String>>>,
    /// A program picked by hand (a hotkey): shown whatever is in front, until
    /// the same pick again, or `None`, hands back to the program in front.
    pinned: Arc<Mutex<Option<String>>>,
    quit: Arc<AtomicBool>,
    thread: Option<JoinHandle<()>>,
}

impl StageFeed {
    /// `alerts` are the pictures to lay over what is shown.
    pub fn start(stage: isize, programs: Vec<String>, alerts: Board) -> Self {
        let (programs, pinned, quit) = (Arc::new(Mutex::new(programs)), Arc::new(Mutex::new(None)), Arc::new(AtomicBool::new(false)));
        let (list, pick, stop) = (programs.clone(), pinned.clone(), quit.clone());
        let thread = std::thread::Builder::new().name("glassview-stage-feed".into()).spawn(move || feed(stage, &list, &pick, &stop, &alerts)).ok();
        Self { programs, pinned, quit, thread }
    }

    /// Show this program whatever is in front, listed or not. The same program
    /// again, or `None`, goes back to following the program in front.
    pub fn pin(&self, program: Option<String>) {
        let mut pinned = self.pinned.lock().unwrap();
        *pinned = toggled(pinned.take(), program);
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

/// One program's window, captured and drawn into the stage.
struct Shown {
    window: isize,
    program: String,
    capture: Capture,
    stage: Stage,
    /// Lays alert pictures over it; `None` where it could not be set up.
    alerts: Option<alert::Drawer>,
}

impl Shown {
    fn open(window: isize, program: String, display: &capture::Display, stage: isize) -> Option<Self> {
        let capture = Capture::open_window(window, display).ok()?;
        let stage = Stage::new(&capture.device, &capture.context, &capture.frame, (capture.width, capture.height), None, FEED_FPS, stage).ok()?;
        let alerts = alert::Drawer::new(&capture.device).ok();
        Some(Self { window, program, capture, stage, alerts })
    }
}

fn feed(stage: isize, programs: &Mutex<Vec<String>>, pinned: &Mutex<Option<String>>, quit: &AtomicBool, alerts: &Board) {
    unsafe {
        let _ = CoInitializeEx(None, COINIT_MULTITHREADED);
    }
    // A window is drawn by whichever graphics card; the primary display's does the work.
    let Some(display) = capture::displays().ok().and_then(|displays| displays.into_iter().next()) else { return };
    let period = Duration::from_secs_f64(1.0 / FEED_FPS as f64);
    let mut shown: Option<Shown> = None;
    let mut looked = Instant::now() - LOOK;
    let mut list_before: Option<Vec<String>> = None;
    while !quit.load(Relaxed) {
        if looked.elapsed() >= LOOK {
            looked = Instant::now();
            let list = programs.lock().unwrap().clone();
            // A program the user has just taken off the list is not shown any more.
            if list_before.as_ref().is_some_and(|before| *before != list) && shown.as_ref().is_some_and(|now| !listed(&now.program, &list)) {
                shown = None;
            }
            let pick = pinned.lock().unwrap().clone();
            // Picked by hand: that program's window, if it has one open.
            let wanted = match &pick {
                Some(name) if shown.as_ref().is_some_and(|now| now.program.starts_with(name.as_str())) => None,
                Some(name) => desktop::window_of(name),
                None => desktop::front_window().filter(|(window, program)| listed(program, &list) && shown.as_ref().map(|now| now.window) != Some(*window)),
            };
            if let Some((window, program)) = wanted {
                // One swap chain to a window at a time: the old one goes first.
                drop(shown.take());
                shown = Shown::open(window, program, &display, stage);
            }
            list_before = Some(list);
        }
        let Some(now) = &mut shown else {
            std::thread::sleep(period);
            continue;
        };
        let drawn = now.capture.poll(period).and_then(|()| {
            now.capture.compose(true, false);
            if let Some(drawer) = &mut now.alerts {
                drawer.draw(&now.capture.context, &now.capture.frame, (now.capture.width, now.capture.height), alerts);
            }
            now.stage.show()
        });
        if drawn.is_err() {
            // The window has gone, or settled on another size: then it is opened again.
            let (window, program) = (now.window, std::mem::take(&mut now.program));
            shown = None;
            if desktop::is_window(window) {
                shown = Shown::open(window, program, &display, stage);
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn picking_the_pinned_program_again_lets_go() {
        let (discord, fortnite) = (Some("discord".to_owned()), Some("fortnite".to_owned()));
        assert_eq!(toggled(None, discord.clone()), discord);
        assert_eq!(toggled(discord.clone(), fortnite.clone()), fortnite, "another program takes its place");
        assert_eq!(toggled(fortnite.clone(), fortnite.clone()), None);
        assert_eq!(toggled(discord, None), None);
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
}
