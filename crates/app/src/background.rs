//! What must keep working while the window is hidden, minimised or behind a game:
//! the tray icon, the global hotkeys, and the sound that confirms a saved clip.
use crate::switcher::{Choice, Done, Picked};
use kaleido_engine::{Command, Engine, Event, StagePick, StageSource};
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
        System::{DataExchange::COPYDATASTRUCT, LibraryLoader::GetModuleHandleW},
        UI::{
            Input::KeyboardAndMouse::{HOT_KEY_MODIFIERS, MOD_NOREPEAT, RegisterHotKey, UnregisterHotKey},
            Shell::{NIF_ICON, NIF_MESSAGE, NIF_TIP, NIM_ADD, NIM_DELETE, NOTIFYICONDATAW, Shell_NotifyIconW},
            WindowsAndMessaging::*,
        },
    },
    core::{HSTRING, PCWSTR, w},
};

/// The class of the hidden window that owns the tray icon. It is also how a second
/// Kaleido finds the first. A copy run with `KALEIDO_DATA` (a test run) uses
/// another name, so it neither finds nor disturbs the user's own Kaleido.
fn class() -> PCWSTR {
    if std::env::var_os("KALEIDO_DATA").is_some() { w!("KaleidoTrayTest") } else { w!("KaleidoTray") }
}
/// The tray icon was clicked.
const TRAY: u32 = WM_APP + 1;
/// "Show your window": posted by a second Kaleido, which then exits.
const SHOW: u32 = WM_APP + 2;
/// "Quit": posted by anything that needs Kaleido gone, such as a test.
const QUIT: u32 = WM_APP + 3;
/// The switcher's keys said something: posted by the keyboard hook.
const SWITCH: u32 = WM_APP + 4;
/// Forwarded from `handle` when Explorer delivers `TRAY` via `SendMessage` instead of `PostMessage`.
const TRAY_CALLBACK: u32 = WM_APP + 5;

/// Windows is shutting down, or an installer asked us to close. Set from the
/// hidden window's own message handler, which has nowhere else to put it.
static ENDING: AtomicBool = AtomicBool::new(false);
/// `WM_COPYDATA` tag for CLI `--cmd <action>` messages forwarded by a second instance.
const COPYDATA_CMD: usize = 0x4B44_0001;
static CLI_COMMANDS: std::sync::Mutex<Vec<String>> = std::sync::Mutex::new(Vec::new());

/// What the window shares with the background thread.
#[derive(Clone, Default)]
pub struct Shared {
    /// Engine events, passed on for the window to show.
    pub events: Arc<Mutex<Vec<Event>>>,
    /// Play a sound when a clip is saved.
    pub sound: Arc<AtomicBool>,
    /// How many seconds the clip hotkey saves.
    pub clip: Arc<AtomicU64>,
    /// The user asked for the window, from the tray or by starting Kaleido again.
    pub show: Arc<AtomicBool>,
    /// The view the window should open on when it shows, as `Page::of_view` + 1;
    /// 0 leaves it as it was. Set by the overlay's Gallery and Settings.
    pub show_view: Arc<AtomicUsize>,
    /// The window's Overlay button: open the overlay, or put it away.
    pub overlay_asked: Arc<AtomicBool>,
    /// The window's "Discord sees": open the switcher for the mouse.
    pub choose_asked: Arc<AtomicBool>,
    /// The programs muted for the stream, for the switcher.
    pub stage_muted: Arc<Mutex<Vec<String>>>,
    /// How long instant replay keeps, in seconds, for the overlay.
    pub replay_length: Arc<AtomicU64>,
    /// Keep the output window for Discord out of sight (`stage_place`).
    pub stage_hidden: Arc<AtomicBool>,
    /// The user chose Quit in the tray menu, or Windows is closing us.
    pub quit: Arc<AtomicBool>,
    /// The user chose "Check for updates" in the tray menu.
    pub check_update: Arc<AtomicBool>,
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
    pub alerts: Arc<Mutex<Vec<Option<kaleido_engine::Alert>>>>,
    /// The sounds the four sound hotkeys play into the video.
    pub sounds: Arc<Mutex<Vec<Option<kaleido_engine::Sound>>>>,
    /// The switches the overlay shows, and the ones flipped in it.
    pub switches: Arc<Mutex<crate::overlay::Switches>>,
    /// The switcher's keys, as the hook reads them.
    pub switch: Arc<Mutex<crate::hook::Machine>>,
    /// The same as the user reads them: the modifier and the two keys.
    pub switch_keys: Arc<Mutex<[String; 3]>>,
    /// The pairs the switcher offers, the one used last first.
    pub stage_pairs: Arc<Mutex<Vec<String>>>,
    /// Current output folder, for "Open recordings folder" in the tray menu.
    pub folder: Arc<Mutex<std::path::PathBuf>>,
    /// One-off drag-to-snip region screenshot requested from hotkey or tray menu.
    pub snip: Arc<AtomicBool>,
    /// One-off drag-to-OCR text capture requested from hotkey, tray menu or API.
    pub ocr: Arc<AtomicBool>,
    /// Live stream toggle requested via remote API or CLI `--cmd`.
    pub stream_toggle: Arc<AtomicBool>,
    /// Per-game automatic profile switching rules `(program, profile_name)`.
    pub profile_rules: Arc<Mutex<Vec<(String, String)>>>,
    /// Profile name requested by automatic per-game switching for the UI thread to load.
    pub switch_profile: Arc<Mutex<Option<String>>>,
    /// Scene name requested via remote API or CLI `--cmd scene:<name>` for the UI thread to switch.
    pub switch_scene: Arc<Mutex<Option<String>>>,
    /// The scenes' names and the one on air, for the overlay.
    pub scenes: Arc<Mutex<(Vec<String>, usize)>>,
    /// A stream key is set, so the overlay can go live.
    pub stream_ready: Arc<AtomicBool>,
}

