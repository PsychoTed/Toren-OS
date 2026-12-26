// SPDX-License-Identifier: MIT OR Apache-2.0
//! Keyboard layouts: set-1 scancodes (0x100 = E0-extended), as the
//! compositor delivers them, to logical keys, modifiers and text.
//!
//! One table for every program that reads keys from a window: the toolkit
//! (ADR-0033) and the terminal. The layout comes from settings (the boot
//! keymap, ADR-0028), never from the program.
#![no_std]
#![forbid(unsafe_code)]

/// A keyboard layout.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
#[non_exhaustive]
pub enum Layout {
    /// US QWERTY, the default.
    #[default]
    Us,
    /// Swedish QWERTY (also used for the Finnish keymap name `fi`).
    Swedish,
}

impl Layout {
    /// The layout for a keymap name from settings or the boot command line.
    pub fn from_name(name: &str) -> Option<Self> {
        match name {
            "us" | "en" => Some(Self::Us),
            "se" | "sv" | "fi" => Some(Self::Swedish),
            _ => None,
        }
    }

    /// What it is called in `xkeyboard-config`, whose names Linux programs know.
    pub fn xkb_name(self) -> &'static str {
        match self {
            Self::Us => "English (US)",
            Self::Swedish => "Swedish",
        }
    }

    /// The character on a key of the main block, for tables of the whole layout. [`Keyboard`] is for typing.
    pub fn character(self, code: u16, shift: bool, alt_graph: bool) -> Option<char> {
        match self {
            Self::Us if alt_graph => None,
            Self::Us => us(code, shift),
            Self::Swedish => swedish(code, shift, alt_graph),
        }
    }

    /// The decimal separator on the keypad's decimal key.
    pub fn keypad_decimal(self) -> char {
        match self {
            Self::Us => '.',
            Self::Swedish => ',',
        }
    }
}

/// A key that has a name rather than a character.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[non_exhaustive]
pub enum Named {
    Enter,
    Backspace,
    Tab,
    Escape,
    Delete,
    Insert,
    Home,
    End,
    PageUp,
    PageDown,
    ArrowUp,
    ArrowDown,
    ArrowLeft,
    ArrowRight,
    /// F1 to F12.
    F(u8),
    Shift,
    Control,
    Alt,
    AltGraph,
    Super,
    CapsLock,
    NumLock,
    /// The Menu (Application) key: opens a context menu, or does what a
    /// secondary click does.
    ContextMenu,
}

/// A logical key: what the key means under the layout, independent of
/// Shift. Letters are lower case, so `Ctrl+C` is `Character('c')` with
/// [`Modifiers::CONTROL`] whatever the layout puts where.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[non_exhaustive]
pub enum Key {
    Named(Named),
    Character(char),
    /// A key with no meaning in this layout, by its scancode.
    Unidentified(u16),
}

/// Held modifier keys.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Modifiers(u8);

impl Modifiers {
    pub const SHIFT: Self = Self(1);
    pub const CONTROL: Self = Self(2);
    pub const ALT: Self = Self(4);
    pub const ALT_GRAPH: Self = Self(8);
    pub const SUPER: Self = Self(16);

    pub const fn empty() -> Self {
        Self(0)
    }
    pub const fn contains(self, other: Self) -> bool {
        self.0 & other.0 == other.0
    }
    pub const fn union(self, other: Self) -> Self {
        Self(self.0 | other.0)
    }
    pub const fn is_empty(self) -> bool {
        self.0 == 0
    }
}

/// Where a key is on the keyboard, for keys that exist twice.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Location {
    #[default]
    Standard,
    Left,
    Right,
    Keypad,
}

/// One key press or release.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct KeyEvent {
    pub key: Key,
    pub location: Location,
    pub pressed: bool,
    /// Modifiers held when the key changed, not counting the key itself.
    pub modifiers: Modifiers,
    /// The character this press types, if any: only on a press, never with
    /// Control, Alt or Super held (those are shortcuts), and never for
    /// named keys except Space.
    pub text: Option<char>,
}

/// Modifier and lock state for one window's keyboard.
#[derive(Clone, Copy, Debug)]
pub struct Keyboard {
    layout: Layout,
    /// Bit 0 left, bit 1 right, per modifier.
    shift: u8,
    control: u8,
    alt: bool,
    alt_graph: bool,
    super_key: u8,
    caps_lock: bool,
    num_lock: bool,
}

