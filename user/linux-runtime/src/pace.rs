//! When a program is told to draw its next picture. That is what a Wayland frame callback is for: a program that
//! follows it draws no more often than somebody can see, and a film shows each of its pictures for as long as it should.

/// The refresh rate that programs are told, in thousandths of a hertz.
pub const REFRESH: i32 = 60_000;

/// Between two pictures, in nanoseconds. The screen says nothing about when it shows one, so the steps are made here. A
/// program reckons with the rate that it was told, and chooses which picture of a film comes next by it.
pub const PACE: u64 = 1_000_000_000_000 / REFRESH as u64;

/// The same for a window that is minimized. It is not never, because a program may wait for this before it goes on.
pub const HIDDEN_PACE: u64 = 1_000_000_000;

/// The steps of one window.
#[derive(Default)]
pub struct Steps {
    /// The step at which the program was told the last time.
    last: Option<u64>,
    /// When it is to be told again, as long as it waits for that.
    due: Option<u64>,
}

impl Steps {
    /// The program does not wait to be told, or the screen has not taken its last picture yet.
    pub fn stop(&mut self) {
        self.due = None;
    }

    /// When the program is to draw, if it wants to. `None`: now.
    pub fn next(&mut self, now: u64, hidden: bool) -> Option<u64> {
        let next = self.last.map(|last| last.saturating_add(PACE));
        let due = match (hidden, self.due) {
            (true, due) => due.unwrap_or(now.saturating_add(HIDDEN_PACE)),
            // A window that has come back does not wait for the rest of the second.
            (false, _) => next.unwrap_or(now),
        };
        if now < due {
            self.due = Some(due);
            return Some(due);
        }
        self.due = None;
        // Whoever is told a little late keeps the step, or each delay would make all that follow later. After a pause the
        // steps begin again.
        let is_late = now - due >= PACE;
        self.last = Some(if hidden || is_late { now } else { due });
        None
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_window_that_is_seen_draws_in_even_steps() {
        let mut steps = Steps::default();
        assert_eq!(steps.next(50, false), None);
        // However soon the screen has the picture.
        for now in [51, 9_000_000, 50 + PACE - 1] {
            assert_eq!(steps.next(now, false), Some(50 + PACE));
        }
        // Three milliseconds late, and the next one is not.
        assert_eq!(steps.next(50 + PACE + 3_000_000, false), None);
        assert_eq!(
            steps.next(50 + PACE + 4_000_000, false),
            Some(50 + 2 * PACE)
        );
        // After a pause it does not have to wait, and does not make up for what it missed.
        let later = 50 + 9 * PACE + 7;
        assert_eq!(steps.next(later, false), None);
        assert_eq!(steps.next(later + 1, false), Some(later + PACE));
    }

    #[test]
    fn a_minimized_window_draws_once_a_second_and_at_once_when_it_is_back() {
        let mut steps = Steps::default();
        let first = 50 + HIDDEN_PACE;
        assert_eq!(steps.next(50, true), Some(first));
        assert_eq!(steps.next(9_000, true), Some(first));
        assert_eq!(steps.next(first, true), None);
        assert_eq!(steps.next(first + 1, true), Some(first + 1 + HIDDEN_PACE));
        assert_eq!(steps.next(first + 2 * PACE, false), None);
        // Whoever stops waiting begins a new second.
        assert_eq!(steps.next(first, true), Some(first + HIDDEN_PACE));
        steps.stop();
        assert_eq!(steps.next(first + 5, true), Some(first + 5 + HIDDEN_PACE));
    }
}
