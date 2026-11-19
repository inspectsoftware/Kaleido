//! What must keep working while the window is hidden, minimised or behind a game:
//! the tray icon, the global hotkeys, and the sound that confirms a saved clip.
use glassview_engine::{Command, Engine, Event};
use std::{
    sync::{
        Arc, Mutex,
        atomic::{AtomicBool, AtomicU64, AtomicUsize, Ordering::Relaxed},
    },
    thread::JoinHandle,
    time::{Duration, Instant},
};
use windows::{
    Win32::{
        Foundation::{HWND, LPARAM, LRESULT, POINT, WPARAM},
        System::LibraryLoader::GetModuleHandleW,
        UI::{
            Input::KeyboardAndMouse::{HOT_KEY_MODIFIERS, MOD_NOREPEAT, RegisterHotKey, UnregisterHotKey},
            Shell::{NIF_ICON, NIF_MESSAGE, NIF_TIP, NIM_ADD, NIM_DELETE, NOTIFYICONDATAW, Shell_NotifyIconW},
            WindowsAndMessaging::*,
        },
    },
    core::{HSTRING, PCWSTR, w},
};

/// The class of the hidden window that owns the tray icon. It is also how a second
/// Glassview finds the first. A copy run with `GLASSVIEW_DATA` (a test run) uses
/// another name, so it neither finds nor disturbs the user's own Glassview.
fn class() -> PCWSTR {
    if std::env::var_os("GLASSVIEW_DATA").is_some() { w!("GlassviewTrayTest") } else { w!("GlassviewTray") }
}
/// The tray icon was clicked.
const TRAY: u32 = WM_APP + 1;
/// "Show your window": posted by a second Glassview, which then exits.
const SHOW: u32 = WM_APP + 2;
/// "Quit": posted by anything that needs Glassview gone, such as a test.
const QUIT: u32 = WM_APP + 3;

/// Windows is shutting down, or an installer asked us to close. Set from the
/// hidden window's own message handler, which has nowhere else to put it.
static ENDING: AtomicBool = AtomicBool::new(false);

/// What the window shares with the background thread.
#[derive(Clone, Default)]
pub struct Shared {
    /// Engine events, passed on for the window to show.
    pub events: Arc<Mutex<Vec<Event>>>,
    /// Play a sound when a clip is saved.
    pub sound: Arc<AtomicBool>,
    /// How many seconds the clip hotkey saves.
    pub clip: Arc<AtomicU64>,
    /// The user asked for the window, from the tray or by starting Glassview again.
    pub show: Arc<AtomicBool>,
    /// The user chose Quit in the tray menu, or Windows is closing us.
    pub quit: Arc<AtomicBool>,
    /// Set by the window to end the thread.
    pub stop: Arc<AtomicBool>,
    /// The hotkeys, in the order of what they set off (see `State::hotkeys`):
    /// each as its text, and as Windows needs it to register it.
    pub keys: Arc<Mutex<Vec<(String, Option<(u32, u32)>)>>>,
    /// The window is waiting for the user to press a new hotkey: every key must
    /// reach it, so none is registered meanwhile.
    pub keys_paused: Arc<AtomicBool>,
    /// Recording by itself: off, for games, or for the listed programs.
    pub auto: Arc<AtomicUsize>,
    pub auto_list: Arc<Mutex<Vec<String>>>,
    /// The mark on screen: when it shows (0 never, 1 while recording, 2 also
    /// while instant replay is armed), and in which corner.
    pub mark: Arc<AtomicUsize>,
    pub mark_corner: Arc<AtomicUsize>,
    /// The programs the output window's four hotkeys show.
    pub stage_programs: Arc<Mutex<Vec<String>>>,
    /// The pictures the four alert hotkeys show.
    pub alerts: Arc<Mutex<Vec<Option<glassview_engine::Alert>>>>,
    /// The sounds the four sound hotkeys play into the video.
    pub sounds: Arc<Mutex<Vec<Option<glassview_engine::Sound>>>>,
    /// The switches the overlay shows, and the ones flipped in it.
    pub switches: Arc<Mutex<crate::overlay::Switches>>,
}