impl Keyboard {
    pub const fn new(layout: Layout) -> Self {
        Self {
            layout,
            shift: 0,
            control: 0,
            alt: false,
            alt_graph: false,
            super_key: 0,
            caps_lock: false,
            // On, as firmware leaves it on most PCs: the keypad types digits.
            num_lock: true,
        }
    }

    pub fn layout(&self) -> Layout {
        self.layout
    }

    pub fn set_layout(&mut self, layout: Layout) {
        self.layout = layout;
    }

    pub fn caps_lock(&self) -> bool {
        self.caps_lock
    }

    pub fn num_lock(&self) -> bool {
        self.num_lock
    }

    pub fn modifiers(&self) -> Modifiers {
        let mut m = Modifiers::empty();
        for (held, flag) in [
            (self.shift != 0, Modifiers::SHIFT),
            (self.control != 0, Modifiers::CONTROL),
            (self.alt, Modifiers::ALT),
            (self.alt_graph, Modifiers::ALT_GRAPH),
            (self.super_key != 0, Modifiers::SUPER),
        ] {
            if held {
                m = m.union(flag);
            }
        }
        m
    }

    /// Release every modifier: the compositor's reset (code 0) after a
    /// focus change or an input overflow. Lock keys keep their state.
    pub fn reset(&mut self) {
        *self = Self {
            caps_lock: self.caps_lock,
            num_lock: self.num_lock,
            ..Self::new(self.layout)
        };
    }

    /// Translate one scancode. Code 0 is the reset and returns `None`.
    pub fn key(&mut self, code: u16, pressed: bool) -> Option<KeyEvent> {
        if code == 0 {
            self.reset();
            return None;
        }
        let modifiers = self.modifiers();
        let set = |held: &mut u8, bit: u8| {
            if pressed {
                *held |= bit;
            } else {
                *held &= !bit;
            }
        };
        let named = |name, location| (Key::Named(name), location);
        let (key, location) = match code {
            0x2a => (set(&mut self.shift, 1), named(Named::Shift, Location::Left)).1,
            0x36 => {
                (
                    set(&mut self.shift, 2),
                    named(Named::Shift, Location::Right),
                )
                    .1
            }
            0x1d => {
                (
                    set(&mut self.control, 1),
                    named(Named::Control, Location::Left),
                )
                    .1
            }
            0x11d => {
                (
                    set(&mut self.control, 2),
                    named(Named::Control, Location::Right),
                )
                    .1
            }
            0x15b => {
                (
                    set(&mut self.super_key, 1),
                    named(Named::Super, Location::Left),
                )
                    .1
            }
            0x15c => {
                (
                    set(&mut self.super_key, 2),
                    named(Named::Super, Location::Right),
                )
                    .1
            }
            0x38 => {
                self.alt = pressed;
                named(Named::Alt, Location::Left)
            }
            // Right Alt is AltGr on layouts that have one.
            0x138 if self.layout == Layout::Swedish => {
                self.alt_graph = pressed;
                named(Named::AltGraph, Location::Right)
            }
            0x138 => {
                self.alt = pressed;
                named(Named::Alt, Location::Right)
            }
            0x3a => {
                self.caps_lock ^= pressed;
                named(Named::CapsLock, Location::Standard)
            }
            0x45 => {
                self.num_lock ^= pressed;
                named(Named::NumLock, Location::Keypad)
            }
            _ => self.plain(code),
        };
        let text = if pressed
            && !modifiers.contains(Modifiers::CONTROL)
            && !modifiers.contains(Modifiers::ALT)
            && !modifiers.contains(Modifiers::SUPER)
        {
            self.text(code, key, location, modifiers)
        } else {
            None
        };
        Some(KeyEvent {
            key,
            location,
            pressed,
            modifiers,
            text,
        })
    }

    fn plain(&self, code: u16) -> (Key, Location) {
        let named = |name| (Key::Named(name), Location::Standard);
        let keypad = |name| (Key::Named(name), Location::Keypad);
        match code {
            0x01 => named(Named::Escape),
            0x0e => named(Named::Backspace),
            0x0f => named(Named::Tab),
            0x1c => named(Named::Enter),
            0x11c => keypad(Named::Enter),
            0x3b..=0x44 => named(Named::F((code - 0x3a) as u8)),
            0x57 => named(Named::F(11)),
            0x58 => named(Named::F(12)),
            0x147 => named(Named::Home),
            0x148 => named(Named::ArrowUp),
            0x149 => named(Named::PageUp),
            0x14b => named(Named::ArrowLeft),
            0x14d => named(Named::ArrowRight),
            0x14f => named(Named::End),
            0x150 => named(Named::ArrowDown),
            0x151 => named(Named::PageDown),
            0x152 => named(Named::Insert),
            0x153 => named(Named::Delete),
            0x15d => named(Named::ContextMenu),
            0x37 => (Key::Character('*'), Location::Keypad),
            0x135 => (Key::Character('/'), Location::Keypad),
            0x4a => (Key::Character('-'), Location::Keypad),
            0x4e => (Key::Character('+'), Location::Keypad),
            0x47..=0x53 => self.keypad(code),
            _ => match self.layout.character(code, false, false) {
                Some(c) => (Key::Character(c), Location::Standard),
                None => (Key::Unidentified(code), Location::Standard),
            },
        }
    }

