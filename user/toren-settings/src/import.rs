// SPDX-License-Identifier: MIT OR Apache-2.0
//! Protocol 8: ask the import worker (`user/theme-importer`) to save a picked
//! theme file, list the saved themes, or put a theme or a scale on trial (ADR-0043). Only an
//! import carries a capability, the read-only file. Answers are fixed codes
//! and theme IDs, never file text.
use crate::{MAX_THEMES, Theme, ThemeId, Value, display_bytes, display_value, reader::Rejection};
use libtoren::{
    Deadline, Endpoint, Error, Handle, Message,
    wire::{HEADER_SIZE, Packet, header},
};

const PROTOCOL: u16 = 8;
const VERSION: u16 = 1;
const IMPORT: u32 = 1;
const LIST: u32 = 2;
const TRY: u32 = 3;
const DISPLAY: u32 = 4;
const ID: usize = 32;
/// Room for every request and reply; the longest is a full list.
pub const MESSAGE_BYTES: usize = HEADER_SIZE + 1 + MAX_THEMES * ID;
/// The worker always answers within this time once it has the request.
pub const LIMIT_NS: u64 = 16_000_000_000;

/// Every saved theme, at most [`MAX_THEMES`].
pub type Installed = [Option<ThemeId>; MAX_THEMES];

/// A theme to show. Bundled names are reserved, so a name means one of them.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Look {
    Bundled(Theme),
    Saved(ThemeId),
}

impl Look {
    pub fn name(&self) -> &str {
        match self {
            Self::Bundled(theme) => theme.name(),
            Self::Saved(id) => id.name(),
        }
    }

