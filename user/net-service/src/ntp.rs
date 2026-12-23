// SPDX-License-Identifier: MIT OR Apache-2.0
//! The clock from the network (ADR-0056): simple NTP (RFC 4330 and RFC 5905 section 14), one
//! question to one server at a time.
//!
//! Plain NTP is not signed. Whoever can change the traffic on the way can give a wrong time;
//! others would have to guess a port and 64 random bits. What a wrong time can do is limited
//! here ([`JUMP_NS`]) and in the kernel, which takes no time before its own release.
#![forbid(unsafe_code)]

use crate::stack::{CLOCK, Outcome, Stack, seed};

/// Asked when the network names no time server of its own (DHCP option 42), or when none of
/// them answers. Open to everyone; see docs/NETWORK.md for why it is this one.
pub const SERVER: &[u8] = b"time.cloudflare.com";
pub const PORT: u16 = 123;
pub const PACKET: usize = 48;
/// Time servers taken from DHCP.
pub const SERVERS: usize = 3;

const SECOND: u64 = 1_000_000_000;
/// Between two settings of the clock: this and up to half as much again.
const EVERY_NS: u64 = 4 * 3600 * SECOND;
/// After a round in which no server answered: twice as long each time, up to the longest.
const RETRY_NS: u64 = 16 * SECOND;
const RETRY_MAX_NS: u64 = 3600 * SECOND;
/// To the next server in a round.
const NEXT_NS: u64 = SECOND;
/// A server that asks to be left alone ("kiss of death") is, for this long.
const BARRED_NS: u64 = 24 * 3600 * SECOND;
/// Once the clock is set, a second answer must confirm a change larger than this.
const JUMP_NS: u64 = 10 * SECOND;
/// How well the two must agree.
const AGREE_NS: u64 = SECOND;
const CONFIRM_NS: u64 = 5 * SECOND;

/// From NTP's 1900 to 1970, in seconds.
const TO_1970: u64 = 2_208_988_800;
/// 2026-01-01. NTP's seconds start over in 2036: a time before this one is after that.
const THIS_YEAR: u64 = 1_767_225_600;

/// What a server said. `Time`: nanoseconds since 1970 when the answer came.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Answer {
    Time(u64),
    /// It has no good time itself.
    Unfit,
    /// It wants no more questions.
    Refused,
}

/// The question. The time in it is random (RFC 9769 and most clients do the same): it tells
/// the server nothing, and only an answer to this question has it.
pub fn question(nonce: [u8; 8]) -> [u8; PACKET] {
    let mut packet = [0; PACKET];
    packet[0] = 4 << 3 | 3; // version 4, client
    packet[40..].copy_from_slice(&nonce);
    packet
}

/// Seconds and a 32-bit fraction, as nanoseconds since 1970.
fn unix_ns(stamp: [u8; 8]) -> u64 {
    let stamp = u64::from_be_bytes(stamp);
    let (seconds, fraction) = (stamp >> 32, stamp & 0xffff_ffff);
    let seconds = match seconds.checked_sub(TO_1970) {
        Some(seconds) if seconds >= THIS_YEAR => seconds,
        _ => seconds + (1 << 32) - TO_1970,
    };
    seconds * SECOND + ((fraction * SECOND) >> 32)
}

/// Reads the answer to a question with this nonce that took `round_trip` nanoseconds. `None`:
/// it is not one, so go on waiting.
pub fn answer(bytes: &[u8], nonce: [u8; 8], round_trip: u64) -> Option<Answer> {
    let packet: &[u8; PACKET] = bytes.first_chunk()?;
    let four = |at: usize| u32::from_be_bytes([0, 1, 2, 3].map(|i| packet[at + i]));
    let stamp = |at: usize| core::array::from_fn(|i| packet[at + i]);
    let (leap, version, mode) = (packet[0] >> 6, packet[0] >> 3 & 7, packet[0] & 7);
    if stamp(24) != nonce || mode != 4 || !(3..=4).contains(&version) {
        return None;
    }
    let stratum = packet[1];
    if stratum == 0 {
        return Some(Answer::Refused);
    }
    // Half the way to the best clock plus the error it admits, at most 1.5 s (RFC 5905's
    // MAXDIST); both in units of 2^-16 s.
    let distance = u64::from(four(4)) / 2 + u64::from(four(8));
    if leap == 3 || stratum > 15 || distance > 3 << 15 || stamp(40) == [0; 8] {
        return Some(Answer::Unfit);
    }
    let (arrived, left) = (unix_ns(stamp(32)), unix_ns(stamp(40)));
    let travel = round_trip.saturating_sub(left.saturating_sub(arrived));
    Some(Answer::Time(left.saturating_add(travel / 2)))
}