/// The action number that opens the output window's switcher for the mouse:
/// in the overlay and the tray menu. Not a hotkey: the switcher has keys of its own.
pub const CHOOSE: usize = 23;

/// A program's name for a message: its open window's, or its file's.
fn program_name(program: &str) -> String {
    kaleido_engine::open_windows().into_iter().find(|window| window.program.starts_with(program)).map_or_else(|| crate::switcher::named(program), |window| window.name)
}

/// What a program hotkey asks for: that program, or with it on show already,
/// the program in front again.
pub fn program_pick(program: &str, now: &StagePick) -> StagePick {
    let pick = StagePick::One(StageSource::Program(program.to_owned()));
    if *now == pick { StagePick::Front } else { pick }
}

/// If Kaleido is already running, asks it to show its window and returns true.
pub fn hand_over_to_running() -> bool {
    unsafe {
        match FindWindowW(class(), None) {
            Ok(running) => PostMessageW(Some(running), SHOW, WPARAM(0), LPARAM(0)).is_ok(),
            Err(_) => false,
        }
    }
}

/// Forwards a `--cmd <action>` CLI string to a running Kaleido instance via `WM_COPYDATA`.
pub fn send_cli_command(cmd: &str) -> bool {
    unsafe {
        let Ok(running) = FindWindowW(class(), None) else { return false };
        let bytes = cmd.as_bytes();
        let copy = COPYDATASTRUCT { dwData: COPYDATA_CMD, cbData: bytes.len() as u32, lpData: bytes.as_ptr() as *mut _ };
        SendMessageTimeoutW(running, WM_COPYDATA, WPARAM(0), LPARAM(&copy as *const _ as isize), SMTO_ABORTIFHUNG, 2000, None).0 != 0
    }
}

unsafe extern "system" fn handle(window: HWND, message: u32, wparam: WPARAM, lparam: LPARAM) -> LRESULT {
    if message == WM_CLOSE || (message == WM_ENDSESSION && wparam.0 != 0) {
        ENDING.store(true, Relaxed);
        return LRESULT(0);
    }
    if message == WM_COPYDATA {
        let copy = unsafe { &*(lparam.0 as *const COPYDATASTRUCT) };
        if copy.dwData == COPYDATA_CMD && copy.cbData > 0 && copy.cbData <= 4096 && !copy.lpData.is_null() {
            let bytes = unsafe { std::slice::from_raw_parts(copy.lpData as *const u8, copy.cbData as usize) };
            if let Ok(text) = std::str::from_utf8(bytes) {
                CLI_COMMANDS.lock().unwrap().push(text.to_owned());
                return LRESULT(1);
            }
        }
        return LRESULT(0);
    }
    if message == TRAY {
        unsafe {
            let _ = PostMessageW(Some(window), TRAY_CALLBACK, wparam, lparam);
        }
        return LRESULT(0);
    }
    unsafe { DefWindowProcW(window, message, wparam, lparam) }
}

