// SPDX-License-Identifier: MIT OR Apache-2.0
//! How the desktop and the app Settings ask the service that fetches driver packages (ADR-0071, section 3): protocol 21 on the
//! endpoint `drivers`, which the kernel gives them (send) and the service (receive).
//!
//! | Op | Request | Answer |
//! |---|---|---|
//! | 1 `STATE` | | [`State`] |
//! | 2 `FETCH` | `u8`: 1 to fetch drivers, 0 not to. It is kept | `u8` 1, or 0 if it could not be kept |
//! | 3 `AGAIN` | | the same: 1 if the service tries again now what has failed, or what it waits with |
//! | 4 `NEWS` | | nothing, and not before the service will soon fetch a driver and nobody has said whether it may. It waits for the desktop to ask, so that the user is told first |
//!
//! Only computers with a device that needs such a package have the service.

use libtoren::wire::{DecodeError, HEADER_SIZE, Packet, header};

pub const PROTOCOL: u16 = 21;
pub const VERSION: u16 = 1;
/// As long as the name of a package can be.
pub const NAME: usize = 64;
/// What comes before the name in a state.
const NUMBERS: usize = 1 + 1 + 1 + 4 + 8 + 8;
/// The longest message in either direction.
pub const MAX_ENCODED: usize = HEADER_SIZE + NUMBERS + NAME;

const STATE: u32 = 1;
const FETCH: u32 = 2;
const AGAIN: u32 = 3;
const NEWS: u32 = 4;

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Request {
    State,
    Fetch(bool),
    Again,
    News,
}

/// Whether the service may fetch drivers.
#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
#[repr(u8)]
pub enum Allowed {
    /// The service has not read it yet, or cannot.
    #[default]
    Unknown = 0,
    /// Nobody was asked. It does, and says so first.
    Unasked = 1,
    Yes = 2,
    No = 3,
}

/// What kind of device the driver is for.
#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
#[repr(u8)]
pub enum Kind {
    #[default]
    Other = 0,
    Graphics = 1,
    Sound = 2,
    Network = 3,
}

#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
#[repr(u8)]
pub enum Work {
    /// It is about to begin, or begins again in a while: then [`State::trouble`] says why.
    #[default]
    Waits = 0,
    /// The driver is not on the disk, and may not be fetched.
    Off = 1,
    Fetches = 2,
    Starts = 3,
    Runs = 4,
    /// It has ended too often, or [`State::trouble`] says why it is not started. Only `AGAIN` starts it again while the computer is on.
    Failed = 5,
}

/// Why the service waits, with a detail in the lower 24 bits.
pub mod why {
    /// The network or the server, with a code from `toren_net::why` or the network protocol.
    pub const SERVER: u32 = 1 << 24;
    /// The file service, with its error number.
    pub const DISK: u32 = 2 << 24;
    /// What came is not what the system lists.
    pub const CONTENT: u32 = 3 << 24;
    /// With how many MB are missing.
    pub const NO_SPACE: u32 = 4 << 24;
    pub const NO_MEMORY: u32 = 5 << 24;
    /// With [`Work::Failed`](super::Work): the computer stopped the last time that the driver was started.
    pub const STOPPED: u32 = 6 << 24;
    /// The same: the computer cannot lend the device to the driver. `hwinfo` says why.
    pub const DEVICE: u32 = 7 << 24;
    /// There is no network, or not yet.
    pub const OFFLINE: u32 = 8 << 24;
    pub const KIND: u32 = 0xff << 24;
}

#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub struct State<'a> {
    pub allowed: Allowed,
    pub kind: Kind,
    pub work: Work,
    /// One of [`why`], or 0.
    pub trouble: u32,
    /// Bytes, of those that are fetched now.
    pub done: u64,
    pub of: u64,
    /// The package that this is about.
    pub name: &'a str,
}

