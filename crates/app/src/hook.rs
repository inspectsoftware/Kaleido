//! The switcher's keys, as Alt + Tab's: while a modifier is held (Win unless
//! the user changes it), one key moves the selection left and another right
//! (O and P), and letting go of the modifier puts the selected entry on the
//! output window.
//!
//! Hotkeys registered with Windows cannot say when a modifier is let go, nor
//! keep a key from the game, so these are read with a low-level keyboard hook
//! on a thread of its own. Windows calls the hook for every key pressed on the
//! PC and waits for its answer, and quietly removes a hook that is slow, so the
//! hook does nothing but feed `Machine`, plain logic, and post what it says to
//! the background thread. While the modifier is held the two keys are
//! swallowed, so the game never sees them. A Win (or Alt) let go of with no
//! other key seen in between opens the Start menu (or a menu bar): after the
//! switcher has had the keys, a key nobody uses is pressed first, as
//! PowerToys does, so it does not.
use std::{
    cell::RefCell,
    sync::{
        Arc, Mutex,
        atomic::{AtomicBool, Ordering::Relaxed},
        mpsc::Sender,
    },
    thread::JoinHandle,
};
use windows::Win32::{
    Foundation::{HWND, LPARAM, LRESULT, WPARAM},
    System::{
        LibraryLoader::GetModuleHandleW,
        Threading::{GetCurrentThread, GetCurrentThreadId, SetThreadPriority, THREAD_PRIORITY_HIGHEST},
    },
    UI::{
        Input::KeyboardAndMouse::{GetAsyncKeyState, INPUT, INPUT_0, INPUT_KEYBOARD, KEYBDINPUT, KEYEVENTF_KEYUP, SendInput, VIRTUAL_KEY},
        WindowsAndMessaging::*,
    },
};

/// The modifiers the switcher can be held with, in the order the Hotkeys page
/// offers them. Win + Alt is the default: Win + O and Win + P alone are
/// Windows' own (orientation lock, the Project menu), and with Alt as well no
/// Windows shortcut is in the way.
pub const HOLDS: [&str; 6] = ["Win", "Alt", "Ctrl", "Ctrl + Alt", "Shift", "Win + Alt"];
/// The place of the default hold in `HOLDS`.
pub const DEFAULT_HOLD: usize = 5;

// One bit for each modifier key, left and right apart: letting go of one
// while the other is held still holds the modifier.
const LWIN: u8 = 1;
const RWIN: u8 = 2;
const LALT: u8 = 4;
const RALT: u8 = 8;
const LCTRL: u8 = 16;
const RCTRL: u8 = 32;
const LSHIFT: u8 = 64;
const RSHIFT: u8 = 128;
const WIN: u8 = LWIN | RWIN;
const ALT: u8 = LALT | RALT;
const CTRL: u8 = LCTRL | RCTRL;
const SHIFT: u8 = LSHIFT | RSHIFT;

/// Windows' code for Esc.
const ESC: u32 = 0x1B;
/// A key code Windows leaves unassigned: pressed to keep the Start menu shut.
const NOBODY: u16 = 0xE8;
/// Marks the keys Kaleido itself sends, so the hook passes them by.
const OURS: usize = 0x4B41_4C45;

/// A modifier key's bit, by Windows' key code; 0 for any other key.
fn bit(code: u32) -> u8 {
    match code {
        0x5B => LWIN,
        0x5C => RWIN,
        0xA4 | 0x12 => LALT,
        0xA5 => RALT,
        0xA2 | 0x11 => LCTRL,
        0xA3 => RCTRL,
        0xA0 | 0x10 => LSHIFT,
        0xA1 => RSHIFT,
        _ => 0,
    }
}

/// Every key code that has a bit, to ask Windows which are really down.
const MODIFIERS: [u32; 8] = [0x5B, 0x5C, 0xA4, 0xA5, 0xA2, 0xA3, 0xA0, 0xA1];

