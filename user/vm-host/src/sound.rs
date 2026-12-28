// SPDX-License-Identifier: MIT OR Apache-2.0
//! Toren's side of the pipe `sound` (user/sound-link.rs) until there is an audio service: a tone for listening to, and how
//! late the guest was with each period (ADR-0071).

use crate::memory::Memory;
use crate::port::Port;
use crate::sound_link::{FRAME, Format, RATE, Report};

/// The steps of the measurement, unless others are asked for: 21.33, 10, 5 and 1.33 ms.
const PERIODS: [u32; STEPS] = [1024, 480, 240, 64];
const STEPS: usize = 4;
const BUFFER: u32 = 2;
/// The guest says something at least this often, or the stream has failed. Its first start takes a while.
const SILENCE_NS: u64 = 60_000_000_000;
/// What the guest gets for stopping the last stream before it is ended.
const STOP_NS: u64 = 1_000_000_000;
/// Lateness is counted in frames, up to 21 ms. More is counted as that, except for the mean and the worst.
const LATE_MAX: usize = 1024;

/// What was asked for: `SECONDS` or `SECONDS:PERIOD,PERIOD...`, at most [`STEPS`] of them. `+THREADS` behind it keeps that many
/// threads busy meanwhile.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Plan {
    seconds: u32,
    steps: [Option<Format>; STEPS],
    pub load: u32,
}

impl Plan {
    pub fn parse(text: &str) -> Option<Self> {
        let (text, load) = match text.split_once('+') {
            Some((text, load)) => (text, load.parse().ok().filter(|load| *load <= 64)?),
            None => (text, 0),
        };
        let (seconds, periods) = match text.split_once(':') {
            Some((seconds, periods)) => (seconds, Some(periods)),
            None => (text, None),
        };
        let format = |period: u32| {
            Format::decode(
                &Format {
                    period,
                    periods: BUFFER,
                }
                .encode(),
            )
        };
        let mut steps = [None; STEPS];
        match periods {
            None => steps = PERIODS.map(format),
            Some(periods) => {
                for (at, period) in periods.split(',').enumerate() {
                    *steps.get_mut(at)? = Some(format(period.parse().ok()?)?);
                }
            }
        }
        let seconds = seconds.parse().ok().filter(|s| (1..=3600).contains(s))?;
        Some(Self {
            seconds,
            steps,
            load,
        })
    }
}

/// What became of a stream.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Result {
    pub format: Format,
    pub played: u32,
    pub missed: u32,
    pub starved: u32,
    /// From the interrupt to the guest's program, in microseconds.
    pub mean: u64,
    pub p999: u64,
    pub worst: u64,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum News {
    /// The controller plays the first of it.
    Begins(Format),
    Ended(Result),
    /// Linux's error number, or 0 if the guest was silent or made no sense.
    Failed(Format, u32),
    /// No step is left.
    Done,
}

enum State {
    /// Our end is closed, and the guest's program lets go of its own before the next stream.
    Between,
    /// Our end is open, and the program has not opened its own.
    Offered,
    Plays,
}

pub struct Player {
    plan: Plan,
    step: usize,
    state: State,
    /// When the guest last said something, and when it said that it plays.
    heard: u64,
    began: u64,
    /// Bytes of the stream that the guest has, and those that it may have.
    sent: usize,
    allowed: usize,
    /// The part of a report that has come.
    report: [u8; Report::SIZE],
    filled: usize,
    played: u32,
    missed: u32,
    starved: u32,
    late: [u32; LATE_MAX + 1],
    total: u64,
    worst: u32,
}

impl Player {
    pub fn new(plan: Plan, now: u64) -> Self {
        Self {
            plan,
            step: 0,
            state: State::Between,
            heard: now,
            began: now,
            sent: 0,
            allowed: 0,
            report: [0; Report::SIZE],
            filled: 0,
            played: 0,
            missed: 0,
            starved: 0,
            late: [0; LATE_MAX + 1],
            total: 0,
            worst: 0,
        }
    }

