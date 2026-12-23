// SPDX-License-Identifier: MIT OR Apache-2.0
//! Windows of Linux programs (ADR-0055): how many there can be, and how they are marked.
#![forbid(unsafe_code)]

use toren_gui_proto::{MAX_TITLE_BYTES, Title};

/// The most windows of Linux programs at a time. The other slots stay for the terminal, Toren's own apps and
/// the system's dialogs.
const MOST: u32 = 4;
/// Before every title of theirs, so that none of them can look like one of Toren's own.
const MARK: &str = "Linux: ";

/// The slot for one more window, when the slots in `linux` (a bit each) have theirs. Never the terminal's.
pub fn free_slot(linux: u8, free: impl Fn(usize) -> bool) -> Option<usize> {
    let slots = 1..u8::BITS as usize;
    let room = linux.count_ones() < MOST;
    room.then(|| slots.rev().find(|slot| free(*slot))).flatten()
}

/// The title with the mark. One that is too long loses its end.
pub fn title(own: &Title) -> Title {
    let own = own.as_str();
    let end = own.floor_char_boundary(MAX_TITLE_BYTES - MARK.len());
    let mut bytes = [0; MAX_TITLE_BYTES];
    let (mark, rest) = bytes.split_at_mut(MARK.len());
    mark.copy_from_slice(MARK.as_bytes());
    rest[..end].copy_from_slice(&own.as_bytes()[..end]);
    let whole = core::str::from_utf8(&bytes[..MARK.len() + end]);
    whole
        .ok()
        .and_then(|title| Title::new(title).ok())
        .unwrap_or(Title::EMPTY)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn four_windows_and_never_the_terminals_place() {
        assert_eq!(free_slot(0, |_| true), Some(7));
        assert_eq!(free_slot(0b1000_0000, |slot| slot < 7), Some(6));
        assert_eq!(free_slot(0, |slot| slot == 0), None);
        assert_eq!(free_slot(0b1110_0000, |slot| slot < 5), Some(4));
        assert_eq!(free_slot(0b1111_0000, |slot| slot < 4), None);
    }

    #[test]
    fn titles_have_the_mark() {
        let marked = |text: &str| title(&Title::new(text).unwrap());
        assert_eq!(marked("flower").as_str(), "Linux: flower");
        assert_eq!(marked("").as_str(), "Linux: ");
        let long = marked(&"å".repeat(64));
        assert_eq!(long.as_str(), format!("Linux: {}", "å".repeat(60)));
    }
}