/// The switcher's keys: the modifier (a place in `HOLDS`) and Windows' codes
/// of the keys that move left and right.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub struct Keys {
    pub hold: usize,
    pub left: u32,
    pub right: u32,
}

impl Keys {
    /// The modifier keys that make up the hold.
    fn bits(&self) -> u8 {
        match self.hold {
            0 => WIN,
            1 => ALT,
            2 => CTRL,
            3 => CTRL | ALT,
            5 => WIN | ALT,
            _ => SHIFT,
        }
    }

    /// Whether the hold is held, with these modifier keys down.
    fn held(&self, down: u8) -> bool {
        match self.hold {
            3 => down & CTRL != 0 && down & ALT != 0,
            5 => down & WIN != 0 && down & ALT != 0,
            _ => down & self.bits() != 0,
        }
    }
}

/// What the keys tell the switcher.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Said {
    /// Open, with the selection moved this many places from what is on show.
    Open(i32),
    /// Move the selection this many places.
    Move(i32),
    /// The modifier was let go of: put the selection on the output window.
    Commit,
    /// Esc: close without changing anything.
    Cancel,
}

/// What becomes of one key.
#[derive(Clone, Copy, PartialEq, Eq, Debug, Default)]
pub struct Heard {
    /// Keep the key from every program.
    pub swallow: bool,
    pub said: Option<Said>,
    /// Press the key nobody uses first, so that letting go of Win or Alt
    /// opens neither the Start menu nor a menu bar.
    pub mask: bool,
}

/// The keys' logic, fed every key the hook sees.
#[derive(Default, Debug)]
pub struct Machine {
    /// `None` while the user has set keys that cannot be used.
    pub keys: Option<Keys>,
    /// While the Hotkeys page waits for keys, every key reaches it.
    pub paused: bool,
    /// The modifier keys down now.
    down: u8,
    /// The switcher is open, and whether the keys opened it or moved in it:
    /// then letting go of the modifier puts the selection on show.
    open: Option<bool>,
    /// A key was swallowed while the modifier was held.
    used: bool,
    /// Keys whose press was swallowed: their release is swallowed too.
    swallowed: Vec<u32>,
}

impl Machine {
    /// One key pressed or let go of. `really_down` asks Windows whether a key
    /// is down: a release the hook never saw (the sign-in screen came up
    /// meanwhile, say) would otherwise leave a modifier held for good, and
    /// the two keys would never reach anything again.
    pub fn key(&mut self, code: u32, pressed: bool, really_down: &dyn Fn(u32) -> bool) -> Heard {
        let mut heard = Heard::default();
        let bit = bit(code);
        if bit != 0 {
            let was = self.held();
            if pressed {
                self.down |= bit;
            } else {
                self.down &= !bit;
            }
            if !pressed && self.used && bit & (WIN | ALT) != 0 {
                heard.mask = true;
            }
            if was && !self.held() && self.open == Some(true) {
                self.open = None;
                heard.said = Some(Said::Commit);
            }
            if self.keys.is_none_or(|keys| self.down & keys.bits() == 0) {
                self.used = false;
            }
            return heard;
        }
        if !pressed {
            if let Some(at) = self.swallowed.iter().position(|&key| key == code) {
                self.swallowed.remove(at);
                heard.swallow = true;
            }
            return heard;
        }
        if code == ESC && self.open.is_some() {
            self.open = None;
            self.swallowed.push(code);
            return Heard { swallow: true, said: Some(Said::Cancel), mask: false };
        }
        let Some(keys) = self.keys.filter(|_| !self.paused) else { return heard };
        let step = match code {
            code if code == keys.left => -1,
            code if code == keys.right => 1,
            _ => return heard,
        };
        if self.held() {
            self.down &= MODIFIERS.iter().filter(|&&code| really_down(code)).fold(0, |down, &code| down | self::bit(code));
        }
        if !self.held() {
            return heard;
        }
        self.used = true;
        if !self.swallowed.contains(&code) {
            self.swallowed.push(code);
        }
        let said = if self.open.is_none() { Said::Open(step) } else { Said::Move(step) };
        self.open = Some(true);
        Heard { swallow: true, said: Some(said), mask: false }
    }