/// The clock is to show `unix_ns` at `at` nanoseconds since boot.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct Set {
    pub unix_ns: u64,
    pub at: u64,
}

impl Set {
    fn when(&self, now: u64) -> u64 {
        self.unix_ns + now.saturating_sub(self.at)
    }
    fn differs(&self, other: &Set, by: u64) -> bool {
        self.when(self.at.max(other.at))
            .abs_diff(other.when(self.at.max(other.at)))
            > by
    }
}

/// Why a round gave no time, for the log.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Trouble {
    /// The question could not be sent: no random bytes, or no usable address.
    NotSent,
    /// The name lookup of [`SERVER`] failed or got no answer.
    NoName,
    NoAnswer,
    Unfit,
    Refused,
}

impl Trouble {
    #[cfg_attr(test, allow(dead_code))] // `server.rs` writes the line.
    pub fn text(self) -> &'static str {
        match self {
            Self::NotSent => "the question could not be sent",
            Self::NoName => "the name lookup of time.cloudflare.com failed",
            Self::NoAnswer => "no answer from the time server",
            Self::Unfit => "the time server has no good time itself",
            Self::Refused => "the time server wants no more questions",
        }
    }
}

/// Random bytes; `false`: there are none.
pub type Random<'r> = &'r mut dyn FnMut(&mut [u8; 16]) -> bool;

/// Asks, again and again, when the machine is online.
#[derive(Default)]
pub struct Clock {
    /// When to ask. `None`: the machine is offline, or a question is out.
    ask_at: Option<u64>,
    online: bool,
    /// Which server: those of the network, then [`SERVER`].
    source: usize,
    rounds_failed: u32,
    barred: [u64; SERVERS + 1],
    set: Option<Set>,
    /// A large change that waits for a second answer.
    unconfirmed: Option<Set>,
    looking_up: bool,
    /// Why the last round failed, and whether the log has it.
    trouble: Option<(Trouble, bool)>,
}

impl Clock {
    /// Starts the next question when it is time. Call it after every [`Stack::poll`].
    pub fn poll(&mut self, stack: &mut Stack, now: u64, random: Random<'_>) {
        if stack.online() != self.online {
            self.online = !self.online;
            // Another network, perhaps with other servers.
            self.source = 0;
            self.rounds_failed = 0;
            self.barred = Default::default();
            self.ask_at = self.online.then_some(now);
        }
        if self.ask_at.is_none_or(|at| now < at) {
            return;
        }
        self.ask_at = None;
        self.looking_up = false;
        let started = match stack.time_servers().get(self.source) {
            _ if now < self.barred[self.source] => Err(Trouble::Refused),
            Some(&server) => ask(stack, server, now, random),
            None => {
                self.looking_up = true;
                look_up(stack, now, random)
            }
        };
        if let Err(trouble) = started {
            self.failed(trouble, stack, now, random);
        }
    }

    /// Why no server gave the time, once for each new reason.
    pub fn trouble(&mut self) -> Option<Trouble> {
        match &mut self.trouble {
            Some((trouble, said @ false)) => {
                *said = true;
                Some(*trouble)
            }
            _ => None,
        }
    }

    /// When to call [`Clock::poll`] again.
    pub fn next_poll(&self) -> Option<u64> {
        self.ask_at
    }

