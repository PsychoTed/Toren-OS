// SPDX-License-Identifier: MIT OR Apache-2.0
//! What the view behind Ctrl+Alt+Del says when a program asks for something that cannot be undone (ADR-0078). The
//! service that would do it sends which sentences and the plain text for them (`toren-ask`), and `unlock_view` takes the code.
#![forbid(unsafe_code)]

use crate::unlock_view::{FAILED, GONE};
use toren_ask::{Line, Subject, disk};

/// More lines than this screen has room for. Then nothing is asked: the person would not see all of it.
pub const LONG: &str = "trusted-plan-long";

/// The title, which the code follows.
pub fn title(subject: Subject) -> &'static str {
    match subject {
        Subject::Disk => "trusted-plan-disk",
    }
}

/// How a line begins, before its text. `None`: a sentence that this desktop does not know, so nothing may be asked.
pub fn line(subject: Subject, line: &Line) -> Option<&'static str> {
    match (subject, line.what) {
        (Subject::Disk, disk::WHICH) => Some("trusted-plan-which"),
        (Subject::Disk, disk::EMPTY) => Some("trusted-plan-empty"),
        (Subject::Disk, disk::DELETE) => Some("trusted-plan-delete"),
        (Subject::Disk, disk::FORMAT) => Some("trusted-plan-format"),
        (Subject::Disk, disk::NEW) => Some("trusted-plan-new"),
        (Subject::Disk, disk::REPAIR) => Some("trusted-plan-repair"),
        _ => None,
    }
}

/// `unlock_view`'s message, where it would speak of Files.
pub fn note(why: &'static str) -> &'static str {
    match why {
        GONE => "trusted-plan-gone",
        FAILED => "trusted-plan-failed",
        other => other,
    }
}

/// `text` in a place for `room` characters, and whether the end is left out. Then three dots follow.
pub fn cut(text: &str, room: usize) -> (&str, bool) {
    if text.chars().count() <= room {
        return (text, false);
    }
    let end = text.char_indices().nth(room.saturating_sub(3));
    (&text[..end.map_or(0, |(at, _)| at)], true)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::i18n::all;
    use crate::secure_places::INSIDE;
    use crate::unlock_view::WRONG_CODE;
    use crate::vector::{TITLE, width};

    #[test]
    fn every_line_says_what_goes_before_there_is_no_more_room() {
        // The number, the size and the file system of a partition.
        let most = "128: 1023.9 GiB, exFAT".len() as u32;
        for what in 0..6 {
            let id = line(Subject::Disk, &Line::new(what, "")).unwrap();
            for text in all(id) {
                assert_ne!(text, id);
                assert!(
                    (text.chars().count() as u32 + 1 + most) * 8 <= INSIDE,
                    "{text}"
                );
            }
        }
        assert_eq!(line(Subject::Disk, &Line::new(6, "")), None);
        for text in all(title(Subject::Disk)) {
            assert!(
                width(text, TITLE) + 8 + width("WWWW", TITLE) <= INSIDE,
                "{text}"
            );
        }
        for id in [WRONG_CODE, "trusted-plan-hint"] {
            for text in all(id) {
                assert!(text.chars().count() as u32 * 8 <= INSIDE, "{text}");
            }
        }
        for id in [LONG, note(GONE)] {
            for text in all(id) {
                assert_ne!(text, id);
                assert!(width(text, TITLE) <= INSIDE, "{text}");
            }
        }
    }

    #[test]
    fn what_is_left_out_is_seen() {
        assert_eq!(cut("abcde", 5), ("abcde", false));
        assert_eq!(cut("äbcdef", 5), ("äb", true));
        assert_eq!(cut("abc", 1), ("", true));
    }
}