    fn held(&self) -> bool {
        self.keys.is_some_and(|keys| keys.held(self.down))
    }

    /// The switcher was opened by a click: it stays open until a pick or Esc.
    pub fn opened(&mut self) {
        self.open.get_or_insert(false);
    }

    /// The switcher closed by itself: a click picked, or the user went elsewhere.
    pub fn closed(&mut self) {
        self.open = None;
    }

    /// For the background thread while the switcher is open by its keys: a
    /// modifier let go of without the hook hearing it still puts the
    /// selection on show.
    pub fn check(&mut self, really_down: &dyn Fn(u32) -> bool) -> Option<Said> {
        if self.open != Some(true) {
            return None;
        }
        self.down &= MODIFIERS.iter().filter(|&&code| really_down(code)).fold(0, |down, &code| down | bit(code));
        (!self.held()).then(|| {
            self.open = None;
            Said::Commit
        })
    }
}

/// Whether Windows says a key is down.
pub fn really_down(code: u32) -> bool {
    unsafe { GetAsyncKeyState(code as i32) < 0 }
}

/// What the hook's thread needs, kept where the hook callback can reach it.
struct Hooked {
    machine: Arc<Mutex<Machine>>,
    paused: Arc<AtomicBool>,
    tell: Sender<Said>,
    /// The background thread's window, told by a message that keys came.
    wake: HWND,
    message: u32,
}

thread_local! {
    static HOOKED: RefCell<Option<Hooked>> = const { RefCell::new(None) };
}