    /// Takes the result of a request in the slot [`CLOCK`]. Returns what to set the clock to.
    pub fn finished(
        &mut self,
        stack: &mut Stack,
        result: Result<Outcome, u32>,
        now: u64,
        random: Random<'_>,
    ) -> Option<Set> {
        match result {
            Ok(Outcome::Addresses(list, count)) => {
                let mut bytes = [0; 16];
                let pick = if random(&mut bytes) { bytes[0] } else { 0 };
                let server = list[..count].get(usize::from(pick) % count.max(1));
                self.looking_up = false;
                let asked = server.map_or(Err(Trouble::NoName), |&server| {
                    ask(stack, server, now, random)
                });
                if let Err(trouble) = asked {
                    self.failed(trouble, stack, now, random);
                }
                None
            }
            Ok(Outcome::Time(Answer::Time(unix_ns))) => {
                self.answered(Set { unix_ns, at: now }, now, random)
            }
            Ok(Outcome::Time(Answer::Refused)) => {
                self.barred[self.source] = now + BARRED_NS;
                self.failed(Trouble::Refused, stack, now, random);
                None
            }
            Ok(Outcome::Time(Answer::Unfit)) => {
                self.failed(Trouble::Unfit, stack, now, random);
                None
            }
            _ => {
                let trouble = match self.looking_up {
                    true => Trouble::NoName,
                    false => Trouble::NoAnswer,
                };
                self.failed(trouble, stack, now, random);
                None
            }
        }
    }

    fn answered(&mut self, new: Set, now: u64, random: Random<'_>) -> Option<Set> {
        let jump = self.set.is_some_and(|old| old.differs(&new, JUMP_NS));
        let confirmed = |first: Set| !first.differs(&new, AGREE_NS);
        if jump && !self.unconfirmed.is_some_and(confirmed) {
            self.unconfirmed = Some(new);
            self.ask_at = Some(now + CONFIRM_NS);
            return None;
        }
        self.unconfirmed = None;
        self.trouble = None;
        self.set = Some(new);
        self.source = 0;
        self.rounds_failed = 0;
        self.ask_at = Some(now + with_chance(EVERY_NS, random));
        Some(new)
    }

    /// On to the next server, or a new round later.
    fn failed(&mut self, trouble: Trouble, stack: &Stack, now: u64, random: Random<'_>) {
        self.source += 1;
        let wait = if self.source <= stack.time_servers().len() {
            NEXT_NS
        } else {
            self.source = 0;
            // Offline is no trouble with the clock, and has its own line in the log.
            if stack.online() && self.trouble.is_none_or(|(old, _)| old != trouble) {
                self.trouble = Some((trouble, false));
            }
            let wait = RETRY_NS << self.rounds_failed.min(8);
            self.rounds_failed = self.rounds_failed.saturating_add(1);
            with_chance(wait.min(RETRY_MAX_NS), random)
        };
        self.ask_at = Some(now + wait);
    }
}

fn ask(stack: &mut Stack, server: [u8; 4], now: u64, random: Random<'_>) -> Result<usize, Trouble> {
    let mut bytes = [0; 16];
    if !random(&mut bytes) {
        return Err(Trouble::NotSent);
    }
    stack
        .ask_time(server, bytes, now)
        .map_err(|_| Trouble::NotSent)
}

fn look_up(stack: &mut Stack, now: u64, random: Random<'_>) -> Result<usize, Trouble> {
    let seed = seed(random).ok_or(Trouble::NotSent)?;
    stack
        .resolve_time_server(SERVER, seed, now)
        .map_err(|_| Trouble::NoName)
}

/// Up to half as long again, so that machines that started together do not ask together.
fn with_chance(wait: u64, random: Random<'_>) -> u64 {
    let mut bytes = [0; 16];
    random(&mut bytes);
    wait + (wait >> 17) * u64::from(u16::from_le_bytes([bytes[0], bytes[1]]))
}

const _: () = assert!(CLOCK >= crate::stack::REQUESTS);
