//! What must keep working while the window is minimised or behind a game: the
//! global hotkeys, and the sound that confirms a clip was saved.
use glassview_engine::{Command, Engine, Event};
use std::{
    sync::{
        Arc, Mutex,
        atomic::{AtomicBool, Ordering::Relaxed},
    },
    thread::JoinHandle,
    time::Duration,
};
use windows::Win32::UI::{
    Input::KeyboardAndMouse::{MOD_ALT, MOD_NOREPEAT, RegisterHotKey, VK_F1, VK_F9, VK_F10},
    WindowsAndMessaging::{MSG, PM_REMOVE, PeekMessageW, WM_HOTKEY},
};

/// What the window shares with the background thread.
#[derive(Clone)]
pub struct Shared {
    /// Engine events, passed on for the window to show.
    pub events: Arc<Mutex<Vec<Event>>>,
    /// Play a sound when a clip is saved.
    pub sound: Arc<AtomicBool>,
    /// Set to end the thread.
    pub stop: Arc<AtomicBool>,
}

/// The keys are fixed for now: Alt+F10 clip, Alt+F9 record, Alt+F1 screenshot.
pub fn start(engine: Arc<Engine>, shared: Shared, wake: impl Fn() + Send + 'static) -> JoinHandle<()> {
    std::thread::spawn(move || {
        // Hotkeys registered without a window arrive in this thread's message queue.
        for (id, key, name) in [(1, VK_F10, "F10"), (2, VK_F9, "F9"), (3, VK_F1, "F1")] {
            if unsafe { RegisterHotKey(None, id, MOD_ALT | MOD_NOREPEAT, key.0 as u32) }.is_err() {
                shared.events.lock().unwrap().push(Event::Failed(format!("Alt + {name} is in use by another program, so that hotkey is off")));
            }
        }
        while !shared.stop.load(Relaxed) {
            let mut message = MSG::default();
            while unsafe { PeekMessageW(&mut message, None, 0, 0, PM_REMOVE) }.as_bool() {
                if message.message != WM_HOTKEY {
                    continue;
                }
                match message.wParam.0 {
                    // The engine gives what it has when asked for more than it holds.
                    1 => engine.send(Command::SaveClip { last: Duration::from_secs(3600) }),
                    2 => engine.send(Command::Record(engine.snapshot().recording.is_none())),
                    3 => engine.send(Command::Screenshot),
                    _ => {}
                }
            }
            let events = engine.events();
            if !events.is_empty() {
                if shared.sound.load(Relaxed) && events.iter().any(|e| matches!(e, Event::ClipSaved(_))) {
                    crate::win::beep();
                }
                shared.events.lock().unwrap().extend(events);
                wake();
            }
            std::thread::sleep(Duration::from_millis(30));
        }
    })
}