/// Hotkey numbers are 1 to 6: clip, record, screenshot, pause, screenshot of the
/// window in front, bookmark; then 7 to 10 show programs 1 to 4 in the output
/// window, and 11 goes back to the program in front; 12 opens or closes the
/// overlay; 13 to 16 show alert pictures 1 to 4, and 17 to 20 play alert
/// sounds 1 to 4; 21 marks a region for a screenshot and 22 text to copy; 23
/// (`CHOOSE`, the overlay and the tray menu only) opens the output window's
/// switcher. The keys themselves are the user's (`Shared::keys`).
pub fn start(engine: Arc<Engine>, shared: Shared, wake: impl Fn() + Send + 'static) -> JoinHandle<()> {
    std::thread::spawn(move || unsafe {
        let instance = GetModuleHandleW(None).unwrap_or_default();
        RegisterClassW(&WNDCLASSW { lpfnWndProc: Some(handle), hInstance: instance.into(), lpszClassName: class(), ..Default::default() });
        let window = CreateWindowExW(WINDOW_EX_STYLE(0), class(), w!("Kaleido tray"), WINDOW_STYLE(0), 0, 0, 0, 0, None, None, Some(instance.into()), None).unwrap_or_default();
        // The exe's own icon is resource 1.
        let icon = LoadIconW(Some(instance.into()), PCWSTR(1 as _)).or_else(|_| LoadIconW(None, IDI_APPLICATION)).unwrap_or_default();
        let mut tray = NOTIFYICONDATAW { cbSize: size_of::<NOTIFYICONDATAW>() as u32, hWnd: window, uID: 1, uFlags: NIF_MESSAGE | NIF_ICON | NIF_TIP, uCallbackMessage: TRAY, hIcon: icon, ..Default::default() };
        for (slot, unit) in tray.szTip.iter_mut().zip(concat!("Kaleido v", env!("CARGO_PKG_VERSION")).encode_utf16()) {
            *slot = unit;
        }
        let _ = Shell_NotifyIconW(NIM_ADD, &tray);
        // Explorer announces this when it restarts and has lost every tray icon.
        let taskbar_created = RegisterWindowMessageW(w!("TaskbarCreated"));

        // The keys as they are registered now; empty while none are.
        let mut registered: Vec<(String, Option<(u32, u32)>)> = Vec::new();
        let mut auto = crate::auto::Auto::default();
        let mut last_profile: Option<String> = None;
        let mut looked = Instant::now();
        let mut mark = crate::mark::Mark::new();
        let mut overlay = crate::overlay::Overlay::new();
        let mut switcher = crate::switcher::Switcher::new();
        // The switcher's keys, read by a hook on a thread of its own.
        let (tell, said) = std::sync::mpsc::channel();
        // Without a switcher to show (an older Windows) the keys are left alone.
        let hook = switcher.as_ref().and_then(|_| crate::hook::Hook::start(shared.switch.clone(), shared.keys_paused.clone(), tell, window, SWITCH));
        if switcher.is_some() && hook.is_none() {
            shared.events.lock().unwrap().push(Event::Failed("Windows did not let Kaleido read the switcher's keys: open it from the overlay or the tray menu".into()));
        }
        // What the output window shows as last asked for, for the overlay and
        // the switcher to show: the engine does not report it. It follows the
        // program in front again whenever the output window stops showing
        // listed programs, as the engine's own feed starts again then.
        let current = std::cell::RefCell::new(StagePick::Front);
        let mut placed = crate::stage_place::Placed::default();
        let mut mark_looked = Instant::now() - Duration::from_secs(1);
        let mut picks_before = false;
        // What hotkeys and clicks picked, to carry out once their messages are handled.
        let chosen = std::cell::RefCell::new(Vec::<Picked>::new());
        // The switcher asked for from the overlay or the tray, and what became of it.
        let (mut choose_open, mut finished) = (false, Vec::<Done>::new());
        let shown = |current: &StagePick| {
            let switches = shared.switches.lock().unwrap();
            match (switches.stage, switches.stage_picks) {
                (false, _) => None,
                (true, false) => Some(Choice::Recorded),
                (true, true) => Some(Choice::Show(current.clone())),
            }
        };

        let toggle_overlay = |overlay: &mut Option<crate::overlay::Overlay>| {
            let failed = match overlay {
                Some(overlay) => overlay.toggle().err(),
                None => Some("This Windows cannot keep the overlay out of recordings, so it is not shown: that needs Windows 10 version 2004 or later".to_owned()),
            };
            shared.events.lock().unwrap().extend(failed.map(Event::Failed));
        };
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
                    let pick = program_pick(&program, &current.borrow());
                    let name = if pick == StagePick::Front { "the program in front".to_owned() } else { program_name(&program) };
                    chosen.borrow_mut().push(Picked { choice: Choice::Show(pick), name, pair: None, mode: 0 });
                }
            }
            11 => chosen.borrow_mut().push(Picked { choice: Choice::Show(StagePick::Front), name: "Follow me".into(), pair: None, mode: 0 }),
            13..=16 => match shared.alerts.lock().unwrap().get(action - 13).cloned().flatten() {
                Some(alert) => engine.send(Command::Alert(alert)),
                None => shared.events.lock().unwrap().push(Event::Failed(format!("Picture {} has no file yet (Alerts page)", action - 12))),
            },
            17..=20 => match shared.sounds.lock().unwrap().get(action - 17).cloned().flatten() {
                Some(sound) => engine.send(Command::Sound(sound)),
                None => shared.events.lock().unwrap().push(Event::Failed(format!("Sound {} has no file yet (Alerts page)", action - 16))),
            },
            21 => shared.snip.store(true, Relaxed),
            22 => shared.ocr.store(true, Relaxed),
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
            if let Some(mark) = &mut mark {
                let setting = shared.mark.load(Relaxed);
                if setting == 0 {
                    mark.set(None, 0);
                } else if mark_looked.elapsed() >= Duration::from_millis(200) {
                    mark_looked = Instant::now();
                    let state = engine.snapshot();
                    let live = state.streaming.filter(|_| state.stream_live);
                    let words = match (setting, state.recording, live, state.replay) {
                        (1 | 2, Some(time), ..) => Some((format!("{} {}:{:02}", if state.paused { "PAUSED" } else { "REC" }, time.as_secs() / 60, time.as_secs() % 60), !state.paused)),
                        (1 | 2, None, Some(time), _) => Some((format!("LIVE {}:{:02}", time.as_secs() / 60, time.as_secs() % 60), true)),
                        (2, None, None, Some(_)) => Some(("REPLAY".to_owned(), false)),
                        _ => None,
                    };
                    mark.set(words.as_ref().map(|(text, red)| (text.as_str(), *red)), shared.mark_corner.load(Relaxed));
                }
            }
            if looked.elapsed() >= Duration::from_secs(1) {
                looked = Instant::now();
                let mode = shared.auto.load(Relaxed);
                let rules = shared.profile_rules.lock().unwrap().clone();
                let need_front = mode != 0 || auto.active() || !rules.is_empty();
                let front = need_front.then(kaleido_engine::foreground).flatten();
                if mode != 0 || auto.active() {
                    let listed = shared.auto_list.lock().unwrap().clone();
                    if let Some(on) = auto.step(mode, &listed, front.as_ref(), engine.snapshot().recording.is_some(), kaleido_engine::running) {
                        engine.send(Command::Record(on));
                    }
                }
                if let Some(front) = &front {
                    if let Some(prof) = crate::state::match_profile_rule(&rules, &front.program) {
                        if last_profile.as_deref() != Some(prof) {
                            last_profile = Some(prof.to_owned());
                            *shared.switch_profile.lock().unwrap() = Some(prof.to_owned());
                            wake();
                        }
                    }
                }
            }
            if shared.overlay_asked.swap(false, Relaxed) {
                toggle_overlay(&mut overlay);
            }
            if shared.choose_asked.swap(false, Relaxed) {
                choose_open = true;
            }
            let mut message = MSG::default();
            while PeekMessageW(&mut message, None, 0, 0, PM_REMOVE).as_bool() {
                // The low word of lParam says what happened to the icon.
                let click = message.lParam.0 as u32 & 0xFFFF;
                match message.message {
                    WM_HOTKEY if message.wParam.0 == 12 => toggle_overlay(&mut overlay),
                    WM_HOTKEY => act(message.wParam.0),
                    TRAY | TRAY_CALLBACK if matches!(click, WM_LBUTTONUP | WM_LBUTTONDBLCLK) => {
                        shared.show.store(true, Relaxed);
                    }
                    TRAY | TRAY_CALLBACK if matches!(click, WM_RBUTTONUP | WM_CONTEXTMENU) => {
                        let snap = engine.snapshot();
                        let (replay_on, mic_on) = {
                            let sw = shared.switches.lock().unwrap();
                            (sw.replay, sw.mic)
                        };
                        let clip_secs = shared.clip.load(Relaxed);
                        match menu(window, &snap, replay_on, mic_on, clip_secs, &registered, &switch_text(&shared)) {
                            MENU_OPEN => shared.show.store(true, Relaxed),
                            MENU_LIBRARY => {
                                shared.show_view.store(2, Relaxed);
                                shared.show.store(true, Relaxed);
                            }
                            MENU_TOGGLE_REPLAY => {
                                shared.switches.lock().unwrap().flipped.push("replay.on");
                            }
                            MENU_TOGGLE_MIC => {
                                shared.switches.lock().unwrap().flipped.push("audio.mic");
                            }
                            MENU_OVERLAY => toggle_overlay(&mut overlay),
                            MENU_FOLDER => {
                                let folder = shared.folder.lock().unwrap().clone();
                                if !folder.as_os_str().is_empty() {
                                    crate::win::open(&folder);
                                }
                            }
                            MENU_QUIT => shared.quit.store(true, Relaxed),
                            MENU_UPDATE => {
                                shared.check_update.store(true, Relaxed);
                                shared.show.store(true, Relaxed);
                            }
                            CHOOSE => choose_open = true,
                            action => act(action),
                        }
                    }
                    SWITCH => {
                        for heard in said.try_iter() {
                            match (&mut switcher, heard) {
                                (Some(open), crate::hook::Said::Open(by)) if !open.is_open() => {
                                    let entries = crate::switcher::entries(&crate::switcher::Desk::now(), &shared.stage_pairs.lock().unwrap());
                                    open.open(entries, shown(&current.borrow()).as_ref(), Some(by), keys_hint(&shared));
                                    open.set_muted(shared.stage_muted.lock().unwrap().clone());
                                }
                                (Some(open), heard) => {
                                    if let Some(done) = open.said(heard) {
                                        finished.push(done);
                                    }
                                }
                                (None, _) => {}
                            }
                        }
                    }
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
            let cli_cmds = std::mem::take(&mut *CLI_COMMANDS.lock().unwrap());
            for raw in cli_cmds {
                if let Some(cmd) = crate::api::parse_command(&raw) {
                    crate::api::dispatch(&cmd, &engine, &shared, &wake);
                }
            }
            let events = engine.events();
            if !events.is_empty() {
                if shared.sound.load(Relaxed) && events.iter().any(|e| matches!(e, Event::ClipSaved(_) | Event::Bookmarked)) {
                    crate::win::beep();
                }
                shared.events.lock().unwrap().extend(events);
                wake();
            }
            // The output window for Discord, out of sight or in it.
            crate::stage_place::keep(&mut placed, shared.stage_hidden.load(Relaxed));
            // The overlay paints again when what it shows changes or it was pointed at.
            if let Some(overlay) = overlay.as_mut().filter(|overlay| overlay.is_open()) {
                let view = crate::overlay::view(&engine.snapshot(), &shared, shown(&current.borrow()));
                match overlay.step(&view) {
                    Some(crate::overlay::Pick::Hotkey(CHOOSE)) => choose_open = true,
                    Some(crate::overlay::Pick::Hotkey(number)) => act(number),
                    Some(crate::overlay::Pick::Flip(key)) => {
                        shared.switches.lock().unwrap().flipped.push(key);
                        wake();
                    }
                    Some(crate::overlay::Pick::Open(view)) => {
                        shared.show_view.store(view + 1, Relaxed);
                        shared.show.store(true, Relaxed);
                        wake();
                    }
                    Some(crate::overlay::Pick::Clip(seconds)) => engine.send(Command::SaveClip { last: Duration::from_secs(seconds) }),
                    Some(crate::overlay::Pick::Live) => {
                        shared.stream_toggle.store(true, Relaxed);
                        wake();
                    }
                    Some(crate::overlay::Pick::Scene(at)) => {
                        *shared.switch_scene.lock().unwrap() = shared.scenes.lock().unwrap().0.get(at).cloned();
                        wake();
                    }
                    Some(crate::overlay::Pick::Close) | None => {}
                }
            }
            // The switcher, opened for the mouse; open with its keys; or after a pick, saying what is on show.
            if let Some(switcher) = &mut switcher {
                if std::mem::take(&mut choose_open) {
                    if switcher.is_open() {
                        switcher.close(true);
                        shared.switch.lock().unwrap().closed();
                    } else {
                        let entries = crate::switcher::entries(&crate::switcher::Desk::now(), &shared.stage_pairs.lock().unwrap());
                        switcher.open(entries, shown(&current.borrow()).as_ref(), None, "Click one to show it · Esc closes".into());
                        switcher.set_muted(shared.stage_muted.lock().unwrap().clone());
                        shared.switch.lock().unwrap().opened();
                    }
                }
                // A modifier let go of where the hook could not hear it still picks.
                if switcher.by_keys() {
                    let missed = shared.switch.lock().unwrap().check(&crate::hook::really_down);
                    if let Some(done) = missed.and_then(|said| switcher.said(said)) {
                        finished.push(done);
                    }
                }
                finished.extend(switcher.step());
            }
            for done in finished.drain(..) {
                match done {
                    // A mute: the switcher stays open; the window carries it out.
                    Done::Mute(program) => {
                        shared.switches.lock().unwrap().muted.push(program);
                        wake();
                        continue;
                    }
                    Done::Picked(picked) => chosen.borrow_mut().push(picked),
                    Done::Closed => {}
                }
                shared.switch.lock().unwrap().closed();
            }
            // What was picked: the window carries it out, as it may first have to
            // turn the output window on, or to listed programs.
            for picked in chosen.take() {
                match &picked.choice {
                    Choice::Show(pick) => drop(current.replace(pick.clone())),
                    Choice::Follow(set) => drop(current.replace(StagePick::Follow(set.clone()))),
                    Choice::Recorded => {}
                }
                if let Some(switcher) = &mut switcher {
                    switcher.say(format!("Kaleido Output: {}", picked.name));
                }
                shared.switches.lock().unwrap().picked.push(picked);
                wake();
            }
            let picks = shown(&current.borrow()).is_some_and(|choice| choice != Choice::Recorded);
            if picks_before && !picks {
                current.replace(StagePick::Front);
            }
            picks_before = picks;
            // Up to 30 ms, or until a message comes: the overlay answers the pointer at once.
            let _ = MsgWaitForMultipleObjects(None, false, 30, QS_ALLINPUT);
        }
        drop(hook);
        let _ = Shell_NotifyIconW(NIM_DELETE, &tray);
        let _ = DestroyWindow(window);
    })
}