/// If Glassview is already running, asks it to show its window and returns true.
pub fn hand_over_to_running() -> bool {
    unsafe {
        match FindWindowW(class(), None) {
            Ok(running) => PostMessageW(Some(running), SHOW, WPARAM(0), LPARAM(0)).is_ok(),
            Err(_) => false,
        }
    }
}

unsafe extern "system" fn handle(window: HWND, message: u32, wparam: WPARAM, lparam: LPARAM) -> LRESULT {
    if message == WM_CLOSE || (message == WM_ENDSESSION && wparam.0 != 0) {
        ENDING.store(true, Relaxed);
        return LRESULT(0);
    }
    unsafe { DefWindowProcW(window, message, wparam, lparam) }
}

/// Hotkey numbers are 1 to 6: clip, record, screenshot, pause, screenshot of the
/// window in front, bookmark; then 7 to 10 show programs 1 to 4 in the output
/// window, and 11 goes back to the program in front; 12 opens or closes the
/// overlay; 13 to 16 show alert pictures 1 to 4, and 17 to 20 play alert
/// sounds 1 to 4. The keys themselves are the user's (`Shared::keys`).
pub fn start(engine: Arc<Engine>, shared: Shared, wake: impl Fn() + Send + 'static) -> JoinHandle<()> {
    std::thread::spawn(move || unsafe {
        let instance = GetModuleHandleW(None).unwrap_or_default();
        RegisterClassW(&WNDCLASSW { lpfnWndProc: Some(handle), hInstance: instance.into(), lpszClassName: class(), ..Default::default() });
        let window = CreateWindowExW(WINDOW_EX_STYLE(0), class(), w!("Glassview tray"), WINDOW_STYLE(0), 0, 0, 0, 0, None, None, Some(instance.into()), None).unwrap_or_default();
        // The exe's own icon is resource 1.
        let icon = LoadIconW(Some(instance.into()), PCWSTR(1 as _)).or_else(|_| LoadIconW(None, IDI_APPLICATION)).unwrap_or_default();
        let mut tray = NOTIFYICONDATAW { cbSize: size_of::<NOTIFYICONDATAW>() as u32, hWnd: window, uID: 1, uFlags: NIF_MESSAGE | NIF_ICON | NIF_TIP, uCallbackMessage: TRAY, hIcon: icon, ..Default::default() };
        for (slot, unit) in tray.szTip.iter_mut().zip("Glassview".encode_utf16()) {
            *slot = unit;
        }
        let _ = Shell_NotifyIconW(NIM_ADD, &tray);
        // Explorer announces this when it restarts and has lost every tray icon.
        let taskbar_created = RegisterWindowMessageW(w!("TaskbarCreated"));

        // The keys as they are registered now; empty while none are.
        let mut registered: Vec<(String, Option<(u32, u32)>)> = Vec::new();
        let mut auto = crate::auto::Auto::default();
        let mut looked = Instant::now();
        let mut mark = crate::mark::Mark::new();
        let mut overlay = crate::overlay::Overlay::new();
        // The output window's program as last asked for, for the overlay to
        // show: the engine does not report it.
        let pinned = std::cell::RefCell::new(None::<String>);

        let act = |action: usize| match action {
            1 => engine.send(Command::SaveClip { last: Duration::from_secs(shared.clip.load(Relaxed)) }),
            2 => engine.send(Command::Record(engine.snapshot().recording.is_none())),
            3 => engine.send(Command::Screenshot { window: false }),
            4 => engine.send(Command::Pause(!engine.snapshot().paused)),
            5 => engine.send(Command::Screenshot { window: true }),
            6 => engine.send(Command::Bookmark),
            7..=10 => {
                let program = shared.stage_programs.lock().unwrap().get(action - 7).cloned().unwrap_or_default();
                if program.is_empty() {
                    shared.events.lock().unwrap().push(Event::Failed(format!("Program {} for the output window is not set (Hotkeys page)", action - 6)));
                } else {
                    // The same program again goes back to the program in front.
                    let mut now = pinned.borrow_mut();
                    *now = if now.as_ref() == Some(&program) { None } else { Some(program.clone()) };
                    engine.send(Command::StageShow(Some(program)));
                }
            }
            11 => {
                pinned.replace(None);
                engine.send(Command::StageShow(None));
            }
            13..=16 => match shared.alerts.lock().unwrap().get(action - 13).cloned().flatten() {
                Some(alert) => engine.send(Command::Alert(alert)),
                None => shared.events.lock().unwrap().push(Event::Failed(format!("Picture {} has no file yet (Alerts page)", action - 12))),
            },
            17..=20 => match shared.sounds.lock().unwrap().get(action - 17).cloned().flatten() {
                Some(sound) => engine.send(Command::Sound(sound)),
                None => shared.events.lock().unwrap().push(Event::Failed(format!("Sound {} has no file yet (Alerts page)", action - 16))),
            },
            _ => {}
        };
        while !shared.stop.load(Relaxed) {
            // Hotkeys registered without a window arrive in this thread's message
            // queue. They are registered again whenever the user changes one.
            let wanted = if shared.keys_paused.load(Relaxed) { Vec::new() } else { shared.keys.lock().unwrap().clone() };
            if wanted != registered {
                for id in 1..=registered.len() as i32 {
                    let _ = UnregisterHotKey(None, id);
                }
                for (id, (text, key)) in wanted.iter().enumerate() {
                    let Some((modifiers, code)) = key else { continue };
                    if RegisterHotKey(None, id as i32 + 1, HOT_KEY_MODIFIERS(*modifiers) | MOD_NOREPEAT, *code).is_err() {
                        shared.events.lock().unwrap().push(Event::Failed(format!("{text} is in use by another program, so that hotkey is off")));
                    }
                }
                registered = wanted;
            }
            // The mark on screen follows the engine: the time is the recording's own.
            if let Some(mark) = &mut mark {
                let state = engine.snapshot();
                let live = state.streaming.filter(|_| state.stream_live);
                let words = match (shared.mark.load(Relaxed), state.recording, live, state.replay) {
                    (1 | 2, Some(time), ..) => Some((format!("{} {}:{:02}", if state.paused { "PAUSED" } else { "REC" }, time.as_secs() / 60, time.as_secs() % 60), !state.paused)),
                    (1 | 2, None, Some(time), _) => Some((format!("LIVE {}:{:02}", time.as_secs() / 60, time.as_secs() % 60), true)),
                    (2, None, None, Some(_)) => Some(("REPLAY".to_owned(), false)),
                    _ => None,
                };
                mark.set(words.as_ref().map(|(text, red)| (text.as_str(), *red)), shared.mark_corner.load(Relaxed));
            }
            // Once a second: should a recording start or stop by itself?
            if looked.elapsed() >= Duration::from_secs(1) {
                looked = Instant::now();
                let (mode, listed) = (shared.auto.load(Relaxed), shared.auto_list.lock().unwrap().clone());
                let front = glassview_engine::foreground();
                if let Some(on) = auto.step(mode, &listed, front.as_ref(), engine.snapshot().recording.is_some(), glassview_engine::running) {
                    engine.send(Command::Record(on));
                }
            }
            let mut message = MSG::default();
            while PeekMessageW(&mut message, None, 0, 0, PM_REMOVE).as_bool() {
                // The low word of lParam says what happened to the icon.
                let click = message.lParam.0 as u32 & 0xFFFF;
                match message.message {
                    WM_HOTKEY if message.wParam.0 == 12 => {
                        let failed = match &mut overlay {
                            Some(overlay) => overlay.toggle().err(),
                            None => Some("This Windows cannot keep the overlay out of recordings, so it is not shown: that needs Windows 10 version 2004 or later".to_owned()),
                        };
                        shared.events.lock().unwrap().extend(failed.map(Event::Failed));
                    }
                    WM_HOTKEY => act(message.wParam.0),
                    TRAY if click == WM_LBUTTONUP => shared.show.store(true, Relaxed),
                    TRAY if click == WM_RBUTTONUP => match menu(window, engine.snapshot().recording.is_some(), &registered) {
                        MENU_OPEN => shared.show.store(true, Relaxed),
                        MENU_QUIT => shared.quit.store(true, Relaxed),
                        action => act(action),
                    },
                    SHOW => shared.show.store(true, Relaxed),
                    QUIT => shared.quit.store(true, Relaxed),
                    other if other == taskbar_created => drop(Shell_NotifyIconW(NIM_ADD, &tray)),
                    _ => {
                        DispatchMessageW(&message);
                    }
                }
                wake();
            }
            if ENDING.swap(false, Relaxed) {
                shared.quit.store(true, Relaxed);
                wake();
            }
            let events = engine.events();
            if !events.is_empty() {
                if shared.sound.load(Relaxed) && events.iter().any(|e| matches!(e, Event::ClipSaved(_) | Event::Bookmarked)) {
                    crate::win::beep();
                }
                shared.events.lock().unwrap().extend(events);
                wake();
            }
            // The overlay paints again when what it shows changes or it was pointed at.
            if let Some(overlay) = overlay.as_mut().filter(|overlay| overlay.is_open()) {
                let view = crate::overlay::view(&engine.snapshot(), &shared, pinned.borrow().clone());
                match overlay.step(&view) {
                    Some(crate::overlay::Pick::Hotkey(number)) => act(number),
                    Some(crate::overlay::Pick::Flip(key)) => {
                        shared.switches.lock().unwrap().flipped.push(key);
                        wake();
                    }
                    None => {}
                }
            }
            // Up to 30 ms, or until a message comes: the overlay answers the pointer at once.
            let _ = MsgWaitForMultipleObjects(None, false, 30, QS_ALLINPUT);
        }
        let _ = Shell_NotifyIconW(NIM_DELETE, &tray);
        let _ = DestroyWindow(window);
    })
}

