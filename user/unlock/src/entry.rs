// SPDX-License-Identifier: MIT OR Apache-2.0
//! The text being typed at the unlock prompt, free of system calls so that it runs in the host
//! tests. A password is kept as typed (UTF-8, never echoed); the recovery key is typed as its
//! 24 words (ASCII letters and spaces, echoed). Both live in fixed buffers that are wiped when
//! the entry is cleared or dropped.

use zeroize::Zeroize;

/// Console keys (docs/ABI.md, `console_read`): a character's scalar value, or one of these.
pub mod keys {
    pub const BASE: u32 = 0x11_0000;
    pub const ENTER: u32 = BASE + 1;
    pub const BACKSPACE: u32 = BASE + 2;
    pub const TAB: u32 = BASE + 3;
    pub const CTRL_C: u32 = BASE + 4;
}

/// The longest password, in bytes (`protocol::MAX_PASSWORD`).
pub const MAX_PASSWORD: usize = 1024;
/// Room for 24 recovery words of up to 8 letters with a space each, and some slack.
pub const MAX_RECOVERY: usize = 256;

/// What is being typed.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Mode {
    Password,
    Recovery,
}

/// What a key did.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Action {
    /// Nothing visible changed (an ignored key, or the buffer is full).
    None,
    /// A character was added: show it (a `*` for a password).
    Added(char),
    /// The last character was removed.
    Removed,
    /// Enter: try the text.
    Submit,
    /// Tab: the other mode, with an empty entry.
    Switched(Mode),
    /// Ctrl+C: stop asking and continue without the files.
    Skip,
}

pub struct Entry {
    mode: Mode,
    buf: [u8; MAX_PASSWORD],
    len: usize,
}

impl Default for Entry {
    fn default() -> Self {
        Self::new()
    }
}

impl Entry {
    pub fn new() -> Self {
        Self {
            mode: Mode::Password,
            buf: [0; MAX_PASSWORD],
            len: 0,
        }
    }

    pub fn mode(&self) -> Mode {
        self.mode
    }

    /// The text typed so far.
    pub fn text(&self) -> &[u8] {
        &self.buf[..self.len]
    }

    /// Wipe the text (after a try, and on a mode switch).
    pub fn clear(&mut self) {
        self.buf.zeroize();
        self.len = 0;
    }

    pub fn key(&mut self, key: u32) -> Action {
        match key {
            keys::ENTER => Action::Submit,
            keys::CTRL_C => Action::Skip,
            keys::TAB => {
                self.clear();
                self.mode = match self.mode {
                    Mode::Password => Mode::Recovery,
                    Mode::Recovery => Mode::Password,
                };
                Action::Switched(self.mode)
            }
            keys::BACKSPACE => {
                if self.len == 0 {
                    return Action::None;
                }
                // Back to the start of the last UTF-8 character.
                let mut at = self.len - 1;
                while at > 0 && self.buf[at] & 0xc0 == 0x80 {
                    at -= 1;
                }
                self.buf[at..self.len].zeroize();
                self.len = at;
                Action::Removed
            }
            k => match char::from_u32(k) {
                Some(c) if self.accepts(c) => {
                    let mut utf8 = [0u8; 4];
                    let bytes = c.encode_utf8(&mut utf8).as_bytes();
                    let limit = match self.mode {
                        Mode::Password => MAX_PASSWORD,
                        Mode::Recovery => MAX_RECOVERY,
                    };
                    let end = self.len + bytes.len();
                    if end > limit {
                        utf8.zeroize();
                        return Action::None;
                    }
                    self.buf[self.len..end].copy_from_slice(bytes);
                    self.len = end;
                    utf8.zeroize();
                    Action::Added(c)
                }
                _ => Action::None,
            },
        }
    }

    /// A password takes any printable character; recovery words only letters and spaces.
    fn accepts(&self, c: char) -> bool {
        match self.mode {
            Mode::Password => !c.is_control(),
            Mode::Recovery => c.is_ascii_alphabetic() || c == ' ',
        }
    }
}

impl Drop for Entry {
    fn drop(&mut self) {
        self.buf.zeroize();
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn typed(e: &mut Entry, s: &str) {
        for c in s.chars() {
            e.key(c as u32);
        }
    }

    #[test]
    fn password_takes_any_printable_text_and_backspace_removes_characters() {
        let mut e = Entry::new();
        typed(&mut e, "lösen ord€");
        assert_eq!(e.text(), "lösen ord€".as_bytes());
        assert_eq!(e.key(keys::BACKSPACE), Action::Removed);
        assert_eq!(e.text(), "lösen ord".as_bytes());
        assert_eq!(e.key('\u{7}' as u32), Action::None);
        assert_eq!(e.key(keys::BASE + 6), Action::None);
        for _ in 0..20 {
            e.key(keys::BACKSPACE);
        }
        assert_eq!(e.text(), b"");
        assert_eq!(e.key(keys::BACKSPACE), Action::None);
    }

    #[test]
    fn recovery_mode_takes_letters_and_spaces_only() {
        let mut e = Entry::new();
        typed(&mut e, "secret");
        assert_eq!(e.key(keys::TAB), Action::Switched(Mode::Recovery));
        assert_eq!(e.text(), b"", "a mode switch wipes the text");
        typed(&mut e, "abandon 1ability-able");
        assert_eq!(e.text(), b"abandon abilityable");
        assert_eq!(e.key(keys::TAB), Action::Switched(Mode::Password));
        assert_eq!(e.key(keys::ENTER), Action::Submit);
        assert_eq!(e.key(keys::CTRL_C), Action::Skip);
    }

    #[test]
    fn entries_stop_at_their_limits() {
        let mut e = Entry::new();
        for _ in 0..MAX_PASSWORD + 5 {
            e.key('x' as u32);
        }
        assert_eq!(e.text().len(), MAX_PASSWORD);
        // A two-byte character that does not fit is not split.
        e.clear();
        for _ in 0..MAX_PASSWORD - 1 {
            e.key('x' as u32);
        }
        assert_eq!(e.key('ö' as u32), Action::None);
        assert_eq!(e.text().len(), MAX_PASSWORD - 1);
        e.key(keys::TAB);
        for _ in 0..MAX_RECOVERY + 5 {
            e.key('a' as u32);
        }
        assert_eq!(e.text().len(), MAX_RECOVERY);
    }

    #[test]
    fn typed_recovery_words_parse_with_four_letter_prefixes() {
        let key = [0x42u8; 32];
        let words = tfs::words::recovery_words(&key);
        let mut e = Entry::new();
        e.key(keys::TAB);
        for w in words {
            typed(&mut e, &w[..w.len().min(4)].to_uppercase());
            e.key(' ' as u32);
        }
        let text = core::str::from_utf8(e.text()).unwrap();
        assert_eq!(tfs::words::parse_recovery_words(text), Ok(key));
    }
}