    /// Moves what waits. Call it again after news, and at least now and then without any.
    pub fn exchange(&mut self, port: &mut Port, ram: &mut impl Memory, now: u64) -> Option<News> {
        port.control(ram);
        let Some(format) = self.plan.steps.get(self.step).copied().flatten() else {
            // The program stops the controller before it lets go of the pipe. Without that the last sound in the buffer
            // is heard again and again until the kernel has taken the controller back.
            let stopping = port.opened() && now.saturating_sub(self.heard) <= STOP_NS;
            return (!stopping).then_some(News::Done);
        };
        if now.saturating_sub(self.heard) > SILENCE_NS {
            return Some(self.failed(port, format, 0, now));
        }
        if matches!(self.state, State::Between) && !port.opened() {
            port.connect(true);
            port.control(ram);
            self.state = State::Offered;
        }
        if matches!(self.state, State::Offered) && port.opened() {
            self.state = State::Plays;
            self.began = now;
            (self.sent, self.filled) = (0, 0);
            (self.played, self.missed, self.starved) = (0, 0, 0);
            (self.total, self.worst) = (0, 0);
            self.late.fill(0);
            self.allowed = Format::SIZE + format.period_bytes() * (format.periods as usize + 1);
        }
        if !matches!(self.state, State::Plays) {
            return None;
        }
        if !port.opened() {
            // It opened the pipe before it knew that our end was open, and lets go of it to try again.
            self.state = State::Offered;
            return None;
        }
        loop {
            self.filled += port.receive(ram, &mut self.report[self.filled..]);
            if self.filled < Report::SIZE {
                break;
            }
            self.filled = 0;
            self.heard = now;
            match Report::decode(&self.report) {
                Some(Report::Started) => {
                    self.began = now;
                    return Some(News::Begins(format));
                }
                Some(Report::Played {
                    late,
                    missed,
                    starved,
                }) => {
                    self.count(late);
                    (self.missed, self.starved) = (missed, starved);
                    self.allowed += format.period_bytes();
                }
                Some(Report::Failed(error)) => return Some(self.failed(port, format, error, now)),
                None => return Some(self.failed(port, format, 0, now)),
            }
            if self.over(format, now) {
                let result = self.result(format);
                self.next(port, now);
                return Some(News::Ended(result));
            }
        }
        self.send(port, ram, format);
        None
    }

    /// All of it has been played, or the time is up: a guest that is always too late starts the controller again and
    /// again, and would need many times as long for as many periods.
    fn over(&self, format: Format, now: u64) -> bool {
        let seconds = u64::from(self.plan.seconds);
        u64::from(self.played) * u64::from(format.period) >= seconds * u64::from(RATE)
            || now.saturating_sub(self.began) > (seconds + 1) * 1_000_000_000
    }

    fn send(&mut self, port: &mut Port, ram: &mut impl Memory, format: Format) {
        while self.sent < self.allowed {
            let mut part = [0; 4096];
            let head = format.encode();
            let length = match head.get(self.sent..) {
                Some(rest) if !rest.is_empty() => {
                    part[..rest.len()].copy_from_slice(rest);
                    rest.len()
                }
                _ => {
                    let from = self.sent - Format::SIZE;
                    let length = (self.allowed - self.sent).min(part.len());
                    for (at, byte) in part[..length].iter_mut().enumerate() {
                        *byte = tone((from + at) / FRAME)[(from + at) % FRAME];
                    }
                    length
                }
            };
            match port.send(ram, &part[..length]) {
                0 => return,
                sent => self.sent += sent,
            }
        }
    }

    fn failed(&mut self, port: &mut Port, format: Format, error: u32, now: u64) -> News {
        self.next(port, now);
        News::Failed(format, error)
    }

    fn next(&mut self, port: &mut Port, now: u64) {
        port.connect(false);
        self.step += 1;
        self.state = State::Between;
        self.heard = now;
    }

    fn count(&mut self, late: u32) {
        self.late[(late as usize).min(LATE_MAX)] += 1;
        self.played += 1;
        // More than an hour behind is nonsense, and does not spoil the sum.
        self.total += u64::from(late.min(3600 * RATE));
        self.worst = self.worst.max(late);
    }

    fn result(&self, format: Format) -> Result {
        let micros = |frames: u64| frames * 1_000_000 / u64::from(RATE);
        let mut left = self.played.div_ceil(1000);
        // From the worst down, until a thousandth is behind.
        let p999 = self.late.iter().enumerate().rev().find(|(_, count)| {
            left = left.saturating_sub(**count);
            left == 0
        });
        Result {
            format,
            played: self.played,
            missed: self.missed,
            starved: self.starved,
            mean: micros(self.total) / u64::from(self.played.max(1)),
            p999: micros(p999.map_or(0, |(frames, _)| frames as u64)),
            worst: micros(self.worst.into()),
        }
    }
}

/// 440 Hz at the left and 660 Hz at the right, not loud. tools/driver-vm/sound-tone.py finds them in a recording.
fn tone(frame: usize) -> [u8; FRAME] {
    // Both frequencies have whole steps in a wave of 2400.
    let [l0, l1] = wave(frame * 22 % WAVE).to_le_bytes();
    let [r0, r1] = wave(frame * 33 % WAVE).to_le_bytes();
    [l0, l1, r0, r1]
}

