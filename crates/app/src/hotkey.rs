//! Hotkeys as the user sees them ("Ctrl + Shift + F9") and as Windows wants them
//! (modifier bits and a virtual-key code).
use eframe::egui::{Key, Modifiers};

/// Windows' modifier bits for a hotkey.
const ALT: u32 = 1;
const CTRL: u32 = 2;
const SHIFT: u32 = 4;

/// The keys with a name of their own, and Windows' code for each.
const NAMED: [(&str, u32); 11] = [("Insert", 0x2D), ("Delete", 0x2E), ("Home", 0x24), ("End", 0x23), ("PageUp", 0x21), ("PageDown", 0x22), ("Up", 0x26), ("Down", 0x28), ("Left", 0x25), ("Right", 0x27), ("Space", 0x20)];

/// Reads a hotkey from its text: `(modifiers, key)` for Windows. `None` if it is
/// not one Kaleido offers: an unknown key, or a letter, a digit, the space bar
/// or an arrow with nothing held, which would take that key away from typing.
pub fn parse(text: &str) -> Option<(u32, u32)> {
    let mut parts: Vec<&str> = text.split('+').map(str::trim).collect();
    let key = parts.pop()?;
    let mut modifiers = 0;
    for part in parts {
        modifiers |= match part {
            "Alt" => ALT,
            "Ctrl" => CTRL,
            "Shift" => SHIFT,
            _ => return None,
        };
    }
    let function = key.strip_prefix('F').and_then(|number| number.parse::<u32>().ok()).filter(|number| (1..=24).contains(number));
    let own = NAMED.iter().position(|(name, _)| *name == key);
    let code = match (function, own, key.as_bytes()) {
        (Some(number), ..) => 0x6F + number,
        (None, Some(at), _) => NAMED[at].1,
        // Letters and digits are their own codes.
        (None, None, [one]) if one.is_ascii_uppercase() || one.is_ascii_digit() => *one as u32,
        _ => return None,
    };
    // Function keys and the block above the arrows may stand alone.
    let alone = function.is_some() || own.is_some_and(|at| at < 6);
    // Alt + F4 closes windows; that stays Windows' own.
    let taken = modifiers == ALT && code == 0x73;
    ((alone || modifiers != 0) && !taken).then_some((modifiers, code))
}

/// One key on its own, as the switcher's two keys are: a letter, a digit or
/// a function key, by its text ("O", "7", "F8"). Windows' code for it, or
/// `None` for any other key.
pub fn single(text: &str) -> Option<u32> {
    let text = text.trim();
    let function = text.strip_prefix('F').and_then(|number| number.parse::<u32>().ok()).filter(|number| (1..=24).contains(number));
    match (function, text.as_bytes()) {
        (Some(number), _) => Some(0x6F + number),
        (None, [one]) if one.is_ascii_uppercase() || one.is_ascii_digit() => Some(*one as u32),
        _ => None,
    }
}

/// The text of the keys just pressed, if they make a hotkey Kaleido offers.
pub fn text(modifiers: Modifiers, key: Key) -> Option<String> {
    let held = [(modifiers.ctrl, "Ctrl + "), (modifiers.alt, "Alt + "), (modifiers.shift, "Shift + ")];
    let text = format!("{}{}", held.iter().filter(|(held, _)| *held).map(|(_, name)| *name).collect::<String>(), key.name());
    parse(&text).map(|_| text)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn hotkeys_are_read_from_their_text() {
        assert_eq!(parse("Alt + F10"), Some((ALT, 0x79)));
        assert_eq!(parse("F9"), Some((0, 0x78)));
        assert_eq!(parse("Ctrl + Shift + R"), Some((CTRL | SHIFT, 0x52)));
        assert_eq!(parse("Ctrl + 5"), Some((CTRL, 0x35)));
        assert_eq!(parse("Home"), Some((0, 0x24)));
        assert_eq!(parse("Alt+F1"), Some((ALT, 0x70)), "spaces do not matter");
        // What is not offered.
        assert_eq!(parse("R"), None, "a bare letter would take the letter away from typing");
        assert_eq!(parse("Space"), None);
        assert_eq!(parse("Alt + F4"), None);
        assert_eq!(parse("F25"), None);
        assert_eq!(parse("Win + F9"), None);
        assert_eq!(parse("0"), None, "what an older settings file holds for a hotkey");
        assert_eq!(parse(""), None);
    }

    #[test]
    fn a_single_key_is_a_letter_a_digit_or_a_function_key() {
        assert_eq!(single("O"), Some(0x4F));
        assert_eq!(single("7"), Some(0x37));
        assert_eq!(single("F8"), Some(0x77));
        assert_eq!(single(Key::P.name()), Some(0x50), "as egui names the key");
        assert_eq!(single("Space"), None);
        assert_eq!(single("F25"), None);
        assert_eq!(single("o"), None);
        assert_eq!(single(""), None);
    }

    #[test]
    fn pressed_keys_become_text_that_reads_back() {
        let held = Modifiers { ctrl: true, shift: true, ..Default::default() };
        assert_eq!(text(held, Key::F9).as_deref(), Some("Ctrl + Shift + F9"));
        assert_eq!(text(Modifiers::NONE, Key::F12).as_deref(), Some("F12"));
        assert_eq!(text(Modifiers::ALT, Key::Num3).as_deref(), Some("Alt + 3"));
        assert_eq!(text(Modifiers::NONE, Key::A), None);
        assert_eq!(text(Modifiers::NONE, Key::Enter), None);
        for key in [Key::F1, Key::Insert, Key::PageDown, Key::ArrowUp, Key::Z, Key::Num0] {
            let made = text(Modifiers::CTRL, key).unwrap_or_else(|| panic!("{key:?} should be offered with Ctrl"));
            assert!(parse(&made).is_some(), "{made}");
        }
    }
}