unsafe extern "system" fn heard(code: i32, wparam: WPARAM, lparam: LPARAM) -> LRESULT {
    unsafe {
        if code == HC_ACTION as i32 {
            let info = &*(lparam.0 as *const KBDLLHOOKSTRUCT);
            let pressed = matches!(wparam.0 as u32, WM_KEYDOWN | WM_SYSKEYDOWN);
            let answer = (info.dwExtraInfo != OURS)
                .then(|| {
                    HOOKED.with_borrow(|hooked| {
                        let hooked = hooked.as_ref()?;
                        let mut machine = hooked.machine.lock().unwrap_or_else(|poisoned| poisoned.into_inner());
                        machine.paused = hooked.paused.load(Relaxed);
                        let heard = machine.key(info.vkCode, pressed, &really_down);
                        drop(machine);
                        if let Some(said) = heard.said {
                            let _ = hooked.tell.send(said);
                            let _ = PostMessageW(Some(hooked.wake), hooked.message, WPARAM(0), LPARAM(0));
                        }
                        Some(heard)
                    })
                })
                .flatten();
            if let Some(answer) = answer {
                if answer.mask {
                    let key = |flags| INPUT { r#type: INPUT_KEYBOARD, Anonymous: INPUT_0 { ki: KEYBDINPUT { wVk: VIRTUAL_KEY(NOBODY), wScan: 0, dwFlags: flags, time: 0, dwExtraInfo: OURS } } };
                    SendInput(&[key(Default::default()), key(KEYEVENTF_KEYUP)], size_of::<INPUT>() as i32);
                }
                if answer.swallow {
                    return LRESULT(1);
                }
            }
        }
        CallNextHookEx(None, code, wparam, lparam)
    }
}

/// The hook and its thread. Dropping it takes the hook away.
pub struct Hook {
    thread: u32,
    handle: Option<JoinHandle<()>>,
}

impl Hook {
    /// Starts the hook. What the keys say goes to `tell`, and `message` is
    /// posted to `wake` each time. `None` if Windows refused the hook.
    pub fn start(machine: Arc<Mutex<Machine>>, paused: Arc<AtomicBool>, tell: Sender<Said>, wake: HWND, message: u32) -> Option<Self> {
        let (started, answer) = std::sync::mpsc::channel();
        let wake = wake.0 as isize;
        let handle = std::thread::Builder::new()
            .name("kaleido-keys".into())
            .spawn(move || unsafe {
                // Every key on the PC waits for this thread: it must never wait for anything else.
                let _ = SetThreadPriority(GetCurrentThread(), THREAD_PRIORITY_HIGHEST);
                HOOKED.with_borrow_mut(|hooked| *hooked = Some(Hooked { machine, paused, tell, wake: HWND(wake as _), message }));
                let instance = GetModuleHandleW(None).unwrap_or_default();
                let Ok(hook) = SetWindowsHookExW(WH_KEYBOARD_LL, Some(heard), Some(instance.into()), 0) else {
                    let _ = started.send(None);
                    return;
                };
                let _ = started.send(Some(GetCurrentThreadId()));
                let mut message = MSG::default();
                while GetMessageW(&mut message, None, 0, 0).as_bool() {
                    DispatchMessageW(&message);
                }
                let _ = UnhookWindowsHookEx(hook);
            })
            .ok()?;
        match answer.recv() {
            Ok(Some(thread)) => Some(Self { thread, handle: Some(handle) }),
            _ => {
                let _ = handle.join();
                None
            }
        }
    }
}

impl Drop for Hook {
    fn drop(&mut self) {
        unsafe {
            let _ = PostThreadMessageW(self.thread, WM_QUIT, WPARAM(0), LPARAM(0));
        }
        if let Some(handle) = self.handle.take() {
            let _ = handle.join();
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const O: u32 = 0x4F;
    const P: u32 = 0x50;
    const LEFT_WIN: u32 = 0x5B;
    const LEFT_ALT: u32 = 0xA4;
    const LEFT_CTRL: u32 = 0xA2;

    fn machine(hold: usize) -> Machine {
        Machine { keys: Some(Keys { hold, left: O, right: P }), ..Default::default() }
    }

    /// Windows agrees with the hook about every key.
    fn agreed(_: u32) -> bool {
        true
    }

    fn press(machine: &mut Machine, code: u32) -> Heard {
        machine.key(code, true, &agreed)
    }

    fn release(machine: &mut Machine, code: u32) -> Heard {
        machine.key(code, false, &agreed)
    }

    #[test]
    fn holding_win_the_keys_open_and_move_and_letting_go_commits() {
        let mut keys = machine(0);
        assert_eq!(press(&mut keys, LEFT_WIN), Heard::default(), "Win itself always goes through");
        assert_eq!(press(&mut keys, P), Heard { swallow: true, said: Some(Said::Open(1)), mask: false });
        assert_eq!(release(&mut keys, P), Heard { swallow: true, said: None, mask: false }, "the release of a swallowed key is swallowed too");
        // Held down, a key repeats: each repeat moves on.
        assert_eq!(press(&mut keys, P).said, Some(Said::Move(1)));
        assert_eq!(press(&mut keys, P).said, Some(Said::Move(1)));
        release(&mut keys, P);
        assert_eq!(press(&mut keys, O).said, Some(Said::Move(-1)));
        release(&mut keys, O);
        assert_eq!(release(&mut keys, LEFT_WIN), Heard { swallow: false, said: Some(Said::Commit), mask: true }, "the Start menu is kept shut");
        // Without Win, O and P are anybody's.
        assert_eq!(press(&mut keys, O), Heard::default());
        assert_eq!(release(&mut keys, O), Heard::default());
        // Win alone, pressed and let go of, still opens the Start menu.
        press(&mut keys, LEFT_WIN);
        assert_eq!(release(&mut keys, LEFT_WIN), Heard::default());
    }

    #[test]
    fn esc_closes_without_a_pick_and_the_start_menu_stays_shut() {
        let mut keys = machine(0);
        press(&mut keys, LEFT_WIN);
        press(&mut keys, O);
        assert_eq!(press(&mut keys, ESC), Heard { swallow: true, said: Some(Said::Cancel), mask: false });
        assert!(release(&mut keys, ESC).swallow);
        assert_eq!(release(&mut keys, LEFT_WIN), Heard { swallow: false, said: None, mask: true }, "no pick after Esc, but O was taken: no Start menu");
        // Esc with the switcher closed is the game's.
        assert_eq!(press(&mut keys, ESC), Heard::default());
    }

    #[test]
    fn either_win_key_holds_and_both_must_go() {
        let mut keys = machine(0);
        press(&mut keys, LEFT_WIN);
        press(&mut keys, 0x5C);
        press(&mut keys, P);
        assert_eq!(release(&mut keys, LEFT_WIN).said, None, "the right Win key still holds");
        assert_eq!(release(&mut keys, 0x5C).said, Some(Said::Commit));
    }

    #[test]
    fn ctrl_and_alt_must_both_be_held() {
        let mut keys = machine(3);
        press(&mut keys, LEFT_CTRL);
        assert!(!press(&mut keys, P).swallow, "Ctrl alone is not the hold");
        release(&mut keys, P);
        press(&mut keys, LEFT_ALT);
        assert_eq!(press(&mut keys, P).said, Some(Said::Open(1)));
        release(&mut keys, P);
        assert_eq!(release(&mut keys, LEFT_CTRL), Heard { swallow: false, said: Some(Said::Commit), mask: false });
        assert!(release(&mut keys, LEFT_ALT).mask, "Alt let go of after the switcher had the keys opens no menu bar");
    }

    #[test]
    fn win_and_alt_must_both_be_held_and_neither_opens_a_menu_after() {
        let mut keys = machine(DEFAULT_HOLD);
        press(&mut keys, LEFT_WIN);
        assert!(!press(&mut keys, O).swallow, "Win alone is not the hold: Win + O stays Windows' own");
        release(&mut keys, O);
        press(&mut keys, LEFT_ALT);
        assert_eq!(press(&mut keys, O).said, Some(Said::Open(-1)));
        release(&mut keys, O);
        assert_eq!(press(&mut keys, P).said, Some(Said::Move(1)));
        release(&mut keys, P);
        assert_eq!(release(&mut keys, LEFT_ALT), Heard { swallow: false, said: Some(Said::Commit), mask: true }, "no menu bar");
        assert!(release(&mut keys, LEFT_WIN).mask, "no Start menu");
    }

    #[test]
    fn a_click_opened_switcher_waits_for_a_pick_or_esc() {
        let mut keys = machine(0);
        keys.opened();
        press(&mut keys, LEFT_WIN);
        assert_eq!(release(&mut keys, LEFT_WIN).said, None, "letting go of a modifier it was not opened with picks nothing");
        assert_eq!(press(&mut keys, ESC).said, Some(Said::Cancel));
        keys.opened();
        keys.closed();
        assert_eq!(press(&mut keys, ESC), Heard::default(), "closed by a click: Esc is the game's again");
    }

    #[test]
    fn nothing_is_taken_while_the_hotkeys_page_waits_for_keys() {
        let mut keys = machine(0);
        keys.paused = true;
        press(&mut keys, LEFT_WIN);
        assert_eq!(press(&mut keys, O), Heard::default());
        keys.keys = None;
        keys.paused = false;
        assert_eq!(press(&mut keys, O), Heard::default(), "keys that cannot be used take nothing");
    }

    #[test]
    fn a_release_the_hook_missed_does_not_keep_the_keys_for_good() {
        let mut keys = machine(0);
        press(&mut keys, LEFT_WIN);
        // Win was let go of while the sign-in screen had the keyboard.
        assert_eq!(keys.key(O, true, &|_| false), Heard::default(), "Windows says Win is up: O is typed");
        assert_eq!(release(&mut keys, O), Heard::default());
        // And the open switcher picks when the background thread finds Win up.
        press(&mut keys, LEFT_WIN);
        press(&mut keys, P);
        assert_eq!(keys.check(&agreed), None, "still held");
        assert_eq!(keys.check(&|_| false), Some(Said::Commit));
        assert_eq!(keys.check(&|_| false), None, "once");
    }
}
