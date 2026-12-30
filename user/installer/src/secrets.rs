// SPDX-License-Identifier: MIT OR Apache-2.0
//! The installer's questions about the disk's secrets, free of system calls so that they run
//! in the host tests (docs/INSTALLER.md, "Encryption"). What is asked and in which order lives
//! here and in `main.rs`'s `ask_secrets`; the cryptography lives in `tfs` (key slots, Argon2id,
//! the recovery words), so the questions can change without touching it.
//!
//! - The recovery key is shown as 24 words; the person types back [`CONFIRM_WORDS`] of them,
//!   at positions drawn at random, so a key that was never written down is caught before the
//!   disk is erased.
//! - The password is typed twice. Fewer than [`STRONG_CHARS`] characters is allowed only
//!   after a warning and typing `weak` (John, 2026-12-17: the person decides, the system is
//!   honest about it).

use zeroize::Zeroize;

/// Words of the recovery key typed back.
pub const CONFIRM_WORDS: usize = 4;
/// A password shorter than this, in characters, needs the `weak` confirmation.
pub const STRONG_CHARS: usize = 12;
/// Words in the suggested passphrase (55 bits, `tfs::words::suggest_passphrase`).
pub const SUGGESTED_WORDS: usize = 5;

/// [`CONFIRM_WORDS`] different positions (0-based) of the 24 words, in order, drawn from
/// `random` (one byte each). The small modulo bias does not matter: the positions are not
/// secret, they only make the person read the paper.
pub fn confirm_positions(random: [u8; CONFIRM_WORDS]) -> [usize; CONFIRM_WORDS] {
    let mut all: [usize; tfs::words::RECOVERY_WORDS] = core::array::from_fn(|i| i);
    for (i, r) in random.iter().enumerate() {
        let j = i + usize::from(*r) % (all.len() - i);
        all.swap(i, j);
    }
    let mut out = [0; CONFIRM_WORDS];
    out.copy_from_slice(&all[..CONFIRM_WORDS]);
    out.sort_unstable();
    out
}

/// `typed` is the word `expected`: the whole word or its first four letters, any case.
pub fn word_matches(expected: &str, typed: &str) -> bool {
    let typed = typed.trim();
    !typed.contains(' ')
        && tfs::words::index_of(typed).is_some()
        && tfs::words::index_of(typed) == tfs::words::index_of(expected)
}

/// The answer to "encrypted or not": `Some(true)` for 1 or just Enter (encrypted is the
/// default), `Some(false)` for 2, `None` for anything else (asked again).
pub fn encryption_choice(typed: &str) -> Option<bool> {
    match typed.trim() {
        "" | "1" => Some(true),
        "2" => Some(false),
        _ => None,
    }
}

/// The typed confirmation matches `expected` (the code): ASCII case and every space ignored.
/// An empty `expected` never matches.
pub fn confirmed(typed: &str, expected: &str) -> bool {
    fn squash(s: &str) -> impl Iterator<Item = char> + '_ {
        s.chars()
            .filter(|c| !c.is_whitespace())
            .map(|c| c.to_ascii_lowercase())
    }
    squash(expected).next().is_some() && squash(typed).eq(squash(expected))
}

/// The least that Toren is offered, in GiB: the start partition and two system slots take 0.6.
pub const MIN_GIB: u64 = 2;

/// The answer to "how much, in GiB", of at most `max`: `Some(None)` for just Enter (all of it),
/// `Some(Some(n))` for a whole number in range, `None` for anything else (asked again).
pub fn size_choice(typed: &str, max: u64) -> Option<Option<u64>> {
    match typed.trim() {
        "" => Some(None),
        text if text.bytes().all(|b| b.is_ascii_digit()) => {
            let gib = text.parse().ok()?;
            (MIN_GIB..=max).contains(&gib).then_some(Some(gib))
        }
        _ => None,
    }
}

/// What two typings of a new password amount to.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum PasswordCheck {
    Empty,
    /// The two typings differ.
    Mismatch,
    /// Shorter than [`STRONG_CHARS`] characters: needs `weak`.
    Weak,
    Ok,
}

pub fn check_password(first: &[u8], second: &[u8]) -> PasswordCheck {
    if first != second {
        return PasswordCheck::Mismatch;
    }
    let chars = core::str::from_utf8(first).map_or(first.len(), |s| s.chars().count());
    match chars {
        0 => PasswordCheck::Empty,
        n if n < STRONG_CHARS => PasswordCheck::Weak,
        _ => PasswordCheck::Ok,
    }
}

/// Console keys (docs/ABI.md, `console_read`): a character's scalar value, or one of these.
pub mod keys {
    pub const BASE: u32 = 0x11_0000;
    pub const ENTER: u32 = BASE + 1;
    pub const BACKSPACE: u32 = BASE + 2;
    pub const CTRL_C: u32 = BASE + 4;
}

/// The longest line, in bytes.
pub const LINE_MAX: usize = 1024;

/// What a key did to a [`Line`].
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Edit {
    None,
    Added(char),
    Removed,
    Done,
    Cancel,
}

/// One typed line in a fixed buffer, wiped when cleared or dropped (it may hold a password).
pub struct Line {
    buf: [u8; LINE_MAX],
    len: usize,
}

impl Default for Line {
    fn default() -> Self {
        Self::new()
    }
}

impl Line {
    pub fn new() -> Self {
        Self {
            buf: [0; LINE_MAX],
            len: 0,
        }
    }

    pub fn bytes(&self) -> &[u8] {
        &self.buf[..self.len]
    }

    pub fn text(&self) -> &str {
        core::str::from_utf8(self.bytes()).unwrap_or("")
    }

    pub fn clear(&mut self) {
        self.buf.zeroize();
        self.len = 0;
    }