    /// Keypad 7 8 9 - 4 5 6 + 1 2 3 0 . : digits with Num Lock, else the
    /// navigation keys printed on them.
    fn keypad(&self, code: u16) -> (Key, Location) {
        const DIGITS: &[u8; 13] = b"789-456+1230.";
        const NAV: [Option<Named>; 13] = [
            Some(Named::Home),
            Some(Named::ArrowUp),
            Some(Named::PageUp),
            None,
            Some(Named::ArrowLeft),
            None,
            Some(Named::ArrowRight),
            None,
            Some(Named::End),
            Some(Named::ArrowDown),
            Some(Named::PageDown),
            Some(Named::Insert),
            Some(Named::Delete),
        ];
        let index = usize::from(code - 0x47);
        let key = match (self.num_lock, NAV[index]) {
            (false, Some(name)) => Key::Named(name),
            _ if DIGITS[index] == b'.' => Key::Character(self.layout.keypad_decimal()),
            _ => Key::Character(char::from(DIGITS[index])),
        };
        (key, Location::Keypad)
    }

    fn text(&self, code: u16, key: Key, location: Location, modifiers: Modifiers) -> Option<char> {
        match key {
            Key::Character(c) if location == Location::Keypad => Some(c),
            Key::Character(_) => {
                let shift = modifiers.contains(Modifiers::SHIFT);
                let alt_graph = modifiers.contains(Modifiers::ALT_GRAPH);
                let c = self.layout.character(code, shift, alt_graph)?;
                Some(if self.caps_lock && c.is_alphabetic() && !alt_graph {
                    // Caps Lock inverts the case Shift chose, for letters only.
                    if shift {
                        c.to_lowercase().next().unwrap_or(c)
                    } else {
                        c.to_uppercase().next().unwrap_or(c)
                    }
                } else {
                    c
                })
            }
            _ => None,
        }
    }
}

impl Default for Keyboard {
    fn default() -> Self {
        Self::new(Layout::Us)
    }
}

fn row(code: u16, offset: u16, keys: &str) -> Option<char> {
    keys.chars().nth(usize::from(code.checked_sub(offset)?))
}

fn us(code: u16, shift: bool) -> Option<char> {
    let pick = |normal, shifted| if shift { shifted } else { normal };
    match code {
        0x02..=0x0d => row(code, 0x02, pick("1234567890-=", "!@#$%^&*()_+")),
        0x10..=0x1b => row(code, 0x10, pick("qwertyuiop[]", "QWERTYUIOP{}")),
        0x1e..=0x29 => row(code, 0x1e, pick("asdfghjkl;'`", "ASDFGHJKL:\"~")),
        0x2b..=0x35 => row(code, 0x2b, pick("\\zxcvbnm,./", "|ZXCVBNM<>?")),
        0x39 => Some(' '),
        _ => None,
    }
}

