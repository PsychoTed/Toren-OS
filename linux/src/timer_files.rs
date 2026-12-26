// SPDX-License-Identifier: MIT OR Apache-2.0

//! Timers that are files (`timerfd`), so that a program can wait for them together with sockets and pipes. Reading
//! one tells how often it has rung.

use crate::calls::{Reply, clock, int};
use crate::files::{Object, Open};
use crate::{Clock, CounterState, Errno, Host, Pipes, Process, Source, layout};
use alloc::vec::Vec;
use linux_raw_sys::general as raw;

const CANCEL_ON_SET: u32 = 2;

/// When something rings, in nanoseconds of [`Clock::Monotonic`]. `next` is 0 when it does not.
#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub struct Timer {
    pub next: u64,
    /// From one time to the next, 0 for only one.
    pub interval: u64,
}

impl Timer {
    /// How often it has rung until `now` since it was last asked, and how it goes on.
    pub fn at(self, now: u64) -> (u64, Timer) {
        if self.next == 0 || now < self.next {
            return (0, self);
        }
        let late = now.saturating_sub(self.next);
        // Without an interval it rings once.
        let Some(more) = late.checked_div(self.interval) else {
            return (1, Timer { next: 0, ..self });
        };
        let rings = more.saturating_add(1);
        let next = self
            .next
            .saturating_add(rings.saturating_mul(self.interval));
        (rings, Timer { next, ..self })
    }

    /// `struct itimerspec` of what is left.
    fn left(self, now: u64) -> [u8; 32] {
        let next = self.at(now).1.next;
        let left = match next {
            0 => 0,
            next => next.saturating_sub(now),
        };
        let mut out = [0; 32];
        let (interval, value) = out.split_at_mut(16);
        interval.copy_from_slice(&layout::timespec(self.interval));
        value.copy_from_slice(&layout::timespec(left));
        out
    }
}

impl Process {
    pub(crate) fn timerfd(&mut self, host: &mut impl Host, id: u64, flags: u64) -> Reply {
        let flags = int(flags);
        if flags & !(raw::TFD_CLOEXEC | raw::TFD_NONBLOCK) != 0 {
            return Err(Errno::EINVAL);
        }
        let clock = match int(id) {
            raw::CLOCK_REALTIME | raw::CLOCK_MONOTONIC | raw::CLOCK_BOOTTIME => clock(id)?,
            // They would wake the computer up.
            raw::CLOCK_REALTIME_ALARM | raw::CLOCK_BOOTTIME_ALARM => return Err(Errno::EPERM),
            _ => return Err(Errno::EINVAL),
        };
        let limit = self.open_files();
        self.files.check_room(1, limit)?;
        let object = Object::Timer {
            counter: host.pipes().create_counter(0)?,
            real: clock == Clock::Real,
        };
        let open = Open::new(host, object, raw::O_RDWR | flags & raw::TFD_NONBLOCK);
        self.files.open(open, limit, flags & raw::TFD_CLOEXEC != 0)
    }

    /// Its counter, and the clock that its times are on.
    fn timer(&self, fd: u64) -> Result<(u64, Clock), Errno> {
        match self.files.get(fd)?.object {
            Object::Timer { counter, real } => {
                Ok((counter, if real { Clock::Real } else { Clock::Monotonic }))
            }
            _ => Err(Errno::EINVAL),
        }
    }

