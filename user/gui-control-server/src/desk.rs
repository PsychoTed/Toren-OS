// SPDX-License-Identifier: MIT OR Apache-2.0
//! When the program that shows the desktop's icons runs (ADR-0080): Files, in a window below all others. It starts with
//! the desktop and again when it has ended, later each time if it does not last.

const SECOND: u64 = 1_000_000_000;
/// One that ran this long has worked.
const LASTED: u64 = 60 * SECOND;
/// After this many short runs the desktop stays without icons.
const TRIES: u32 = 5;

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
enum State {
    Waits { until: u64 },
    Starts,
    Runs { slot: usize, since: u64 },
    GivenUp,
}

#[derive(Debug)]
pub struct Desk {
    state: State,
    /// Runs in a row that did not last.
    short: u32,
}

impl Desk {
    /// `wanted`: not in a session that has no place for it, such as the one that installs Toren.
    pub fn new(wanted: bool) -> Self {
        let state = match wanted {
            // Zero is no time for the kernel.
            true => State::Waits { until: 1 },
            false => State::GivenUp,
        };
        Self { state, short: 0 }
    }

    /// When to start it, if it is to start.
    pub fn deadline(&self) -> Option<u64> {
        match self.state {
            State::Waits { until } => Some(until),
            _ => None,
        }
    }

    pub fn starts(&mut self) {
        self.state = State::Starts;
    }

    /// The launch that is under way is for the desktop.
    pub fn is_starting(&self) -> bool {
        self.state == State::Starts
    }

    /// It has this window now.
    pub fn runs(&mut self, slot: usize, now: u64) {
        self.state = State::Runs { slot, since: now };
    }

    /// It could not start.
    pub fn failed(&mut self, now: u64) {
        self.wait(now);
    }

    /// This window is gone.
    pub fn closed(&mut self, slot: usize, now: u64) {
        if let State::Runs { slot: own, since } = self.state
            && own == slot
        {
            if now.saturating_sub(since) >= LASTED {
                self.short = 0;
            }
            self.wait(now);
        }
    }

    fn wait(&mut self, now: u64) {
        if self.state == State::GivenUp {
            return;
        }
        self.short += 1;
        self.state = if self.short > TRIES {
            State::GivenUp
        } else {
            // 1, 2, 4, 8 and 16 seconds.
            let pause = SECOND << (self.short - 1);
            State::Waits {
                until: now.saturating_add(pause),
            }
        };
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn it_starts_at_once_and_again_when_it_ends() {
        let mut desk = Desk::new(true);
        assert_eq!(desk.deadline(), Some(1));
        desk.starts();
        assert!(desk.is_starting() && desk.deadline().is_none());
        desk.runs(3, SECOND);
        desk.closed(4, 2 * SECOND);
        assert_eq!(desk.deadline(), None);
        // It lasted, so the pause is the shortest.
        desk.closed(3, 100 * SECOND);
        assert_eq!(desk.deadline(), Some(101 * SECOND));
    }

    #[test]
    fn one_that_does_not_last_is_given_up() {
        let mut desk = Desk::new(true);
        let mut pauses = Vec::new();
        while let Some(at) = desk.deadline() {
            desk.starts();
            desk.runs(1, at);
            desk.closed(1, at);
            pauses.extend(desk.deadline().map(|next| (next - at) / SECOND));
        }
        assert_eq!(pauses, [1, 2, 4, 8, 16]);
        desk.failed(0);
        assert_eq!(desk.deadline(), None);
        assert_eq!(Desk::new(false).deadline(), None);
    }
}
