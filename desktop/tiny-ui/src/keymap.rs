// SPDX-License-Identifier: GPL-3.0-or-later
//! Minimal US-layout key map for raw `wl_keyboard` keycodes.
//!
//! Wayland delivers evdev keycodes (Linux `KEY_*` minus 8). Parsing an
//! xkbcommon keymap would drag in a C library, so TinyAlpine maps the small
//! set of keys a launcher and a panel need. This intentionally supports only
//! the US layout; users needing another layout should run a dedicated IME or
//! keyboard-layout client. No text input is sent to applications.

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Key {
    Char(char),
    Backspace,
    Enter,
    Escape,
    Tab,
    Delete,
    Up,
    Down,
    Left,
    Right,
    Home,
    End,
    PageUp,
    PageDown,
    Unknown,
}

/// Modifier state extracted from `wl_keyboard.modifiers`.
#[derive(Debug, Default, Clone, Copy)]
pub struct Modifiers {
    pub shift: bool,
    pub ctrl: bool,
    pub alt: bool,
    pub caps: bool,
}

impl Modifiers {
    /// Linux evdev modifier masks, as used by the Wayland protocol.
    ///
    /// XKB assigns `Shift` to bit 0, `Lock` (Caps Lock) to bit 1, `Control`
    /// to bit 2 and `Mod1` to bit 3. `locked` and `depressed` share the same
    /// bit positions, but Caps Lock is only ever reported in `locked`.
    pub const SHIFT: u32 = 1 << 0;
    pub const LOCK: u32 = 1 << 1;
    pub const CONTROL: u32 = 1 << 2;
    pub const ALT: u32 = 1 << 3;

    pub fn apply(&mut self, depressed: u32, locked: u32) {
        self.shift = depressed & Self::SHIFT != 0;
        self.ctrl = depressed & Self::CONTROL != 0;
        self.alt = depressed & Self::ALT != 0;
        self.caps = locked & Self::LOCK != 0;
    }

    pub fn translate(&self, keycode: u32) -> Key {
        translate(keycode, self.shift, self.caps)
    }
}

/// Return true for keys that only change modifier state and must not insert
/// text or trigger an action.
pub fn is_modifier(keycode: u32) -> bool {
    matches!(
        keycode,
        29 | 42 | 54 | 56 | 58 | 69 | 97 | 100 | 125 | 126
    )
}

pub fn translate(keycode: u32, shift: bool, caps: bool) -> Key {
    const LETTERS: [(u32, char, char); 26] = [
        (16, 'q', 'Q'),
        (17, 'w', 'W'),
        (18, 'e', 'E'),
        (19, 'r', 'R'),
        (20, 't', 'T'),
        (21, 'y', 'Y'),
        (22, 'u', 'U'),
        (23, 'i', 'I'),
        (24, 'o', 'O'),
        (25, 'p', 'P'),
        (30, 'a', 'A'),
        (31, 's', 'S'),
        (32, 'd', 'D'),
        (33, 'f', 'F'),
        (34, 'g', 'G'),
        (35, 'h', 'H'),
        (36, 'j', 'J'),
        (37, 'k', 'K'),
        (38, 'l', 'L'),
        (44, 'z', 'Z'),
        (45, 'x', 'X'),
        (46, 'c', 'C'),
        (47, 'v', 'V'),
        (48, 'b', 'B'),
        (49, 'n', 'N'),
        (50, 'm', 'M'),
    ];
    const DIGITS: [(u32, char, char); 10] = [
        (2, '1', '!'),
        (3, '2', '@'),
        (4, '3', '#'),
        (5, '4', '$'),
        (6, '5', '%'),
        (7, '6', '^'),
        (8, '7', '&'),
        (9, '8', '*'),
        (10, '9', '('),
        (11, '0', ')'),
    ];
    const PUNCT: [(u32, char, char); 11] = [
        (12, '-', '_'),
        (13, '=', '+'),
        (26, '[', '{'),
        (27, ']', '}'),
        (39, ';', ':'),
        (40, '\'', '"'),
        (41, '`', '~'),
        (43, '\\', '|'),
        (51, ',', '<'),
        (52, '.', '>'),
        (53, '/', '?'),
    ];

    for (code, lower, upper) in LETTERS {
        if keycode == code {
            let upper_case = shift ^ caps;
            return Key::Char(if upper_case { upper } else { lower });
        }
    }
    for (code, plain, shifted) in DIGITS.iter().chain(PUNCT.iter()) {
        if keycode == *code {
            return Key::Char(if shift { *shifted } else { *plain });
        }
    }

    match keycode {
        1 => Key::Escape,
        14 => Key::Backspace,
        15 => Key::Tab,
        28 => Key::Enter,
        57 => Key::Char(' '),
        102 => Key::Home,
        103 => Key::Up,
        104 => Key::PageUp,
        105 => Key::Left,
        106 => Key::Right,
        107 => Key::End,
        108 => Key::Down,
        109 => Key::PageDown,
        111 => Key::Delete,
        _ => Key::Unknown,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn letters_follow_shift_and_caps() {
        assert_eq!(translate(30, false, false), Key::Char('a'));
        assert_eq!(translate(30, true, false), Key::Char('A'));
        assert_eq!(translate(30, false, true), Key::Char('A'));
        assert_eq!(translate(30, true, true), Key::Char('a'));
    }

    #[test]
    fn digits_and_punctuation() {
        assert_eq!(translate(2, false, false), Key::Char('1'));
        assert_eq!(translate(2, true, false), Key::Char('!'));
        assert_eq!(translate(53, true, false), Key::Char('?'));
        assert_eq!(translate(57, false, false), Key::Char(' '));
    }

    #[test]
    fn navigation_keys() {
        assert_eq!(translate(1, false, false), Key::Escape);
        assert_eq!(translate(28, false, false), Key::Enter);
        assert_eq!(translate(103, false, false), Key::Up);
        assert_eq!(translate(108, false, false), Key::Down);
    }

    #[test]
    fn modifiers_apply_reads_lock_bit_for_caps() {
        let mut mods = Modifiers::default();
        mods.apply(0, 0);
        assert!(!mods.shift && !mods.ctrl && !mods.alt && !mods.caps);

        mods.apply(Modifiers::SHIFT | Modifiers::CONTROL | Modifiers::ALT, 0);
        assert!(mods.shift && mods.ctrl && mods.alt);
        assert!(!mods.caps, "a depressed Shift must not enable Caps Lock");

        mods.apply(0, Modifiers::LOCK);
        assert!(mods.caps, "locked bit 1 (XKB Lock) must enable Caps Lock");
        assert!(!mods.shift && !mods.ctrl && !mods.alt);

        // The old bug: bit 0 in `locked` is Shift, not Caps Lock.
        mods.apply(0, Modifiers::SHIFT);
        assert!(!mods.caps, "locked Shift bit must not enable Caps Lock");
    }

    #[test]
    fn caps_lock_changes_only_letter_case() {
        let mut mods = Modifiers::default();
        mods.apply(0, Modifiers::LOCK);
        assert_eq!(mods.translate(30), Key::Char('A'));
        assert_eq!(mods.translate(2), Key::Char('1'));

        mods.apply(Modifiers::SHIFT, Modifiers::LOCK);
        assert_eq!(mods.translate(30), Key::Char('a'));
    }
}
