//! When a program is told to draw its next picture. That is what a Wayland frame callback is for: a program that
//! follows it draws no more often than somebody can see.

/// Between two pictures when nothing else paces them, in nanoseconds.
pub const PACE: u64 = 16_000_000;

/// The same for a window that is minimized. It is not never, because a program may wait for this before it goes on.
pub const HIDDEN_PACE: u64 = 1_000_000_000;

/// When it is to draw, if it wants to. Before, `waits` was that time.
///
/// `shown` is whether the screen has just taken the last picture, which is the best time for the next one.
pub fn due(waits: Option<u64>, now: u64, hidden: bool, shown: bool) -> u64 {
    if hidden {
        return waits.unwrap_or(now.saturating_add(HIDDEN_PACE));
    }
    if shown {
        return now;
    }
    // A window that has come back does not wait for the rest of the second.
    let soon = now.saturating_add(PACE);
    waits.map_or(soon, |waits| waits.min(soon))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_window_that_is_seen_draws_with_the_screen() {
        assert_eq!(due(None, 50, false, true), 50);
        assert_eq!(due(Some(PACE), 50, false, true), 50);
        assert_eq!(due(None, 50, false, false), 50 + PACE);
        assert_eq!(due(Some(PACE), 50, false, false), PACE);
    }

    #[test]
    fn a_minimized_window_draws_once_a_second_and_at_once_when_it_is_back() {
        // Also when the screen takes its pictures sooner.
        let first = due(None, 50, true, true);
        assert_eq!(first, 50 + HIDDEN_PACE);
        assert_eq!(due(Some(first), 9_000, true, true), first);
        assert_eq!(due(Some(first), 9_000, false, false), 9_000 + PACE);
    }
}
