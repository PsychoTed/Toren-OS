// SPDX-License-Identifier: MIT OR Apache-2.0
//! Protocol 12: ask the log worker (`user/shell`, without a console) about the hardware log and to
//! save the logs on a USB stick (ADR-0046), and to save the settings of the clock (ADR-0057), the
//! language, the keyboard layout and the look for updates (ADR-0058). It asks for other protections likewise, and says what the kernel
//! says about them. No answer ever has a line of a log in it.
use crate::{
    Barrier, Branches, HardwareClock, Key, Keymap, Language, NetworkCards, Threads, Value, Zone,
};
use libtoren::{
    Deadline, Endpoint, Error, Message,
    wire::{HEADER_SIZE, Packet, header},
};

const PROTOCOL: u16 = 12;
const VERSION: u16 = 1;
const STATE: u32 = 1;
const TURN: u32 = 2;
const SAVE: u32 = 3;
const ZONE: u32 = 4;
const HARDWARE_CLOCK: u32 = 5;
const LANGUAGE: u32 = 6;
const KEYMAP: u32 = 7;
const PROTECTION: u32 = 8;
const SECURITY: u32 = 9;
const UPDATES: u32 = 10;
/// The longest file name.
const NAME: usize = 160;
/// Room for every request and reply.
pub const MESSAGE_BYTES: usize = HEADER_SIZE + 1 + NAME;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Request {
    /// Whether the hardware log is on.
    State,
    /// Turn it on or off, now and after each start.
    Turn(bool),
    /// Save all the logs as a new file on the USB stick with a partition named `TOREN-LOGS`. USB
    /// mice and keyboards are away meanwhile.
    Save,
    /// Save the user's time zone.
    Zone(Zone),
    /// Save whether the computer's own clock shows local time.
    HardwareClock(HardwareClock),
    /// Save the language of the texts.
    Language(Language),
    /// Save the keyboard layout.
    Keymap(Keymap),
    /// Save the protections. `Unknown` leaves one as it is. Less protection waits for the
    /// user behind Ctrl+Alt+Del.
    Protection(Threads, Barrier, Branches, NetworkCards),
    /// What the kernel says about its protections.
    Security,
    /// Save whether Toren looks for updates by itself (ADR-0058 section 8).
    Updates(bool),
}

impl Request {
    pub fn decode(bytes: &[u8]) -> Option<Self> {
        match packet(bytes)? {
            (STATE, []) => Some(Self::State),
            (TURN, [on @ (0 | 1)]) => Some(Self::Turn(*on == 1)),
            (SAVE, []) => Some(Self::Save),
            (ZONE, [low, high]) => Some(Self::Zone(Zone::from_raw(u16::from_le_bytes([
                *low, *high,
            ]))?)),
            (HARDWARE_CLOCK, [0]) => Some(Self::HardwareClock(HardwareClock::Utc)),
            (HARDWARE_CLOCK, [1]) => Some(Self::HardwareClock(HardwareClock::Local)),
            (LANGUAGE, [raw]) => match Key::Language.value((*raw).into())? {
                Value::Language(language) => Some(Self::Language(language)),
                _ => None,
            },
            (KEYMAP, [raw]) => match Key::Keymap.value((*raw).into())? {
                Value::Keymap(keymap) => Some(Self::Keymap(keymap)),
                _ => None,
            },
            (PROTECTION, [threads, barrier, branches, cards]) => {
                let value = |key: Key, raw: &u8| key.value((*raw).into());
                match (
                    value(Key::SecurityThreads, threads)?,
                    value(Key::SecurityBarrier, barrier)?,
                    value(Key::SecurityBranches, branches)?,
                    value(Key::NetworkCards, cards)?,
                ) {
                    (
                        Value::Threads(threads),
                        Value::Barrier(barrier),
                        Value::Branches(branches),
                        Value::NetworkCards(cards),
                    ) => Some(Self::Protection(threads, barrier, branches, cards)),
                    _ => None,
                }
            }
            (SECURITY, []) => Some(Self::Security),
            (UPDATES, [on @ (0 | 1)]) => Some(Self::Updates(*on == 1)),
            _ => None,
        }
    }

    fn write(self, buf: &mut [u8; MESSAGE_BYTES]) -> Result<usize, Error> {
        match self {
            Self::State => finish(buf, STATE, &[]),
            Self::Turn(on) => finish(buf, TURN, &[on.into()]),
            Self::Save => finish(buf, SAVE, &[]),
            Self::Zone(zone) => finish(buf, ZONE, &zone.raw().to_le_bytes()),
            Self::HardwareClock(clock) => finish(buf, HARDWARE_CLOCK, &[clock as u8]),
            Self::Language(language) => finish(buf, LANGUAGE, &[language as u8]),
            Self::Keymap(keymap) => finish(buf, KEYMAP, &[keymap as u8]),
            Self::Protection(threads, barrier, branches, cards) => finish(
                buf,
                PROTECTION,
                &[threads as u8, barrier as u8, branches as u8, cards as u8],
            ),
            Self::Security => finish(buf, SECURITY, &[]),
            Self::Updates(on) => finish(buf, UPDATES, &[on.into()]),
        }
    }
}