    fn new(name: &str) -> Option<Self> {
        Theme::ALL
            .into_iter()
            .find(|theme| theme.name() == name)
            .map(Self::Bundled)
            .or_else(|| ThemeId::new(name).map(Self::Saved))
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Request {
    /// With the file as the one capability.
    Import,
    List,
    Try(Look),
    /// Show the desktop at this scale or resolution.
    Display(Value),
}

impl Request {
    /// What the worker received, its capability aside.
    pub fn decode(bytes: &[u8]) -> Option<Self> {
        let (op, payload) = packet(bytes)?;
        match (op, payload) {
            (IMPORT, []) => Some(Self::Import),
            (LIST, []) => Some(Self::List),
            (TRY, name) => Look::new(core::str::from_utf8(name).ok()?).map(Self::Try),
            (DISPLAY, raw) => display_value(raw).map(Self::Display),
            _ => None,
        }
    }

    fn write(&self, buf: &mut [u8; MESSAGE_BYTES]) -> Result<usize, Error> {
        match self {
            Self::Import => finish(buf, IMPORT, &[]),
            Self::List => finish(buf, LIST, &[]),
            Self::Try(look) => finish(buf, TRY, look.name().as_bytes()),
            Self::Display(value) => finish(buf, DISPLAY, &display_bytes(*value)),
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Outcome {
    /// Stored as a new theme. The look on screen has not changed.
    Saved(ThemeId),
    /// A theme with this ID is installed already; nothing was replaced.
    Exists(ThemeId),
    /// No room for another theme ([`MAX_THEMES`]).
    Full,
    /// The file is not an acceptable theme.
    Rejected(Rejection),
    /// The file could not be read: gone, access removed, or not a file.
    Unreadable,
    /// The reader or the settings service failed. Says nothing about the file.
    Failed,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[repr(u8)]
pub enum Trial {
    /// On screen now, for `TRIAL_NS`. The desktop asks whether to keep it.
    Shown = 0,
    /// The theme is no longer saved.
    Missing = 1,
    /// The saved file does not pass the checks any more.
    Unusable = 2,
    Failed = 3,
}

/// The worker's answer to each request.
// One at a time and never stored: no heap here to box the list in.
#[allow(clippy::large_enum_variant)]
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Answer {
    Import(Outcome),
    /// `None`: the settings service did not answer.
    List(Option<Installed>),
    Try(Trial),
    /// Whether it is on screen now. The desktop asks whether to keep it, unless it is the saved one.
    Display(bool),
}

impl Answer {
    /// The answer that says the request failed, and nothing more.
    pub fn failed(request: Request) -> Self {
        match request {
            Request::Import => Self::Import(Outcome::Failed),
            Request::List => Self::List(None),
            Request::Try(_) => Self::Try(Trial::Failed),
            Request::Display(_) => Self::Display(false),
        }
    }

    fn write(&self, buf: &mut [u8; MESSAGE_BYTES]) -> Result<usize, Error> {
        match self {
            Self::Import(outcome) => {
                let (code, reason, id) = match outcome {
                    Outcome::Saved(id) => (0, 0, id.name()),
                    Outcome::Exists(id) => (1, 0, id.name()),
                    Outcome::Full => (2, 0, ""),
                    Outcome::Rejected(reason) => (3, *reason as u8, ""),
                    Outcome::Unreadable => (4, 0, ""),
                    Outcome::Failed => (5, 0, ""),
                };
                let mut payload = [0; 2 + ID];
                payload[..2].copy_from_slice(&[code, reason]);
                payload[2..2 + id.len()].copy_from_slice(id.as_bytes());
                finish(buf, IMPORT, &payload[..2 + id.len()])
            }
            Self::List(None) => finish(buf, LIST, &[1]),
            Self::List(Some(installed)) => {
                let mut payload = [0; 1 + MAX_THEMES * ID];
                let mut end = 1;
                for id in installed.iter().flatten() {
                    let name = id.name().as_bytes();
                    payload[end..end + name.len()].copy_from_slice(name);
                    end += ID;
                }
                finish(buf, LIST, &payload[..end])
            }
            Self::Try(trial) => finish(buf, TRY, &[*trial as u8]),
            Self::Display(shown) => finish(buf, DISPLAY, &[u8::from(!shown)]),
        }
    }

    fn decode(bytes: &[u8]) -> Option<Self> {
        let (op, payload) = packet(bytes)?;
        let (&code, rest) = payload.split_first()?;
        Some(match op {
            IMPORT => {
                let (&reason, id) = rest.split_first()?;
                let theme = || ThemeId::new(core::str::from_utf8(id).ok()?);
                Self::Import(match (code, reason) {
                    (0, 0) => Outcome::Saved(theme()?),
                    (1, 0) => Outcome::Exists(theme()?),
                    _ if !id.is_empty() => return None,
                    (2, 0) => Outcome::Full,
                    (3, reason) => Outcome::Rejected(Rejection::from_exit(reason.into())?),
                    (4, 0) => Outcome::Unreadable,
                    (5, 0) => Outcome::Failed,
                    _ => return None,
                })
            }
            LIST if code == 0 => {
                let (names, []) = rest.as_chunks::<ID>() else {
                    return None;
                };
                let mut installed = [None; MAX_THEMES];
                if names.len() > MAX_THEMES {
                    return None;
                }
                for (slot, name) in installed.iter_mut().zip(names) {
                    let end = name.iter().rposition(|&b| b != 0).map_or(0, |at| at + 1);
                    *slot = Some(ThemeId::new(core::str::from_utf8(&name[..end]).ok()?)?);
                }
                Self::List(Some(installed))
            }
            LIST => (code == 1 && rest.is_empty()).then_some(Self::List(None))?,
            TRY if rest.is_empty() => Self::Try(
                [Trial::Shown, Trial::Missing, Trial::Unusable, Trial::Failed]
                    .into_iter()
                    .find(|trial| *trial as u8 == code)?,
            ),
            DISPLAY if rest.is_empty() && code <= 1 => Self::Display(code == 0),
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

/// A sender to the import worker (`theme-import`).
#[derive(Clone, Copy)]
pub struct Importer(pub Endpoint);

impl Importer {
    /// Save the theme in `file`, a read-only capability the user picked. This
    /// moves `file` away and blocks for up to [`LIMIT_NS`], longer if another
    /// request is running: call it off the main loop, like the others.
    pub fn import(self, file: Handle, deadline: Deadline) -> Result<Outcome, Error> {
        match self.call(Request::Import, Some(file), deadline)? {
            Answer::Import(outcome) => Ok(outcome),
            _ => Err(Error::InvalidArgument),
        }
    }

    /// The saved themes, or `None` if the settings service did not answer.
    pub fn installed(self, deadline: Deadline) -> Result<Option<Installed>, Error> {
        match self.call(Request::List, None, deadline)? {
            Answer::List(installed) => Ok(installed),
            _ => Err(Error::InvalidArgument),
        }
    }

    /// Show `look` for a moment. Only the user's answer on the desktop's own
    /// panel keeps it.
    pub fn try_look(self, look: Look, deadline: Deadline) -> Result<Trial, Error> {
        match self.call(Request::Try(look), None, deadline)? {
            Answer::Try(trial) => Ok(trial),
            _ => Err(Error::InvalidArgument),
        }
    }

    /// Show the desktop at this scale or resolution for a moment, as [`Self::try_look`]. Returns
    /// whether it does.
    pub fn try_display(self, value: Value, deadline: Deadline) -> Result<bool, Error> {
        match self.call(Request::Display(value), None, deadline)? {
            Answer::Display(shown) => Ok(shown),
            _ => Err(Error::InvalidArgument),
        }
    }

    fn call(
        self,
        request: Request,
        file: Option<Handle>,
        deadline: Deadline,
    ) -> Result<Answer, Error> {
        let mut buf = [0; MESSAGE_BYTES];
        let len = request.write(&mut buf)?;
        let mut message = Message::new(&mut buf)?;
        message.set_len(len)?;
        if let Some(file) = file {
            message.push_cap(file)?;
        }
        self.0.call(&mut message, deadline)?;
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

    fn id(name: &str) -> ThemeId {
        ThemeId::new(name).unwrap()
    }

    #[test]
    fn answers_survive_the_wire_and_nothing_else_does() {
        let mut some = [None; MAX_THEMES];
        some[0] = Some(id("mine"));
        some[1] = Some(id(&"x".repeat(32)));
        let mut answers: Vec<_> = [
            Outcome::Saved(id("my-theme")),
            Outcome::Exists(id(&"x".repeat(32))),
            Outcome::Full,
            Outcome::Unreadable,
            Outcome::Failed,
        ]
        .map(Answer::Import)
        .into();
        answers.extend(
            (2..=7).map(|n| Answer::Import(Outcome::Rejected(Rejection::from_exit(n).unwrap()))),
        );
        answers.extend([
            Answer::List(None),
            Answer::List(Some([None; MAX_THEMES])),
            Answer::List(Some(some)),
            Answer::List(Some([Some(id(&"x".repeat(32))); MAX_THEMES])),
        ]);
        answers.extend(
            [Trial::Shown, Trial::Missing, Trial::Unusable, Trial::Failed].map(Answer::Try),
        );
        answers.extend([true, false].map(Answer::Display));
        for answer in answers {
            let mut buf = [0xaa; MESSAGE_BYTES];
            let len = answer.write(&mut buf).unwrap();
            assert_eq!(Answer::decode(&buf[..len]), Some(answer));
            assert_eq!(Request::decode(&buf[..len]), None);
            for short in 0..len {
                assert_eq!(Answer::decode(&buf[..short]), None, "{answer:?} {short}");
            }
            // Another protocol, version, operation, flag or an unknown code.
            for at in [4, 6, 8, 12, HEADER_SIZE] {
                let mut bad = buf;
                bad[at] ^= 0x40;
                assert_eq!(Answer::decode(&bad[..len]), None, "{answer:?} {at}");
            }
        }
        // An ID with a path in it.
        for (answer, at) in [
            (Answer::Import(Outcome::Saved(id("mine"))), HEADER_SIZE + 2),
            (Answer::List(Some(some)), HEADER_SIZE + 1),
        ] {
            let mut buf = [0; MESSAGE_BYTES];
            let len = answer.write(&mut buf).unwrap();
            buf[at] = b'/';
            assert_eq!(Answer::decode(&buf[..len]), None);
        }
    }

    #[test]
    fn requests_are_exact() {
        for request in [
            Request::Import,
            Request::List,
            Request::Try(Look::Bundled(Theme::HighContrast)),
            Request::Try(Look::Saved(id("mine"))),
            Request::Display(Value::Scale(crate::Scale::AUTO)),
            Request::Display(Value::Resolution(crate::Resolution::percent(50).unwrap())),
        ] {
            let mut buf = [0; MESSAGE_BYTES];
            let len = request.write(&mut buf).unwrap();
            assert_eq!(Request::decode(&buf[..len]), Some(request));
            assert_eq!(Request::decode(&buf[..len - 1]), None);
            assert_eq!(Request::decode(&buf[..len + 1]), None);
            for at in [4, 6, 8, 12] {
                let mut bad = buf;
                bad[at] ^= 0x40;
                assert_eq!(Request::decode(&bad[..len]), None);
            }
        }
        for name in ["", "../x", "Day", &"x".repeat(33)] {
            let mut buf = [0; MESSAGE_BYTES];
            let len = finish(&mut buf, TRY, name.as_bytes()).unwrap();
            assert_eq!(Request::decode(&buf[..len]), None, "{name}");
        }
        let mut buf = [0; MESSAGE_BYTES];
        let len = finish(&mut buf, DISPLAY, &[10, 0, 0, 0, 126, 0, 0, 0]).unwrap();
        assert_eq!(Request::decode(&buf[..len]), None);
        assert_eq!(Request::decode(&[]), None);
    }
}
