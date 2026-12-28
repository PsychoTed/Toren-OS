// SPDX-License-Identifier: MIT OR Apache-2.0
//! Toren's side of the pipe `sound` (user/sound-link.rs): one stream after another, no more ahead than the format says.

use crate::memory::Memory;
use crate::port::Port;
use crate::sound_link::{Format, RATE, Report};

/// Lateness is counted in frames, up to 21 ms. More is counted as that, except for the mean and the worst.
const LATE_MAX: usize = 1024;

#[derive(PartialEq, Eq)]
enum State {
    /// Our end is closed, and the guest's program lets go of its own before the next stream.
    Between,
    /// Our end is open, and the program has not opened its own.
    Offered,
    Plays,
}

pub struct Stream {
    state: State,
    format: [u8; Format::SIZE],
    period: usize,
    /// Bytes of the stream that the guest has, and those that it may have.
    sent: usize,
    allowed: usize,
    /// The part of a report that has come.
    report: [u8; Report::SIZE],
    filled: usize,
}

impl Stream {
    pub fn new() -> Self {
        Self {
            state: State::Between,
            format: [0; Format::SIZE],
            period: 0,
            sent: 0,
            allowed: 0,
            report: [0; Report::SIZE],
            filled: 0,
        }
    }

    /// Opens our end when the guest's program is ready for it. `true`: it has just opened its own, and a stream begins.
    pub fn offer(&mut self, port: &mut Port, ram: &mut impl Memory, format: Format) -> bool {
        if self.state == State::Between && !port.opened() {
            port.connect(true);
            port.control(ram);
            self.state = State::Offered;
        }
        let begins = self.state == State::Offered && port.opened();
        if begins {
            self.state = State::Plays;
            self.format = format.encode();
            self.period = format.period_bytes();
            (self.sent, self.filled) = (0, 0);
            self.allowed = Format::SIZE + self.period * (format.periods as usize + 1);
        }
        begins
    }

    pub fn plays(&mut self, port: &Port) -> bool {
        if self.state == State::Plays && !port.opened() {
            // It opened the pipe before it knew that our end was open, and lets go of it to try again.
            self.state = State::Offered;
        }
        self.state == State::Plays
    }

    /// Our end is closed.
    pub fn is_closed(&self) -> bool {
        self.state == State::Between
    }

    /// The next report, if one has come. `Some(None)`: it makes no sense.
    pub fn report(&mut self, port: &mut Port, ram: &mut impl Memory) -> Option<Option<Report>> {
        self.filled += port.receive(ram, &mut self.report[self.filled..]);
        if self.filled < Report::SIZE {
            return None;
        }
        self.filled = 0;
        let report = Report::decode(&self.report);
        if let Some(Report::Played { .. }) = report {
            self.allowed += self.period;
        }
        Some(report)
    }

    /// Sends what the guest may have. `sound` gets the place in the stream, in bytes, and fills a part from its start: with
    /// the same bytes when it is asked for the same place again. It answers how many there are.
    pub fn send(
        &mut self,
        port: &mut Port,
        ram: &mut impl Memory,
        mut sound: impl FnMut(usize, &mut [u8]) -> usize,
    ) {
        while self.sent < self.allowed {
            let mut part = [0; 4096];
            let length = match self.format.get(self.sent..) {
                Some(rest) if !rest.is_empty() => {
                    part[..rest.len()].copy_from_slice(rest);
                    rest.len()
                }
                _ => {
                    let length = (self.allowed - self.sent).min(part.len());
                    sound(self.sent - Format::SIZE, &mut part[..length])
                }
            };
            match port.send(ram, &part[..length]) {
                0 => return,
                sent => self.sent += sent,
            }
        }
    }

    pub fn close(&mut self, port: &mut Port) {
        port.connect(false);
        self.state = State::Between;
    }
}

/// What became of a stream.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Summary {
    pub played: u32,
    pub missed: u32,
    pub starved: u32,
    /// From the interrupt to the guest's program, in microseconds.
    pub mean: u64,
    pub p999: u64,
    pub worst: u64,
}

/// Adds up the reports of a stream.
pub struct Tally {
    pub played: u32,
    missed: u32,
    starved: u32,
    late: [u32; LATE_MAX + 1],
    total: u64,
    worst: u32,
}

impl Tally {
    pub fn new() -> Self {
        Self {
            played: 0,
            missed: 0,
            starved: 0,
            late: [0; LATE_MAX + 1],
            total: 0,
            worst: 0,
        }
    }

    pub fn count(&mut self, late: u32, missed: u32, starved: u32) {
        (self.missed, self.starved) = (missed, starved);
        let place = &mut self.late[(late as usize).min(LATE_MAX)];
        *place = place.saturating_add(1);
        self.played = self.played.saturating_add(1);
        // More than an hour behind is nonsense, and does not spoil the sum.
        self.total += u64::from(late.min(3600 * RATE));
        self.worst = self.worst.max(late);
    }

    pub fn result(&self) -> Summary {
        let micros = |frames: u64| frames * 1_000_000 / u64::from(RATE);
        let mut left = self.played.div_ceil(1000);
        // From the worst down, until a thousandth is behind.
        let p999 = self.late.iter().enumerate().rev().find(|(_, count)| {
            left = left.saturating_sub(**count);
            left == 0
        });
        Summary {
            played: self.played,
            missed: self.missed,
            starved: self.starved,
            mean: micros(self.total) / u64::from(self.played.max(1)),
            p999: micros(p999.map_or(0, |(frames, _)| frames as u64)),
            worst: micros(self.worst.into()),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn lateness_is_summed_up() {
        let mut tally = Tally::new();
        (0..1000).for_each(|_| tally.count(0, 0, 0));
        (0..998).for_each(|_| tally.count(48, 0, 0));
        tally.count(96, 0, 0);
        tally.count(4800, 3, 1);
        let result = tally.result();
        // Two of 2000 are a thousandth.
        assert_eq!(result.p999, 2000);
        assert_eq!(result.worst, 100_000);
        assert_eq!(result.mean, (998 * 1000 + 2000 + 100_000) / 2000);
        assert_eq!((result.missed, result.starved), (3, 1));
    }
}
