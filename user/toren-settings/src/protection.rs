// SPDX-License-Identifier: MIT OR Apache-2.0
//! The protections that a user may trade for speed, or for a network card (ADR-0028 section 8). They are kept
//! in `toren/boot.conf`, for the kernel's next start, and also apply at once.
//!
//! The settings service saves a change that makes the protection stronger at once. One that makes it weaker waits
//! until the user allows it behind Ctrl+Alt+Del, so no program can turn a protection off.
use crate::{BUFFER, Key, NetworkCards, Status, Value, Values, header, packet, read_value, word};
use libtoren::{Deadline, Endpoint, Error, Message};

/// What two threads of one core may run at the same time.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Threads {
    /// There is nowhere to keep it, as for [`NetworkCards::Unknown`]. Nobody can choose this.
    Unknown,
    /// One thread of each core works, and the others rest.
    One,
    /// Never two different programs.
    Apart,
    /// A virtual machine, or a program that locked itself in as browsers do for web pages, never beside anything
    /// else. With at most two cores that holds for virtual machines only. Toren's own choice.
    Guard,
    /// Anything.
    Shared,
}

/// Whether the processor forgets what it learnt about branches when it goes from one program to another.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Barrier {
    /// As [`Threads::Unknown`].
    Unknown,
    On,
    Off,
}

/// Whose guesses the kernel is kept from following (Spectre v2), on a processor that needs it done at each entry (ADR-0076).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Branches {
    /// As [`Threads::Unknown`].
    Unknown,
    /// Every program's.
    All,
    /// Those of Linux and Windows programs, and virtual machines. Toren's own choice.
    Guard,
    /// Nobody's.
    Off,
}

/// The protections, in the order the user sees them.
pub const KEYS: [Key; 4] = [
    Key::SecurityThreads,
    Key::SecurityBarrier,
    Key::SecurityBranches,
    Key::NetworkCards,
];

/// How long a question stands, as the one of Files (`SYSTEM_ASK_SECONDS`).
pub const ASK_NS: u64 = 120_000_000_000;

/// Higher protects more. `None`: not a protection, or unknown.
fn strength(value: Value) -> Option<u8> {
    Some(match value {
        Value::Threads(Threads::One) => 3,
        Value::Threads(Threads::Apart) => 2,
        Value::Threads(Threads::Guard) => 1,
        Value::Threads(Threads::Shared) => 0,
        Value::Branches(Branches::All) => 2,
        Value::Branches(Branches::Guard) => 1,
        Value::Branches(Branches::Off) => 0,
        Value::Barrier(Barrier::On) | Value::NetworkCards(NetworkCards::Shielded) => 1,
        Value::Barrier(Barrier::Off) | Value::NetworkCards(NetworkCards::All) => 0,
        _ => return None,
    })
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Change {
    pub from: Value,
    pub to: Value,
}

impl Change {
    fn new(from: Value, to: Value) -> Option<Self> {
        let known = strength(from).is_some() && strength(to).is_some();
        (known && from.key() == to.key() && from != to).then_some(Self { from, to })
    }

    pub fn lowers(self) -> bool {
        strength(self.to) < strength(self.from)
    }
}

/// At most one change of each protection, in the order of [`KEYS`].
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Changes([Option<Change>; KEYS.len()]);

impl Changes {
    pub const NONE: Self = Self([None; KEYS.len()]);

    /// From the saved values to the wanted ones. What is so already is left out.
    pub fn between(saved: &Values, wanted: &[Value]) -> Result<Self, Status> {
        let mut changes = Self::default();
        for (at, &to) in wanted.iter().enumerate() {
            let twice = wanted[..at].iter().any(|other| other.key() == to.key());
            if twice || strength(to).is_none() {
                return Err(Status::Malformed);
            }
            let from = saved[to.key() as usize];
            // Nowhere to keep it.
            strength(from).ok_or(Status::Storage)?;
            if let Some(change) = Change::new(from, to) {
                changes.put(change);
            }
        }
        Ok(changes)
    }

    fn put(&mut self, change: Change) {
        if let Some(at) = KEYS.iter().position(|key| *key == change.to.key()) {
            self.0[at] = Some(change);
        }
    }

    pub fn iter(&self) -> impl Iterator<Item = Change> + '_ {
        self.0.iter().flatten().copied()
    }

    pub fn is_empty(&self) -> bool {
        self.iter().next().is_none()
    }

    /// Whether the user has to allow them.
    pub fn lower(&self) -> bool {
        self.iter().any(Change::lowers)
    }

    /// `u32` key, `u32` old value, `u32` new value for each.
    pub(crate) fn write(&self, out: &mut [u8]) -> usize {
        let mut at = 0;
        for Change { from, to } in self.iter() {
            for part in [to.key() as u32, from.raw(), to.raw()] {
                out[at..at + 4].copy_from_slice(&part.to_le_bytes());
                at += 4;
            }
        }
        at
    }

    pub(crate) fn read(mut input: &[u8]) -> Option<Self> {
        let mut changes = Self::default();
        let mut last = None;
        while !input.is_empty() {
            let key = Key::decode(word(&mut input)?)?;
            let at = KEYS.iter().position(|known| *known == key)?;
            if last.is_some_and(|last| at <= last) {
                return None;
            }
            last = Some(at);
            let from = read_value(key, &mut input)?;
            let to = read_value(key, &mut input)?;
            changes.0[at] = Some(Change::new(from, to)?);
        }
        Some(changes)
    }
}

