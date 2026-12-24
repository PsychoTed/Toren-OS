// SPDX-License-Identifier: MIT OR Apache-2.0

//! When the full-screen indicator shows (ADR-0024 section 4): for a few seconds after a window
//! fills the screen, and again while the pointer rests at the top edge. A full-screen program
//! can draw a false desktop, and this is how the user asks who really has the screen.
//!
//! Pure state, without drawing.
#![forbid(unsafe_code)]

use crate::autohide::REVEAL_DELAY_NS;

/// How long the indicator shows after the last reason for it.
pub const SHOW_NS: u64 = 3_000_000_000;

#[derive(Debug, Default)]
pub struct Note {
    until: Option<u64>,
    /// The pointer is at the top edge of a full-screen window since then.
    resting: Option<u64>,
}

impl Note {
    /// A window went full screen.
    pub fn show(&mut self, now: u64) {
        self.until = Some(now.saturating_add(SHOW_NS));
    }

    pub fn visible(&self) -> bool {
        self.until.is_some()
    }

    /// The pointer moved; `at_edge` if it is on the top row over a full-screen window.
    pub fn pointer(&mut self, at_edge: bool, now: u64) {
        self.resting = at_edge.then(|| self.resting.unwrap_or(now));
    }

    /// Show or hide what is due. True if [`Note::visible`] changed.
    pub fn tick(&mut self, now: u64) -> bool {
        let before = self.visible();
        if self.until.is_some_and(|until| now >= until) {
            self.until = None;
        }
        let rested = |since| now.saturating_sub(since) >= REVEAL_DELAY_NS;
        if self.until.is_none() && self.resting.is_some_and(rested) {
            self.show(now);
        }
        before != self.visible()
    }

    /// When [`Note::tick`] must run next.
    pub fn deadline(&self) -> Option<u64> {
        self.until.or(self
            .resting
            .map(|since| since.saturating_add(REVEAL_DELAY_NS)))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const MS: u64 = 1_000_000;

    #[test]
    fn it_shows_for_a_while_and_again_when_the_pointer_rests_at_the_top() {
        let mut note = Note::default();
        note.show(0);
        assert!(!note.tick(SHOW_NS - 1) && note.visible());
        assert!(note.tick(SHOW_NS) && !note.visible());
        assert_eq!(note.deadline(), None);

        let start = 5000 * MS;
        note.pointer(true, start);
        // Moving along the edge keeps the start time.
        note.pointer(true, start + 100 * MS);
        assert_eq!(note.deadline(), Some(start + REVEAL_DELAY_NS));
        assert!(!note.tick(start + REVEAL_DELAY_NS - 1));
        assert!(note.tick(start + REVEAL_DELAY_NS) && note.visible());
        // It stays while the pointer does, and goes after the pointer has left.
        let end = start + REVEAL_DELAY_NS + SHOW_NS;
        assert!(!note.tick(end) && note.visible());
        note.pointer(false, end);
        assert!(note.tick(end + SHOW_NS) && !note.visible());
    }

    #[test]
    fn a_quick_pass_over_the_edge_shows_nothing() {
        let mut note = Note::default();
        note.pointer(true, 0);
        note.pointer(false, 50 * MS);
        assert!(!note.tick(REVEAL_DELAY_NS * 2) && !note.visible());
        assert_eq!(note.deadline(), None);
    }
}