    pub fn key(&mut self, key: u32) -> Edit {
        match key {
            keys::ENTER => Edit::Done,
            keys::CTRL_C => Edit::Cancel,
            keys::BACKSPACE => {
                if self.len == 0 {
                    return Edit::None;
                }
                let mut at = self.len - 1;
                while at > 0 && self.buf[at] & 0xc0 == 0x80 {
                    at -= 1;
                }
                self.buf[at..self.len].zeroize();
                self.len = at;
                Edit::Removed
            }
            k => match char::from_u32(k) {
                Some(c) if !c.is_control() => {
                    let mut utf8 = [0u8; 4];
                    let bytes = c.encode_utf8(&mut utf8).as_bytes();
                    let end = self.len + bytes.len();
                    if end > LINE_MAX {
                        return Edit::None;
                    }
                    self.buf[self.len..end].copy_from_slice(bytes);
                    self.len = end;
                    utf8.zeroize();
                    Edit::Added(c)
                }
                _ => Edit::None,
            },
        }
    }
}

impl Drop for Line {
    fn drop(&mut self) {
        self.buf.zeroize();
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn confirm_positions_are_distinct_sorted_and_in_range() {
        for seed in 0..=255u8 {
            let p = confirm_positions([seed, seed.wrapping_mul(7), seed ^ 0x5a, 255 - seed]);
            assert!(p.windows(2).all(|w| w[0] < w[1]), "{p:?}");
            assert!(p.iter().all(|&i| i < tfs::words::RECOVERY_WORDS), "{p:?}");
        }
        // Not always the same positions.
        assert_ne!(confirm_positions([0; 4]), confirm_positions([5, 9, 13, 2]));
    }

    #[test]
    fn encryption_is_the_default_choice() {
        assert_eq!(encryption_choice(""), Some(true));
        assert_eq!(encryption_choice(" 1 "), Some(true));
        assert_eq!(encryption_choice("2"), Some(false));
        for other in ["3", "12", "no", "y", "2 2"] {
            assert_eq!(encryption_choice(other), None, "{other}");
        }
    }

    #[test]
    fn typed_words_match_by_four_letters() {
        assert!(word_matches("abandon", "abandon"));
        assert!(word_matches("abandon", "ABAN"));
        assert!(word_matches("abandon", " aban "));
        assert!(!word_matches("abandon", "aba"));
        assert!(!word_matches("abandon", "ability"));
        assert!(!word_matches("abandon", ""));
        assert!(!word_matches("abandon", "aban don"));
        assert!(!word_matches("abandon", "zzzz"));
    }

    #[test]
    fn passwords_are_checked() {
        assert_eq!(check_password(b"", b""), PasswordCheck::Empty);
        assert_eq!(check_password(b"abc", b"abd"), PasswordCheck::Mismatch);
        assert_eq!(check_password(b"test", b"test"), PasswordCheck::Weak);
        assert_eq!(
            check_password("ååååååååååå".as_bytes(), "ååååååååååå".as_bytes()),
            PasswordCheck::Weak
        );
        assert_eq!(
            check_password(b"twelve chars", b"twelve chars"),
            PasswordCheck::Ok
        );
        assert_eq!(
            check_password("åååååååååååå".as_bytes(), "åååååååååååå".as_bytes()),
            PasswordCheck::Ok
        );
    }

    #[test]
    fn line_edits_and_wipes() {
        let mut l = Line::new();
        for c in "lösen".chars() {
            assert_eq!(l.key(c as u32), Edit::Added(c));
        }
        assert_eq!(l.key(keys::BACKSPACE), Edit::Removed);
        assert_eq!(l.text(), "löse");
        assert_eq!(l.key('\u{1b}' as u32), Edit::None);
        assert_eq!(l.key(keys::ENTER), Edit::Done);
        assert_eq!(l.key(keys::CTRL_C), Edit::Cancel);
        l.clear();
        assert_eq!(l.bytes(), b"");
        for _ in 0..LINE_MAX + 3 {
            l.key('x' as u32);
        }
        assert_eq!(l.bytes().len(), LINE_MAX);
    }

    #[test]
    fn a_size_is_a_whole_number_in_range() {
        assert_eq!(size_choice("", 100), Some(None));
        assert_eq!(size_choice("  ", 100), Some(None));
        assert_eq!(size_choice(" 100 ", 100), Some(Some(100)));
        assert_eq!(size_choice("2", 100), Some(Some(2)));
        for bad in [
            "1",
            "0",
            "101",
            "-5",
            "+5",
            "5.5",
            "5 GB",
            "all",
            "99999999999999999999",
        ] {
            assert_eq!(size_choice(bad, 100), None, "{bad}");
        }
    }

    #[test]
    fn confirmation_ignores_case_and_spaces_only() {
        assert!(confirmed("k7pq", "K7PQ"));
        assert!(confirmed(" k 7 P q ", "K7PQ"));
        assert!(!confirmed("K7P", "K7PQ"));
        assert!(!confirmed("K7PQK7PQ", "K7PQ"));
        assert!(confirmed("qemu harddisk", "QEMU HARDDISK"));
        assert!(confirmed(
            "  SanDisk SD8SBAT128G1002 ",
            "SanDisk SD8SBAT128G1002"
        ));
        assert!(confirmed(
            "sandisksd8sbat128g1002",
            "SanDisk SD8SBAT128G1002"
        ));
        assert!(!confirmed("SanDisk", "SanDisk SD8SBAT128G1002"));
        assert!(!confirmed("QEMU HARDDISK2", "QEMU HARDDISK"));
        assert!(!confirmed("yes", "QEMU HARDDISK"));
        assert!(!confirmed("", ""));
        assert!(!confirmed("   ", " "));
    }
}
