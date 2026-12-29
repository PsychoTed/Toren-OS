// SPDX-License-Identifier: MIT OR Apache-2.0
//! A trusted dialog takes no press until the user has had time to see it
//! (ADR-0037, GUI-171).
//!
//! An app chooses when a file dialog opens, so it could invite a double
//! click, or a repeated Enter, whose second press lands on the dialog's
//! confirming button. The compositor therefore drops key and button presses
//! for a trusted window until it has been in front for `DELAY_NS`, counted
//! from its first frame and again each time it returns to the front.
//!
//! What counts is when the press was made, not when the compositor got to
//! it: a press that waited in the queue while the dialog was drawn is old.

use crate::slots::{NoRoom, Slots};

/// Browsers wait about as long before their permission prompts take a click.
pub const DELAY_NS: u64 = 500_000_000;

#[derive(Default)]
pub struct DialogGuard {
    /// Trusted windows with a frame on screen, by slot.
    drawn: Slots<bool>,
    /// The trusted window in front, and since when.
    front: Option<(usize, u64)>,
}

impl DialogGuard {
    pub fn make_room(&mut self, windows: usize) -> Result<(), NoRoom> {
        self.drawn.make_room(windows)
    }

    /// A trusted window's frame is on screen. Only its first one counts.
    pub fn drawn(&mut self, slot: usize, now: u64) {
        if core::mem::replace(&mut self.drawn[slot], true) {
            return;
        }
        if let Some((front, since)) = &mut self.front
            && *front == slot
        {
            *since = now;
        }
    }

    pub fn closed(&mut self, slot: usize) {
        self.drawn[slot] = false;
        self.front = self.front.filter(|&(front, _)| front != slot);
    }

    /// The trusted window that has the focus now, if it is one.
    pub fn focused(&mut self, slot: Option<usize>, now: u64) {
        if self.front.map(|(front, _)| front) != slot {
            self.front = slot.map(|slot| (slot, now));
        }
    }

    /// Whether to drop a press made at `pressed`.
    pub fn holds(&self, pressed: u64) -> bool {
        self.front.is_some_and(|(slot, since)| {
            !self.drawn[slot] || pressed < since.saturating_add(DELAY_NS)
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const SHOWN: u64 = 7_000_000_000;

    fn empty() -> DialogGuard {
        let mut guard = DialogGuard::default();
        guard.make_room(8).unwrap();
        guard
    }

    fn shown() -> DialogGuard {
        let mut guard = empty();
        guard.focused(Some(3), SHOWN - 90);
        guard.drawn(3, SHOWN);
        guard
    }

    #[test]
    fn a_new_dialog_takes_no_press_for_half_a_second() {
        let guard = shown();
        assert!(guard.holds(SHOWN));
        assert!(guard.holds(SHOWN + DELAY_NS - 1));
        assert!(!guard.holds(SHOWN + DELAY_NS));
    }

    #[test]
    fn a_press_made_before_the_dialog_is_held_however_late_it_is_read() {
        assert!(shown().holds(SHOWN - 1));
        assert!(shown().holds(0));
    }

    #[test]
    fn the_wait_starts_at_the_first_frame_and_later_frames_do_not_restart_it() {
        let mut guard = empty();
        guard.focused(Some(3), 0);
        assert!(guard.holds(SHOWN), "nothing to see yet");
        guard.drawn(3, SHOWN);
        guard.drawn(3, SHOWN + DELAY_NS);
        guard.focused(Some(3), SHOWN + DELAY_NS);
        assert!(!guard.holds(SHOWN + DELAY_NS));
    }

    #[test]
    fn a_dialog_that_returns_to_the_front_waits_again() {
        let mut guard = shown();
        let back = SHOWN + 10 * DELAY_NS;
        guard.focused(None, back - 1);
        assert!(!guard.holds(back - 1), "ordinary windows are never held");
        guard.focused(Some(3), back);
        assert!(guard.holds(back + DELAY_NS - 1));
        assert!(!guard.holds(back + DELAY_NS));
    }

    #[test]
    fn the_next_dialog_in_the_same_slot_waits_again() {
        let mut guard = shown();
        let next = SHOWN + 10 * DELAY_NS;
        guard.closed(3);
        guard.focused(Some(3), next);
        assert!(guard.holds(next + 2 * DELAY_NS), "no frame of its own yet");
        guard.drawn(3, next + 2 * DELAY_NS);
        assert!(guard.holds(next + 3 * DELAY_NS - 1));
        assert!(!guard.holds(next + 3 * DELAY_NS));
    }

    #[test]
    fn another_dialog_in_front_has_its_own_wait() {
        let mut guard = shown();
        let other = SHOWN + 10 * DELAY_NS;
        guard.focused(Some(5), other);
        guard.drawn(5, other);
        assert!(guard.holds(other));
        guard.closed(3);
        assert!(
            guard.holds(other + 1),
            "closing the one behind changes nothing"
        );
    }
}