/// Why there is no file. The numbers are `launch`'s (docs/ABI.md, "Launcher").
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[repr(u8)]
pub enum Trouble {
    Other = 0,
    /// No stick has a partition with the name.
    NoPartition = 1,
    TwoPartitions = 2,
    /// A stick, but it does not work.
    Unusable = 3,
    NoAnswer = 4,
    /// The logs are being saved already.
    Busy = 5,
    /// This boot entry leaves USB alone.
    UsbOff = 6,
}

impl Trouble {
    pub const ALL: [Self; 7] = [
        Self::Other,
        Self::NoPartition,
        Self::TwoPartitions,
        Self::Unusable,
        Self::NoAnswer,
        Self::Busy,
        Self::UsbOff,
    ];

    /// A number that a newer kernel gives is one the user can only be told less about.
    pub fn from_number(number: u8) -> Self {
        Self::ALL
            .into_iter()
            .find(|trouble| *trouble as u8 == number)
            .unwrap_or(Self::Other)
    }
}

/// The name of a saved file: letters, digits, `.` and `-`.
#[derive(Clone, Copy, PartialEq, Eq)]
pub struct Name([u8; NAME], usize);

impl Name {
    pub fn new(name: &[u8]) -> Option<Self> {
        let plain = |b: &u8| b.is_ascii_alphanumeric() || matches!(b, b'.' | b'-');
        if name.is_empty() || name.len() > NAME || !name.iter().all(plain) {
            return None;
        }
        let mut out = [0; NAME];
        out[..name.len()].copy_from_slice(name);
        Some(Self(out, name.len()))
    }

    pub fn as_str(&self) -> &str {
        core::str::from_utf8(&self.0[..self.1]).unwrap_or("")
    }
}

impl core::fmt::Debug for Name {
    fn fmt(&self, f: &mut core::fmt::Formatter<'_>) -> core::fmt::Result {
        self.as_str().fmt(f)
    }
}

// One at a time and never stored: no heap here to box the name in.
#[allow(clippy::large_enum_variant)]
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Answer {
    /// `None`: the kernel did not say.
    State(Option<bool>),
    Turned {
        /// The log was turned on or off as asked.
        done: bool,
        /// The choice is saved too, for the next start.
        kept: bool,
    },
    Save(Result<Name, Trouble>),
    /// Whether a setting of the clock, the language, the keyboard or the updates was saved.
    Setting(bool),
    Protection(Protected),
    /// `sys_info`'s bits (docs/ABI.md, `SECURITY`); `None`: the kernel did not say.
    Security(Option<u32>),
}

/// What became of a wish for other protections.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[repr(u8)]
pub enum Protected {
    No = 0,
    Saved = 1,
    /// It is less protection, and waits for the user.
    Asks = 2,
}

impl Answer {
    fn write(&self, buf: &mut [u8; MESSAGE_BYTES]) -> Result<usize, Error> {
        match self {
            Self::Setting(saved) => finish(buf, ZONE, &[(*saved).into()]),
            Self::Protection(what) => finish(buf, PROTECTION, &[*what as u8]),
            Self::Security(None) => finish(buf, SECURITY, &[]),
            Self::Security(Some(bits)) => finish(buf, SECURITY, &bits.to_le_bytes()),
            Self::State(on) => finish(buf, STATE, &[on.map_or(2, u8::from)]),
            Self::Turned { done, kept } => finish(buf, TURN, &[u8::from(*done), u8::from(*kept)]),
            Self::Save(Err(why)) => finish(buf, SAVE, &[1, *why as u8]),
            Self::Save(Ok(name)) => {
                let mut payload = [0; 1 + NAME];
                payload[1..].copy_from_slice(&name.0);
                finish(buf, SAVE, &payload[..1 + name.1])
            }
        }
    }

    fn decode(bytes: &[u8]) -> Option<Self> {
        Some(match packet(bytes)? {
            (STATE, [on @ (0 | 1)]) => Self::State(Some(*on == 1)),
            (STATE, [2]) => Self::State(None),
            (TURN, [done @ (0 | 1), kept @ (0 | 1)]) => Self::Turned {
                done: *done == 1,
                kept: *kept == 1,
            },
            (ZONE, [saved @ (0 | 1)]) => Self::Setting(*saved == 1),
            (PROTECTION, [0]) => Self::Protection(Protected::No),
            (PROTECTION, [1]) => Self::Protection(Protected::Saved),
            (PROTECTION, [2]) => Self::Protection(Protected::Asks),
            (SECURITY, []) => Self::Security(None),
            (SECURITY, bits) => Self::Security(Some(u32::from_le_bytes(bits.try_into().ok()?))),
            (SAVE, [0, name @ ..]) => Self::Save(Ok(Name::new(name)?)),
            (SAVE, [1, why]) => Self::Save(Err(Trouble::from_number(*why))),
            _ => return None,
        })
    }