/// The one of `all` that has this number.
fn one<T: Copy>(all: &[T], number: impl Fn(T) -> u8, byte: u8) -> Result<T, DecodeError> {
    let found = all.iter().copied().find(|one| number(*one) == byte);
    found.ok_or(DecodeError::Value)
}

fn payload(bytes: &[u8]) -> Result<(u32, &[u8]), DecodeError> {
    let packet = Packet::decode(bytes)?;
    if packet.protocol != PROTOCOL {
        return Err(DecodeError::Protocol);
    }
    if packet.version != VERSION {
        return Err(DecodeError::Version);
    }
    if packet.flags != 0 {
        return Err(DecodeError::Flags);
    }
    Ok((packet.op, packet.payload))
}

fn encode(op: u32, parts: [&[u8]; 2], out: &mut [u8]) -> Result<usize, DecodeError> {
    let [first, second] = parts;
    let len = header(out, PROTOCOL, VERSION, op, 0, first.len() + second.len())?;
    let (one, two) = out[HEADER_SIZE..len].split_at_mut(first.len());
    one.copy_from_slice(first);
    two.copy_from_slice(second);
    Ok(len)
}

fn flag(bytes: &[u8]) -> Result<bool, DecodeError> {
    match bytes {
        [0] => Ok(false),
        [1] => Ok(true),
        [_] => Err(DecodeError::Value),
        _ => Err(DecodeError::Length),
    }
}

impl Request {
    fn op(self) -> u32 {
        match self {
            Request::State => STATE,
            Request::Fetch(_) => FETCH,
            Request::Again => AGAIN,
            Request::News => NEWS,
        }
    }

    pub fn encode(self, out: &mut [u8]) -> Result<usize, DecodeError> {
        match self {
            Request::Fetch(on) => encode(FETCH, [&[u8::from(on)], &[]], out),
            _ => encode(self.op(), [&[], &[]], out),
        }
    }

    pub fn decode(bytes: &[u8]) -> Result<Self, DecodeError> {
        let (op, rest) = payload(bytes)?;
        let request = match op {
            FETCH => return flag(rest).map(Request::Fetch),
            STATE => Request::State,
            AGAIN => Request::Again,
            NEWS => Request::News,
            _ => return Err(DecodeError::Operation),
        };
        if !rest.is_empty() {
            return Err(DecodeError::Length);
        }
        Ok(request)
    }

    /// The answer to `FETCH` and `AGAIN`.
    pub fn encode_yes(self, yes: bool, out: &mut [u8]) -> Result<usize, DecodeError> {
        encode(self.op(), [&[u8::from(yes)], &[]], out)
    }

    pub fn decode_yes(self, bytes: &[u8]) -> Result<bool, DecodeError> {
        let (op, rest) = payload(bytes)?;
        if op != self.op() {
            return Err(DecodeError::Operation);
        }
        flag(rest)
    }
}

/// Whether `bytes` answers `NEWS`. The question itself is the same.
pub fn is_news(bytes: &[u8]) -> bool {
    Request::decode(bytes) == Ok(Request::News)
}

impl<'a> State<'a> {
    pub fn encode(&self, out: &mut [u8]) -> Result<usize, DecodeError> {
        if self.name.len() > NAME {
            return Err(DecodeError::Length);
        }
        let mut numbers = [0; NUMBERS];
        numbers[0] = self.allowed as u8;
        numbers[1] = self.kind as u8;
        numbers[2] = self.work as u8;
        numbers[3..7].copy_from_slice(&self.trouble.to_le_bytes());
        numbers[7..15].copy_from_slice(&self.done.to_le_bytes());
        numbers[15..23].copy_from_slice(&self.of.to_le_bytes());
        encode(STATE, [&numbers, self.name.as_bytes()], out)
    }

