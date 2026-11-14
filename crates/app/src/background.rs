//! What must keep working while the window is hidden, minimised or behind a game:
//! the tray icon, the global hotkeys, and the sound that confirms a saved clip.
use glassview_engine::{Command, Engine, Event};
use std::{
    sync::{
        Arc, Mutex,
        atomic::{AtomicBool, AtomicU64, Ordering::Relaxed},
    },
    thread::JoinHandle,
    time::Duration,
};
use windows::{
    Win32::{
        Foundation::{HWND, LPARAM, LRESULT, POINT, WPARAM},
        System::LibraryLoader::GetModuleHandleW,
        UI::{
            Input::KeyboardAndMouse::{MOD_ALT, MOD_NOREPEAT, RegisterHotKey, VK_F1, VK_F2, VK_F3, VK_F8, VK_F9, VK_F10},
            Shell::{NIF_ICON, NIF_MESSAGE, NIF_TIP, NIM_ADD, NIM_DELETE, NOTIFYICONDATAW, Shell_NotifyIconW},
            WindowsAndMessaging::*,
        },
    },
    core::{PCWSTR, w},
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

/// The hotkeys are fixed for now: Alt+F10 clip, Alt+F9 record, Alt+F8 pause,
/// Alt+F1 screenshot, Alt+F2 screenshot of the window in front, Alt+F3 bookmark.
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

        // Hotkeys registered without a window arrive in this thread's message queue.
        for (id, key, name) in [(1, VK_F10, "F10"), (2, VK_F9, "F9"), (3, VK_F1, "F1"), (4, VK_F8, "F8"), (5, VK_F2, "F2"), (6, VK_F3, "F3")] {
            if RegisterHotKey(None, id, MOD_ALT | MOD_NOREPEAT, key.0 as u32).is_err() {
                shared.events.lock().unwrap().push(Event::Failed(format!("Alt + {name} is in use by another program, so that hotkey is off")));
            }
        }

        let act = |action: usize| match action {
            1 => engine.send(Command::SaveClip { last: Duration::from_secs(shared.clip.load(Relaxed)) }),
            2 => engine.send(Command::Record(engine.snapshot().recording.is_none())),
            3 => engine.send(Command::Screenshot { window: false }),
            4 => engine.send(Command::Pause(!engine.snapshot().paused)),
            5 => engine.send(Command::Screenshot { window: true }),
            6 => engine.send(Command::Bookmark),
            _ => {}
        };
        while !shared.stop.load(Relaxed) {
            let mut message = MSG::default();
            while PeekMessageW(&mut message, None, 0, 0, PM_REMOVE).as_bool() {
                // The low word of lParam says what happened to the icon.
                let click = message.lParam.0 as u32 & 0xFFFF;
                match message.message {
                    WM_HOTKEY => act(message.wParam.0),
                    TRAY if click == WM_LBUTTONUP => shared.show.store(true, Relaxed),
                    TRAY if click == WM_RBUTTONUP => match menu(window, engine.snapshot().recording.is_some()) {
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
            std::thread::sleep(Duration::from_millis(30));
        }
        let _ = Shell_NotifyIconW(NIM_DELETE, &tray);
        let _ = DestroyWindow(window);
    })
}

const MENU_OPEN: usize = 10;
const MENU_QUIT: usize = 11;

/// Shows the tray menu at the pointer and returns what was picked: a hotkey
/// action number, `MENU_OPEN`, `MENU_QUIT`, or 0 for nothing.
unsafe fn menu(window: HWND, recording: bool) -> usize {
    unsafe {
        let Ok(menu) = CreatePopupMenu() else { return 0 };
        let _ = AppendMenuW(menu, MF_STRING, MENU_OPEN, w!("Open Glassview"));
        let _ = SetMenuDefaultItem(menu, MENU_OPEN as u32, 0);
        let _ = AppendMenuW(menu, MF_SEPARATOR, 0, None);
        let _ = AppendMenuW(menu, MF_STRING, 1, w!("Save clip\tAlt+F10"));
        let _ = AppendMenuW(menu, MF_STRING, 2, if recording { w!("Stop recording\tAlt+F9") } else { w!("Start recording\tAlt+F9") });
        let _ = AppendMenuW(menu, MF_STRING, 3, w!("Screenshot\tAlt+F1"));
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
