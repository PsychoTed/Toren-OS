// SPDX-License-Identifier: MIT OR Apache-2.0
//! Keyboard scancodes from the compositor (set 1, 0x100 = extended) to the
//! console key records the shell reads (docs/ABI.md, "Console keys").

/// Editing keys, above U+10FFFF (as `libtoren::keys`).
pub const BASE: u32 = 0x11_0000;
pub const ENTER: u32 = BASE + 1;
pub const BACKSPACE: u32 = BASE + 2;
pub const TAB: u32 = BASE + 3;
pub const CTRL_C: u32 = BASE + 4;
pub const CTRL_L: u32 = BASE + 5;
pub const UP: u32 = BASE + 6;
pub const DOWN: u32 = BASE + 7;
pub const LEFT: u32 = BASE + 8;
pub const RIGHT: u32 = BASE + 9;

/// What a key press means to the terminal.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Action {
    /// A record for the shell.
    Key(u32),
    /// Scroll the window's own scrollback.
    PageUp,
    PageDown,
}

#[derive(Default)]
pub struct Keys {
    shifts: u8,
    controls: u8,
    alt: bool,
    altgr: bool,
    swedish: bool,
}

impl Keys {
    pub fn set_swedish(&mut self) {
        self.swedish = true;
    }

    /// Code 0 means the compositor reset the input: all modifiers up.
    pub fn key(&mut self, code: u16, pressed: bool) -> Option<Action> {
        let bit = |held: &mut u8, mask: u8| {
            if pressed {
                *held |= mask;
            } else {
                *held &= !mask;
            }
        };
        match code {
            0 => {
                *self = Self {
                    swedish: self.swedish,
                    ..Self::default()
                };
                None
            }
            0x2a => (bit(&mut self.shifts, 1), None).1,
            0x36 => (bit(&mut self.shifts, 2), None).1,
            0x1d => (bit(&mut self.controls, 1), None).1,
            0x11d => (bit(&mut self.controls, 2), None).1,
            0x38 => {
                self.alt = pressed;
                None
            }
            0x138 => {
                self.altgr = pressed;
                None
            }
            _ if !pressed || self.alt => None,
            _ if self.altgr => {
                if self.swedish && self.controls == 0 {
                    swedish(code, false, true).map(|c| Action::Key(c as u32))
                } else {
                    None
                }
            }
            0x2e if self.controls != 0 => Some(Action::Key(CTRL_C)),
            0x26 if self.controls != 0 => Some(Action::Key(CTRL_L)),
            _ if self.controls != 0 => None,
            0x1c | 0x11c => Some(Action::Key(ENTER)),
            0x0e => Some(Action::Key(BACKSPACE)),
            0x0f => Some(Action::Key(TAB)),
            0x148 => Some(Action::Key(UP)),
            0x150 => Some(Action::Key(DOWN)),
            0x14b => Some(Action::Key(LEFT)),
            0x14d => Some(Action::Key(RIGHT)),
            0x149 => Some(Action::PageUp),
            0x151 => Some(Action::PageDown),
            _ => {
                let shifted = self.shifts != 0;
                let ch = if self.swedish {
                    swedish(code, shifted, false)
                } else {
                    ascii(code, shifted).map(char::from)
                };
                ch.map(|c| Action::Key(c as u32))
            }
        }
    }
}

fn ascii(code: u16, shift: bool) -> Option<u8> {
    let (keys, offset): (&[u8], u16) = match code {
        0x02..=0x0d => (
            if shift {
                b"!@#$%^&*()_+"
            } else {
                b"1234567890-="
            },
            0x02,
        ),
        0x10..=0x1b => (
            if shift {
                b"QWERTYUIOP{}"
            } else {
                b"qwertyuiop[]"
            },
            0x10,
        ),
        0x1e..=0x29 => (
            if shift {
                b"ASDFGHJKL:\"~"
            } else {
                b"asdfghjkl;'`"
            },
            0x1e,
        ),
        0x2b..=0x35 => (
            if shift {
                b"|ZXCVBNM<>?"
            } else {
                b"\\zxcvbnm,./"
            },
            0x2b,
        ),
        0x39 => return Some(b' '),
        _ => return None,
    };
    keys.get(usize::from(code - offset)).copied()
}

// Set-1 Swedish layout, matching the console keymap.
fn swedish(code: u16, shift: bool, altgr: bool) -> Option<char> {
    if altgr {
        return match code {
            0x03 => Some('@'),
            0x04 => Some('£'),
            0x05 => Some('$'),
            0x08 => Some('{'),
            0x09 => Some('['),
            0x0a => Some(']'),
            0x0b => Some('}'),
            0x0c => Some('\\'),
            0x1b => Some('~'),
            0x56 => Some('|'),
            _ => None,
        };
    }
    let (normal, shifted, offset) = match code {
        0x02..=0x0d => ("1234567890+´", "!\"#¤%&/()=?`", 0x02),
        0x10..=0x1b => ("qwertyuiopå¨", "QWERTYUIOPÅ^", 0x10),
        0x1e..=0x29 => ("asdfghjklöä§", "ASDFGHJKLÖÄ½", 0x1e),
        0x2b..=0x35 => ("'zxcvbnm,.-", "*ZXCVBNM;:_", 0x2b),
        0x39 => return Some(' '),
        0x56 => return Some(if shift { '>' } else { '<' }),
        _ => return None,
    };
    (if shift { shifted } else { normal })
        .chars()
        .nth(usize::from(code - offset))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn letters_editing_keys_and_ctrl() {
        let mut k = Keys::default();
        assert_eq!(k.key(0x23, true), Some(Action::Key('h' as u32)));
        assert_eq!(k.key(0x23, false), None);
        k.key(0x2a, true);
        assert_eq!(k.key(0x23, true), Some(Action::Key('H' as u32)));
        k.key(0x2a, false);
        assert_eq!(k.key(0x1c, true), Some(Action::Key(ENTER)));
        assert_eq!(k.key(0x148, true), Some(Action::Key(UP)));
        assert_eq!(k.key(0x149, true), Some(Action::PageUp));
        k.key(0x1d, true);
        assert_eq!(k.key(0x2e, true), Some(Action::Key(CTRL_C)));
        assert_eq!(k.key(0x26, true), Some(Action::Key(CTRL_L)));
        assert_eq!(k.key(0x23, true), None);
        k.key(0, false);
        assert_eq!(k.key(0x23, true), Some(Action::Key('h' as u32)));
    }

    #[test]
    fn swedish_altgr_and_alt() {
        let mut k = Keys::default();
        k.set_swedish();
        assert_eq!(k.key(0x1a, true), Some(Action::Key('å' as u32)));
        k.key(0x138, true);
        assert_eq!(k.key(0x03, true), Some(Action::Key('@' as u32)));
        k.key(0x138, false);
        k.key(0x38, true);
        assert_eq!(k.key(0x1a, true), None);
        k.key(0, false);
        assert_eq!(k.key(0x08, true), Some(Action::Key('7' as u32)));
    }
}