    pub(crate) fn timerfd_settime(
        &mut self,
        host: &mut impl Host,
        fd: u64,
        flags: u64,
        new: u64,
        old: u64,
    ) -> Reply {
        let new = self.get::<32>(host, new)?;
        let flags = int(flags);
        let (interval, value) = new.split_at(16);
        let times = [interval, value].map(layout::parse_timespec);
        let ([Some(interval), Some(value)], 0) = (
            times,
            // Nobody sets the clock, so nothing has to be cancelled then.
            flags & !(raw::TFD_TIMER_ABSTIME | CANCEL_ON_SET),
        ) else {
            return Err(Errno::EINVAL);
        };
        let (counter, clock) = self.timer(fd)?;
        let now = host.now(Clock::Monotonic);
        let next = if value == 0 {
            0
        } else if flags & raw::TFD_TIMER_ABSTIME != 0 {
            // A time that is over is one now.
            Self::monotonic(host, clock, value).max(1)
        } else {
            now.saturating_add(value)
        };
        // What it rang until now is over, but counts as changes.
        host.pipes().take_rings(counter, now);
        let before = host.pipes().set_timer(counter, Timer { next, interval });
        if old != 0 {
            self.memory.write(host, old, &before.left(now))?;
        }
        Ok(0)
    }

    pub(crate) fn timerfd_gettime(&mut self, host: &mut impl Host, fd: u64, addr: u64) -> Reply {
        let (counter, _) = self.timer(fd)?;
        let now = host.now(Clock::Monotonic);
        let left = host.pipes().counter(counter).timer.left(now);
        self.memory.write(host, addr, &left)?;
        Ok(0)
    }

    /// How often it has rung, as `eventfd` counts.
    pub(crate) fn read_timer(
        &mut self,
        host: &mut impl Host,
        counter: u64,
        flags: u32,
        [addr, len]: [u64; 2],
    ) -> Reply {
        if len < 8 {
            return Err(Errno::EINVAL);
        }
        let rings = loop {
            let now = host.now(Clock::Monotonic);
            let rings = host.pipes().take_rings(counter, now);
            if rings != 0 {
                break rings;
            }
            let state = host.pipes().counter(counter);
            let ((rang, _), sources) = Self::timer_state(host, counter, state);
            if rang {
                // Just now, and the sources know that already, so they would not end a wait.
                continue;
            }
            let deadline = if flags & raw::O_NONBLOCK != 0 {
                0
            } else {
                u64::MAX
            };
            if !self.wait(host, &sources, deadline)? {
                return Err(Errno::EAGAIN);
            }
        };
        self.memory.write(host, addr, &rings.to_le_bytes())?;
        Ok(8)
    }

    /// Whether it has rung, with a number that changes each time, and what to wait for.
    pub(crate) fn timer_state(
        host: &mut impl Host,
        counter: u64,
        state: CounterState,
    ) -> ((bool, u64), Vec<Source>) {
        let now = host.now(Clock::Monotonic);
        let (rings, timer) = state.timer.at(now);
        let mut sources = alloc::vec![Source::CounterChanged(counter, state.changes)];
        if timer.next != 0 {
            sources.push(Source::Time(timer.next));
        }
        let changes = state.changes.wrapping_add(rings);
        ((rings != 0, changes), sources)
    }
}

/// For each of `sources`, whether a wait for it is over.
pub(crate) fn are_ready(host: &mut impl Host, sources: &[Source]) -> Vec<bool> {
    let is_time = |source: &Source| matches!(source, Source::Time(_));
    if !sources.iter().any(is_time) {
        return host.are_ready(sources);
    }
    let now = host.now(Clock::Monotonic);
    let others: Vec<Source> = sources.iter().filter(|s| !is_time(s)).copied().collect();
    let mut others = host.are_ready(&others).into_iter();
    let ready = sources.iter().map(|source| match source {
        Source::Time(time) => now >= *time,
        _ => others.next().unwrap_or(false),
    });
    ready.collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn rings() {
        let once = Timer {
            next: 10,
            interval: 0,
        };
        assert_eq!(once.at(9), (0, once));
        assert_eq!(once.at(10), (1, Timer::default()));
        let often = Timer {
            next: 10,
            interval: 5,
        };
        let later = |next| Timer { next, interval: 5 };
        assert_eq!(often.at(10), (1, later(15)));
        assert_eq!(often.at(14), (1, later(15)));
        assert_eq!(often.at(25), (4, later(30)));
        assert_eq!(later(0).at(u64::MAX), (0, later(0)));
        assert_eq!(later(1).at(u64::MAX).0, u64::MAX / 5);
    }
}