    /// The worker's reply.
    pub fn message<'a>(&self, buf: &'a mut [u8; MESSAGE_BYTES]) -> Result<Message<'a>, Error> {
        let len = self.write(buf)?;
        let mut message = Message::new(buf)?;
        message.set_len(len)?;
        Ok(message)
    }
}

fn finish(buf: &mut [u8; MESSAGE_BYTES], op: u32, payload: &[u8]) -> Result<usize, Error> {
    buf[HEADER_SIZE..HEADER_SIZE + payload.len()].copy_from_slice(payload);
    header(buf, PROTOCOL, VERSION, op, 0, payload.len()).map_err(|_| Error::InvalidArgument)
}

fn packet(bytes: &[u8]) -> Option<(u32, &[u8])> {
    let packet = Packet::decode(bytes).ok()?;
    (packet.protocol == PROTOCOL && packet.version == VERSION && packet.flags == 0)
        .then_some((packet.op, packet.payload))
}

/// A sender to the log worker (`logs`).
#[derive(Clone, Copy)]
pub struct Logs(pub Endpoint);

impl Logs {
    /// Blocks until the worker is done, which for a slow stick can take minutes: call it off the
    /// main loop. If the worker ends meanwhile the call fails.
    pub fn ask(self, request: Request) -> Result<Answer, Error> {
        let mut buf = [0; MESSAGE_BYTES];
        let len = request.write(&mut buf)?;
        let mut message = Message::new(&mut buf)?;
        message.set_len(len)?;
        self.0.call(&mut message, Deadline::Never)?;
        if message.caps().next().is_some() {
            for handle in message.caps() {
                let _ = handle.close();
            }
            return Err(Error::InvalidArgument);
        }
        Answer::decode(message.bytes()).ok_or(Error::InvalidArgument)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    extern crate std;
    use std::vec::Vec;

    #[test]
    fn messages_survive_the_wire_and_nothing_else_does() {
        let mut answers: Vec<_> = Trouble::ALL.map(|why| Answer::Save(Err(why))).into();
        for name in ["x-20261223-120000.txt", &"a".repeat(NAME)] {
            answers.push(Answer::Save(Ok(Name::new(name.as_bytes()).unwrap())));
        }
        for on in [false, true] {
            answers.push(Answer::State(Some(on)));
            answers.push(Answer::Setting(on));
            answers.extend([false, true].map(|kept| Answer::Turned { done: on, kept }));
        }
        answers.push(Answer::State(None));
        answers.push(Answer::Security(None));
        answers.push(Answer::Security(Some(0x8000_0001)));
        answers.extend([Protected::No, Protected::Saved, Protected::Asks].map(Answer::Protection));
        let mut buf = [0; MESSAGE_BYTES];
        for answer in answers {
            let len = answer.write(&mut buf).unwrap();
            assert_eq!(Answer::decode(&buf[..len]), Some(answer));
            assert_eq!(Answer::decode(&buf[..len - 1]), None);
        }
        for request in [
            Request::State,
            Request::Turn(false),
            Request::Turn(true),
            Request::Save,
            Request::Zone(Zone::from_name("Europe/Stockholm").unwrap()),
            Request::HardwareClock(HardwareClock::Utc),
            Request::HardwareClock(HardwareClock::Local),
            Request::Language(Language::Swedish),
            Request::Keymap(Keymap::Us),
            Request::Protection(
                Threads::Shared,
                Barrier::Off,
                Branches::Guard,
                NetworkCards::Shielded,
            ),
            Request::Protection(
                Threads::Unknown,
                Barrier::Unknown,
                Branches::Unknown,
                NetworkCards::All,
            ),
            Request::Security,
            Request::Updates(false),
            Request::Updates(true),
        ] {
            let len = request.write(&mut buf).unwrap();
            assert_eq!(Request::decode(&buf[..len]), Some(request));
            assert_eq!(Request::decode(&buf[..len - 1]), None);
            // Another protocol, version, operation or flag.
            for at in [4, 6, 8, 12] {
                let mut bad = buf;
                bad[at] ^= 0x40;
                assert_eq!(Request::decode(&bad[..len]), None);
            }
        }
        let len = finish(&mut buf, TURN, &[2]).unwrap();
        assert_eq!(Request::decode(&buf[..len]), None);
        assert_eq!(Request::decode(&[]), None);
        let len = finish(&mut buf, ZONE, &Zone::COUNT.to_le_bytes()).unwrap();
        assert_eq!(Request::decode(&buf[..len]), None);
        for op in [LANGUAGE, KEYMAP] {
            let len = finish(&mut buf, op, &[3]).unwrap();
            assert_eq!(Request::decode(&buf[..len]), None);
        }
    }

    #[test]
    fn a_file_name_is_only_a_name() {
        for bad in [
            "",
            "a/b",
            "a\\b",
            "a b",
            "\x1b[2J",
            "å",
            &"a".repeat(NAME + 1),
        ] {
            assert_eq!(Name::new(bad.as_bytes()), None, "{bad:?}");
        }
        assert_eq!(Trouble::from_number(200), Trouble::Other);
    }
}