// Above every hotkey number.
const MENU_OPEN: usize = 100;
const MENU_QUIT: usize = 101;

/// Shows the tray menu at the pointer and returns what was picked: a hotkey
/// action number, `MENU_OPEN`, `MENU_QUIT`, or 0 for nothing.
unsafe fn menu(window: HWND, recording: bool, keys: &[(String, Option<(u32, u32)>)]) -> usize {
    unsafe {
        let Ok(menu) = CreatePopupMenu() else { return 0 };
        let _ = AppendMenuW(menu, MF_STRING, MENU_OPEN, w!("Open Glassview"));
        let _ = SetMenuDefaultItem(menu, MENU_OPEN as u32, 0);
        let _ = AppendMenuW(menu, MF_SEPARATOR, 0, None);
        // Each with its hotkey beside it, as the user has set it.
        for (action, name) in [(1, "Save clip"), (2, if recording { "Stop recording" } else { "Start recording" }), (3, "Screenshot")] {
            let key = keys.get(action - 1).map_or("", |(text, _)| text.as_str());
            let _ = AppendMenuW(menu, MF_STRING, action, &HSTRING::from(format!("{name}\t{key}")));
        }
        let _ = AppendMenuW(menu, MF_SEPARATOR, 0, None);
        let _ = AppendMenuW(menu, MF_STRING, MENU_QUIT, w!("Quit"));
        let mut at = POINT::default();
        let _ = GetCursorPos(&mut at);
        // Without these two calls the menu stays open when the user clicks elsewhere.
        let _ = SetForegroundWindow(window);
        let picked = TrackPopupMenu(menu, TPM_RETURNCMD | TPM_NONOTIFY | TPM_RIGHTBUTTON, at.x, at.y, None, window, None);
        let _ = PostMessageW(Some(window), WM_NULL, WPARAM(0), LPARAM(0));
        let _ = DestroyMenu(menu);
        picked.0 as usize
    }
}