// Set-1 Swedish layout, matching the console keymap.
fn swedish(code: u16, shift: bool, alt_graph: bool) -> Option<char> {
    if alt_graph {
        return match code {
            0x03 => Some('@'),
            0x04 => Some('£'),
            0x05 => Some('$'),
            0x08 => Some('{'),
            0x09 => Some('['),
            0x0a => Some(']'),
            0x0b => Some('}'),
            0x0c => Some('\\'),
            0x12 => Some('€'),
            0x1b => Some('~'),
            0x56 => Some('|'),
            _ => None,
        };
    }
    let pick = |normal, shifted| if shift { shifted } else { normal };
    match code {
        0x02..=0x0d => row(code, 0x02, pick("1234567890+´", "!\"#¤%&/()=?`")),
        0x10..=0x1b => row(code, 0x10, pick("qwertyuiopå¨", "QWERTYUIOPÅ^")),
        0x1e..=0x29 => row(code, 0x1e, pick("asdfghjklöä§", "ASDFGHJKLÖÄ½")),
        0x2b..=0x35 => row(code, 0x2b, pick("'zxcvbnm,.-", "*ZXCVBNM;:_")),
        0x39 => Some(' '),
        0x56 => Some(if shift { '>' } else { '<' }),
        _ => None,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn press(k: &mut Keyboard, code: u16) -> KeyEvent {
        k.key(code, true).unwrap()
    }

    #[test]
    fn letters_shift_caps_and_shortcuts() {
        let mut k = Keyboard::default();
        let h = press(&mut k, 0x23);
        assert_eq!((h.key, h.text), (Key::Character('h'), Some('h')));
        assert_eq!(k.key(0x23, false).unwrap().text, None);
        press(&mut k, 0x2a);
        let shifted = press(&mut k, 0x23);
        // The logical key stays lower case; the text follows Shift.
        assert_eq!(
            (shifted.key, shifted.text),
            (Key::Character('h'), Some('H'))
        );
        assert!(shifted.modifiers.contains(Modifiers::SHIFT));
        k.key(0x2a, false);
        press(&mut k, 0x3a);
        assert_eq!(press(&mut k, 0x23).text, Some('H'));
        assert_eq!(press(&mut k, 0x02).text, Some('1'));
        press(&mut k, 0x3a);
        press(&mut k, 0x1d);
        let copy = press(&mut k, 0x2e);
        assert_eq!((copy.key, copy.text), (Key::Character('c'), None));
        assert!(copy.modifiers.contains(Modifiers::CONTROL));
        // The reset releases Control but keeps Caps Lock off as it was.
        assert_eq!(k.key(0, false), None);
        assert_eq!(press(&mut k, 0x2e).text, Some('c'));
    }

    #[test]
    fn named_keys_have_no_text_except_space() {
        let mut k = Keyboard::default();
        for (code, name) in [
            (0x1c, Named::Enter),
            (0x0e, Named::Backspace),
            (0x01, Named::Escape),
            (0x148, Named::ArrowUp),
            (0x3b, Named::F(1)),
            (0x58, Named::F(12)),
            (0x153, Named::Delete),
            (0x15d, Named::ContextMenu),
        ] {
            let event = press(&mut k, code);
            assert_eq!((event.key, event.text), (Key::Named(name), None));
        }
        assert_eq!(press(&mut k, 0x39).text, Some(' '));
        assert_eq!(press(&mut k, 0x11c).location, Location::Keypad);
        assert_eq!(press(&mut k, 0x5d).key, Key::Unidentified(0x5d));
    }

    #[test]
    fn keypad_digits_follow_num_lock_and_the_layout_decimal() {
        let mut us = Keyboard::default();
        assert_eq!(press(&mut us, 0x47).text, Some('7'));
        assert_eq!(press(&mut us, 0x53).text, Some('.'));
        assert_eq!(press(&mut us, 0x37).text, Some('*'));
        assert_eq!(press(&mut us, 0x135).text, Some('/'));
        let mut sv = Keyboard::new(Layout::Swedish);
        assert_eq!(press(&mut sv, 0x53).text, Some(','));
        press(&mut sv, 0x45);
        let home = press(&mut sv, 0x47);
        assert_eq!((home.key, home.text), (Key::Named(Named::Home), None));
        // The keypad 5 has no second meaning and still types.
        assert_eq!(press(&mut sv, 0x4c).text, Some('5'));
    }

    #[test]
    fn swedish_letters_alt_graph_and_alt() {
        let mut k = Keyboard::new(Layout::Swedish);
        assert_eq!(press(&mut k, 0x1a).text, Some('å'));
        press(&mut k, 0x138);
        let at = press(&mut k, 0x03);
        assert_eq!(at.text, Some('@'));
        assert!(at.modifiers.contains(Modifiers::ALT_GRAPH));
        assert_eq!(press(&mut k, 0x12).text, Some('€'));
        k.key(0x138, false);
        press(&mut k, 0x38);
        assert_eq!(press(&mut k, 0x1a).text, None);
        k.key(0, false);
        assert_eq!(press(&mut k, 0x08).text, Some('7'));
        // On the US layout the right Alt is Alt, not AltGr.
        let mut us = Keyboard::default();
        press(&mut us, 0x138);
        assert_eq!(press(&mut us, 0x03).text, None);
    }

    #[test]
    fn layout_names() {
        assert_eq!(Layout::from_name("se"), Some(Layout::Swedish));
        assert_eq!(Layout::from_name("us"), Some(Layout::Us));
        assert_eq!(Layout::from_name("xx"), None);
    }
}