const WAVE: usize = 2400;

/// A sine by Bhaskara's formula, which is wrong by less than two in a thousand.
fn wave(at: usize) -> i16 {
    const PEAK: i64 = 4000;
    const HALF: i64 = WAVE as i64 / 2;
    let x = at as i64 % HALF;
    let part = x * (HALF - x);
    let value = PEAK * 16 * part / (5 * HALF * HALF - 4 * part);
    if at as i64 >= HALF {
        -value as i16
    } else {
        value as i16
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::port::tests::Guest;

    #[test]
    fn plans() {
        let plan = Plan::parse("600").unwrap();
        assert_eq!(plan.steps.map(|step| step.unwrap().period), PERIODS);
        assert_eq!(plan.load, 0);
        assert_eq!(Plan::parse("600+7"), Some(Plan { load: 7, ..plan }));
        let plan = Plan::parse("5:512,64").unwrap();
        assert_eq!(plan.seconds, 5);
        assert_eq!(
            plan.steps.map(|step| step.map(|step| step.period)),
            [Some(512), Some(64), None, None]
        );
        for wrong in [
            "",
            "0",
            "4000",
            "5:",
            "5:63",
            "5:5000",
            "5:64,64,64,64,64",
            "x",
            "5:64:64",
            "5+",
            "5+65",
            "+1",
        ] {
            assert_eq!(Plan::parse(wrong), None, "{wrong}");
        }
    }

    #[test]
    fn the_wave_is_a_sine() {
        for at in 0..WAVE {
            let sine = (at as f64 * std::f64::consts::TAU / WAVE as f64).sin() * 4000.0;
            assert!((f64::from(wave(at)) - sine).abs() < 9.0, "{at}");
        }
    }

    fn player(plan: &str) -> (Player, Guest) {
        (
            Player::new(Plan::parse(plan).unwrap(), 0),
            Guest::new("sound"),
        )
    }

    #[test]
    fn a_guest_that_never_opens_the_pipe_is_given_up() {
        let (mut player, mut guest) = player("1:64,128");
        let mut exchange = |now| player.exchange(&mut guest.port, &mut guest.ram, now);
        assert_eq!(exchange(1), None);
        assert_eq!(exchange(SILENCE_NS), None);
        assert!(matches!(exchange(SILENCE_NS + 1), Some(News::Failed(f, 0)) if f.period == 64));
        assert_eq!(exchange(SILENCE_NS + 2), None);
        assert!(
            matches!(exchange(2 * SILENCE_NS + 2), Some(News::Failed(f, 0)) if f.period == 128)
        );
        assert_eq!(exchange(2 * SILENCE_NS + 3), Some(News::Done));
    }

    #[test]
    fn the_last_stream_is_stopped_before_the_guest_ends() {
        for lets_go in [true, false] {
            let (mut player, mut guest) = player("1:480");
            assert_eq!(player.exchange(&mut guest.port, &mut guest.ram, 0), None);
            guest.open();
            assert_eq!(player.exchange(&mut guest.port, &mut guest.ram, 0), None);
            player.next(&mut guest.port, 10);
            assert_eq!(player.exchange(&mut guest.port, &mut guest.ram, 11), None);
            let end = if lets_go {
                guest.close();
                12
            } else {
                assert_eq!(
                    player.exchange(&mut guest.port, &mut guest.ram, 10 + STOP_NS),
                    None
                );
                11 + STOP_NS
            };
            assert_eq!(
                player.exchange(&mut guest.port, &mut guest.ram, end),
                Some(News::Done)
            );
        }
    }

    #[test]
    fn a_step_ends_after_its_sound_or_its_time() {
        let (mut player, _) = player("2:480");
        let format = player.plan.steps[0].unwrap();
        player.began = 5_000_000_000;
        assert!(!player.over(format, 8_000_000_000));
        assert!(player.over(format, 8_000_000_001));
        player.played = 199;
        assert!(!player.over(format, 7_000_000_000));
        player.played = 200;
        assert!(player.over(format, 7_000_000_000));
    }

    #[test]
    fn lateness_is_summed_up() {
        let (mut player, _) = player("1");
        (0..1000).for_each(|_| player.count(0));
        (0..998).for_each(|_| player.count(48));
        player.count(96);
        player.count(4800);
        let format = player.plan.steps[0].unwrap();
        let result = player.result(format);
        // Two of 2000 are a thousandth.
        assert_eq!(result.p999, 2000);
        assert_eq!(result.worst, 100_000);
        assert_eq!(result.mean, (998 * 1000 + 2000 + 100_000) / 2000);
    }
}