    pub fn decode(bytes: &'a [u8]) -> Result<Self, DecodeError> {
        let (op, rest) = payload(bytes)?;
        if op != STATE {
            return Err(DecodeError::Operation);
        }
        let ([allowed, kind, work], rest) = rest.split_first_chunk().ok_or(DecodeError::Length)?;
        let (trouble, rest) = rest.split_first_chunk().ok_or(DecodeError::Length)?;
        let (done, rest) = rest.split_first_chunk().ok_or(DecodeError::Length)?;
        let (of, name) = rest.split_first_chunk().ok_or(DecodeError::Length)?;
        if name.len() > NAME {
            return Err(DecodeError::Length);
        }
        use Allowed::{No, Unasked, Unknown, Yes};
        let kinds = [Kind::Other, Kind::Graphics, Kind::Sound, Kind::Network];
        let works = [
            Work::Waits,
            Work::Off,
            Work::Fetches,
            Work::Starts,
            Work::Runs,
            Work::Failed,
        ];
        Ok(State {
            allowed: one(&[Unknown, Unasked, Yes, No], |one| one as u8, *allowed)?,
            kind: one(&kinds, |one| one as u8, *kind)?,
            work: one(&works, |one| one as u8, *work)?,
            trouble: u32::from_le_bytes(*trouble),
            done: u64::from_le_bytes(*done),
            of: u64::from_le_bytes(*of),
            name: core::str::from_utf8(name).map_err(|_| DecodeError::Value)?,
        })
    }
}

#[cfg(test)]
mod tests {
    extern crate std;

    use super::*;

    #[test]
    fn requests_there_and_back() {
        let mut bytes = [0; MAX_ENCODED];
        for request in [
            Request::State,
            Request::Fetch(true),
            Request::Fetch(false),
            Request::Again,
            Request::News,
        ] {
            let len = request.encode(&mut bytes).unwrap();
            assert_eq!(Request::decode(&bytes[..len]), Ok(request));
            assert_eq!(is_news(&bytes[..len]), request == Request::News);
            assert!(Request::decode(&bytes[..len - 1]).is_err());
            let len = request.encode_yes(true, &mut bytes).unwrap();
            assert_eq!(request.decode_yes(&bytes[..len]), Ok(true));
        }
        assert!(Request::State.decode_yes(&bytes).is_err());
        let len = encode(FETCH, [&[2], &[]], &mut bytes).unwrap();
        assert_eq!(Request::decode(&bytes[..len]), Err(DecodeError::Value));
        let len = encode(STATE, [&[1], &[]], &mut bytes).unwrap();
        assert_eq!(Request::decode(&bytes[..len]), Err(DecodeError::Length));
    }

    #[test]
    fn a_state_there_and_back() {
        let mut bytes = [0; MAX_ENCODED];
        let long = "a".repeat(NAME);
        for (allowed, kind, work) in [
            (Allowed::Unknown, Kind::Other, Work::Waits),
            (Allowed::Unasked, Kind::Graphics, Work::Fetches),
            (Allowed::Yes, Kind::Sound, Work::Starts),
            (Allowed::Yes, Kind::Network, Work::Runs),
            (Allowed::No, Kind::Graphics, Work::Off),
            (Allowed::Yes, Kind::Graphics, Work::Failed),
        ] {
            let state = State {
                allowed,
                kind,
                work,
                trouble: why::NO_SPACE | 12,
                done: 4,
                of: 5 << 40,
                name: &long,
            };
            let len = state.encode(&mut bytes).unwrap();
            assert_eq!(State::decode(&bytes[..len]), Ok(state));
        }
        let longer = "a".repeat(NAME + 1);
        let state = State {
            name: &longer,
            ..State::default()
        };
        assert!(state.encode(&mut bytes).is_err());
        let len = State::default().encode(&mut bytes).unwrap();
        assert_eq!(State::decode(&bytes[..len]), Ok(State::default()));
        assert!(State::decode(&bytes[..len - 1]).is_err());
        for place in 0..3 {
            bytes[HEADER_SIZE + place] = 6;
            assert_eq!(State::decode(&bytes[..len]), Err(DecodeError::Value));
            bytes[HEADER_SIZE + place] = 0;
        }
    }
}