const ASKED: u32 = 21;

/// The answer to [`crate::Request::Asked`]: the changes that wait for the user, or none.
pub fn write_asked(changes: &Changes, buf: &mut [u8; BUFFER]) -> Result<usize, Error> {
    let len = changes.write(&mut buf[16..]);
    header(buf, ASKED, len)
}

/// The compositor's end of `settings-desktop`, for the view behind Ctrl+Alt+Del.
pub fn asked(settings: Endpoint, deadline: Deadline) -> Result<Changes, Error> {
    let mut bytes = [0; BUFFER];
    let len = crate::Request::Asked.write(&mut bytes)?;
    let mut message = Message::new(&mut bytes)?;
    message.set_len(len)?;
    settings.call(&mut message, deadline)?;
    if message.caps().next().is_some() {
        for handle in message.caps() {
            let _ = handle.close();
        }
        return Err(Error::InvalidArgument);
    }
    let packet = packet(message.bytes())?;
    (packet.op == ASKED)
        .then(|| Changes::read(packet.payload))
        .flatten()
        .ok_or(Error::InvalidArgument)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{Authority, Request, defaults};

    const GUARD: Value = Value::Threads(Threads::Guard);
    const SHARED: Value = Value::Threads(Threads::Shared);
    const ON: Value = Value::Barrier(Barrier::On);
    const OFF: Value = Value::Barrier(Barrier::Off);
    const FOREIGN: Value = Value::Branches(Branches::Guard);
    const OPEN: Value = Value::Branches(Branches::Off);
    const ALL: Value = Value::NetworkCards(NetworkCards::All);
    const SHIELDED: Value = Value::NetworkCards(NetworkCards::Shielded);

    fn saved(values: [Value; 4]) -> Values {
        let mut out = defaults();
        for value in values {
            out[value.key() as usize] = value;
        }
        out
    }

    #[test]
    fn only_less_protection_needs_the_user() {
        let threads = [
            Threads::One,
            Threads::Apart,
            Threads::Guard,
            Threads::Shared,
        ];
        for (a, from) in threads.into_iter().enumerate() {
            for (b, to) in threads.into_iter().enumerate() {
                let from = saved([Value::Threads(from), ON, FOREIGN, ALL]);
                let changes = Changes::between(&from, &[Value::Threads(to)]).unwrap();
                assert_eq!(changes.is_empty(), a == b);
                assert_eq!(changes.lower(), b > a);
            }
        }
        let now = saved([GUARD, ON, FOREIGN, SHIELDED]);
        for (to, lower) in [
            (OFF, true),
            (OPEN, true),
            (ALL, true),
            (ON, false),
            (Value::Branches(Branches::All), false),
            (SHIELDED, false),
        ] {
            assert_eq!(Changes::between(&now, &[to]).unwrap().lower(), lower);
        }
        // One weaker choice is enough, also among stronger ones.
        let now = saved([SHARED, ON, FOREIGN, ALL]);
        let changes = Changes::between(&now, &[SHIELDED, GUARD, OFF]).unwrap();
        assert!(changes.lower());
        assert!(
            changes
                .iter()
                .map(|change| change.to)
                .eq([GUARD, OFF, SHIELDED])
        );
    }

    #[test]
    fn what_cannot_be_kept_or_is_no_protection_is_refused() {
        let unknown = defaults();
        for key in KEYS {
            assert_eq!(strength(unknown[key as usize]), None);
        }
        assert_eq!(Changes::between(&unknown, &[OFF]), Err(Status::Storage));
        let now = saved([GUARD, ON, FOREIGN, ALL]);
        for wrong in [
            &[Value::Threads(Threads::Unknown)][..],
            &[OFF, ON],
            &[OFF, Value::SoundMuted(true)],
        ] {
            assert_eq!(Changes::between(&now, wrong), Err(Status::Malformed));
        }
    }

    #[test]
    fn a_question_survives_the_wire_and_only_the_desktop_answers_it() {
        let now = saved([GUARD, ON, FOREIGN, SHIELDED]);
        for wanted in [&[][..], &[OFF], &[SHARED, OFF, OPEN, ALL]] {
            let changes = Changes::between(&now, wanted).unwrap();
            let mut buf = [0; BUFFER];
            let len = write_asked(&changes, &mut buf).unwrap();
            assert_eq!(Changes::read(&buf[16..len]), Some(changes));
            for request in [Request::Asked, Request::Allow(changes)] {
                let len = request.write(&mut buf).unwrap();
                assert_eq!(Request::decode(&buf[..len]), Ok(request));
                assert!(request.authorize(Authority::Desktop).is_ok());
                for other in [Authority::General, Authority::Read, Authority::Import] {
                    assert!(request.authorize(other).is_err());
                }
            }
        }
        // Twice, no change, unknown, and another setting.
        let on = Key::SecurityBarrier as u32;
        for bad in [
            &[on, 1, 2, on, 1, 2][..],
            &[on, 1, 1],
            &[on, 0, 1],
            &[Key::SoundMuted as u32, 0, 1],
            &[on, 1],
        ] {
            let mut bytes = [0; 24];
            for (out, part) in bytes.as_chunks_mut::<4>().0.iter_mut().zip(bad) {
                out.copy_from_slice(&part.to_le_bytes());
            }
            assert_eq!(Changes::read(&bytes[..bad.len() * 4]), None);
        }
    }
}