/// The switcher's keys as "Win + Alt + O / P".
pub fn switch_text(shared: &Shared) -> String {
    let [hold, left, right] = shared.switch_keys.lock().unwrap().clone();
    format!("{hold} + {left} / {right}")
}

/// What the switcher says at its foot when its keys opened it.
fn keys_hint(shared: &Shared) -> String {
    let [hold, left, right] = shared.switch_keys.lock().unwrap().clone();
    format!("Let go of {hold} to show it · {left} and {right} move · A click shows one at once; + then another, two · Esc closes")
}

// Above every hotkey number.
const MENU_OPEN: usize = 100;
const MENU_QUIT: usize = 101;
const MENU_LIBRARY: usize = 103;
const MENU_TOGGLE_REPLAY: usize = 104;
const MENU_TOGGLE_MIC: usize = 105;
const MENU_OVERLAY: usize = 106;
const MENU_FOLDER: usize = 107;
const MENU_UPDATE: usize = 108;

/// Shows the tray menu at the pointer and returns what was picked: a hotkey
/// action number, `CHOOSE`, one of `MENU_*`, or 0 for nothing.
unsafe fn menu(
    window: HWND,
    snap: &kaleido_engine::Snapshot,
    replay_on: bool,
    mic_on: bool,
    clip_secs: u64,
    keys: &[(String, Option<(u32, u32)>)],
    switch: &str,
) -> usize {
    let key_of = |action: usize| keys.get(action.saturating_sub(1)).map_or("", |(text, _)| text.as_str());
    let label = |name: &str, key: &str| {
        if key.is_empty() { HSTRING::from(name) } else { HSTRING::from(format!("{name}\t{key}")) }
    };
    let recording = snap.recording.is_some();
    unsafe {
        let Ok(menu) = CreatePopupMenu() else { return 0 };
        let _ = AppendMenuW(menu, MF_STRING, MENU_OPEN, w!("Open Kaleido"));
        let _ = SetMenuDefaultItem(menu, MENU_OPEN as u32, 0);
        let _ = AppendMenuW(menu, MF_STRING, MENU_LIBRARY, w!("Open Library"));
        let _ = AppendMenuW(menu, MF_SEPARATOR, 0, None);

        let clip_label = format!("Save clip ({}:{:02})", clip_secs / 60, clip_secs % 60);
        let _ = AppendMenuW(menu, MF_STRING, 1, &label(&clip_label, key_of(1)));
        let _ = AppendMenuW(menu, MF_STRING, 2, &label(if recording { "Stop recording" } else { "Start recording" }, key_of(2)));
        if recording {
            let _ = AppendMenuW(menu, MF_STRING, 4, &label(if snap.paused { "Resume recording" } else { "Pause recording" }, key_of(4)));
        }
        if recording || snap.replay.is_some() {
            let _ = AppendMenuW(menu, MF_STRING, 6, &label("Bookmark", key_of(6)));
        }
        let _ = AppendMenuW(menu, MF_STRING, 3, &label("Screenshot", key_of(3)));
        let _ = AppendMenuW(menu, MF_STRING, 5, &label("Screenshot window", key_of(5)));
        let _ = AppendMenuW(menu, MF_STRING, 21, &label("Screenshot region", key_of(21)));
        let _ = AppendMenuW(menu, MF_STRING, 22, &label("Copy text from screen (OCR)", key_of(22)));
        let _ = AppendMenuW(menu, MF_SEPARATOR, 0, None);

        let _ = AppendMenuW(menu, MF_STRING | if replay_on { MF_CHECKED } else { MF_UNCHECKED }, MENU_TOGGLE_REPLAY, w!("Instant Replay"));
        let _ = AppendMenuW(menu, MF_STRING | if mic_on { MF_CHECKED } else { MF_UNCHECKED }, MENU_TOGGLE_MIC, w!("Microphone"));
        let _ = AppendMenuW(menu, MF_STRING, MENU_OVERLAY, &label("Open overlay", key_of(12)));
        let _ = AppendMenuW(menu, MF_STRING, CHOOSE, &label("Choose what Discord sees", switch));
        let _ = AppendMenuW(menu, MF_STRING, MENU_FOLDER, w!("Open recordings folder"));
        let _ = AppendMenuW(menu, MF_SEPARATOR, 0, None);
        let _ = AppendMenuW(menu, MF_STRING, MENU_UPDATE, w!("Check for updates"));
        let _ = AppendMenuW(menu, MF_STRING, MENU_QUIT, w!("Quit"));

        let mut at = POINT::default();
        let _ = GetCursorPos(&mut at);
        // Without these two calls the menu stays open when the user clicks elsewhere.
        let _ = SetForegroundWindow(window);
        let picked = TrackPopupMenu(menu, TPM_LEFTALIGN | TPM_BOTTOMALIGN | TPM_RETURNCMD | TPM_NONOTIFY | TPM_RIGHTBUTTON, at.x, at.y, None, window, None);
        let _ = PostMessageW(Some(window), WM_NULL, WPARAM(0), LPARAM(0));
        let _ = DestroyMenu(menu);
        picked.0 as usize
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_program_hotkey_again_goes_back_to_the_program_in_front() {
        let discord = StagePick::One(StageSource::Program("discord".into()));
        assert_eq!(program_pick("discord", &StagePick::Front), discord);
        assert_eq!(program_pick("discord", &discord), StagePick::Front);
        assert_eq!(program_pick("fortnite", &discord), StagePick::One(StageSource::Program("fortnite".into())), "another program takes its place");
        let pair = StagePick::Two(StageSource::Program("discord".into()), StageSource::Display(0));
        assert_eq!(program_pick("discord", &pair), discord, "a pair with it in is not it");
    }
}
