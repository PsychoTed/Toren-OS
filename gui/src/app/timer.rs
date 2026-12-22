// SPDX-License-Identifier: MIT OR Apache-2.0
//! Timers (ADR-0033 section 1): an app lists the timers it wants for its
//! current state in [`App::timers`](super::App::timers), and the toolkit
//! runs them. A timer starts when it first appears in the list and stops
//! when it is gone, so cancelling one is a state change like any other.

use alloc::vec::Vec;
use core::time::Duration;

/// The shortest period or delay a timer gets; shorter ones are raised to
/// it, so a zero period cannot spin the event loop.
pub const MIN_PERIOD: Duration = Duration::from_millis(10);

/// A timer an app wants while its state calls for it.
///
/// Build one with [`every`], [`stopwatch`] or [`after`]. The `id` names the
/// timer across views: while a timer with the same id and the same kind and
/// duration stays in the list it keeps running; a changed duration or kind
/// restarts it.
#[derive(Clone, Debug)]
pub struct Timer<M> {
    pub(crate) id: &'static str,
    pub(crate) kind: Kind,
    pub(crate) fire: Fire<M>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Kind {
    Every(Duration),
    After(Duration),
}

#[derive(Clone, Debug)]
pub(crate) enum Fire<M> {
    Message(M),
    /// The message gets the time since the timer started.
    Elapsed(fn(Duration) -> M),
}

/// Send `message` every `period`, starting one period after the timer
/// appears. A tick that comes late is delivered once; the ticks it missed
/// are skipped, never queued, so a busy app does not get a burst.
pub fn every<M>(id: &'static str, period: Duration, message: M) -> Timer<M> {
    Timer {
        id,
        kind: Kind::Every(period.max(MIN_PERIOD)),
        fire: Fire::Message(message),
    }
}

/// Like [`every`], but each message carries the time since the timer
/// started: a game clock or a stopwatch shows it as it is, without counting
/// ticks (a late or skipped tick does not make it drift).
///
/// `message` is usually a tuple variant, such as `Msg::Elapsed`.
pub fn stopwatch<M>(id: &'static str, period: Duration, message: fn(Duration) -> M) -> Timer<M> {
    Timer {
        id,
        kind: Kind::Every(period.max(MIN_PERIOD)),
        fire: Fire::Elapsed(message),
    }
}

/// Send `message` once, `delay` after the timer appears. It does not fire
/// again while it stays in the list; take it out of the list to cancel it
/// before it fires, or to be able to start it again.
pub fn after<M>(id: &'static str, delay: Duration, message: M) -> Timer<M> {
    Timer {
        id,
        kind: Kind::After(delay.max(MIN_PERIOD)),
        fire: Fire::Message(message),
    }
}

/// A timer the toolkit is running.
pub(crate) struct Running<M> {
    timer: Timer<M>,
    /// None until the first clock reading after the timer appeared.
    started: Option<Duration>,
    /// When it fires next; None once an `after` timer has fired.
    next: Option<Duration>,
}

/// The app's timers and the toolkit's clock.
pub(crate) struct Timers<M> {
    running: Vec<Running<M>>,
    /// The last monotonic time the backend gave, if any yet.
    now: Option<Duration>,
}

impl<M: Clone> Timers<M> {
    pub fn new() -> Self {
        Self {
            running: Vec::new(),
            now: None,
        }
    }

    /// Match the running timers to the app's list: keep the ones that stay,
    /// start new ones, drop the rest.
    pub fn sync(&mut self, wanted: Vec<Timer<M>>) {
        let mut old = core::mem::take(&mut self.running);
        for timer in wanted {
            // A repeated id counts once.
            if self.running.iter().any(|r| r.timer.id == timer.id) {
                continue;
            }
            let kept = old
                .iter()
                .position(|r| r.timer.id == timer.id && r.timer.kind == timer.kind)
                .map(|i| old.swap_remove(i));
            let running = match kept {
                // The message may carry new state; the schedule stays.
                Some(r) => Running { timer, ..r },
                None => Running {
                    started: self.now,
                    next: self.now.map(|now| now + timer.duration()),
                    timer,
                },
            };
            self.running.push(running);
        }
    }

    /// Move the clock to `now` (it never goes back) and start the timers
    /// that appeared before the first reading.
    pub fn set_time(&mut self, now: Duration) {
        let now = self.now.map_or(now, |old| old.max(now));
        self.now = Some(now);
        for r in &mut self.running {
            if r.started.is_none() {
                r.started = Some(now);
                r.next = Some(now + r.timer.duration());
            }
        }
    }

    /// The last time given, if any yet.
    pub fn now(&self) -> Option<Duration> {
        self.now
    }

    /// Take the message of the first timer that is due, and schedule it on.
    pub fn take_due(&mut self) -> Option<M> {
        let now = self.now?;
        let r = self
            .running
            .iter_mut()
            .find(|r| r.next.is_some_and(|next| next <= now))?;
        let started = r.started.unwrap_or(now);
        let elapsed = now.saturating_sub(started);
        r.next = match r.timer.kind {
            Kind::After(_) => None,
            Kind::Every(period) => {
                // The next multiple of the period after now: late ticks
                // are skipped, and the schedule does not drift.
                let periods = elapsed.as_nanos() / period.as_nanos() + 1;
                let offset = period.as_nanos() * periods;
                Some(started + Duration::from_nanos(u64::try_from(offset).unwrap_or(u64::MAX)))
            }
        };
        Some(match &r.timer.fire {
            Fire::Message(message) => message.clone(),
            Fire::Elapsed(message) => message(elapsed),
        })
    }

    /// When the next timer is due, on the backend's clock.
    pub fn next(&self) -> Option<Duration> {
        if self.running.iter().any(|r| r.started.is_none()) {
            // Waiting for the first clock reading.
            return Some(self.now.unwrap_or_default());
        }
        self.running.iter().filter_map(|r| r.next).min()
    }

    pub fn count(&self) -> usize {
        self.running.len()
    }
}

impl<M> Timer<M> {
    fn duration(&self) -> Duration {
        match self.kind {
            Kind::Every(d) | Kind::After(d) => d,
        }
    }
}
