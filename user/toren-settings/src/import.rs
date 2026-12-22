// SPDX-License-Identifier: MIT OR Apache-2.0
//! Protocol 8: ask the import worker (`user/theme-importer`) to save a picked
//! theme file (ADR-0043). One operation with one capability, the read-only
//! file. The answer is a fixed code and the theme's ID, never file text.
use crate::{ThemeId, reader::Rejection};
use libtoren::{
    Deadline, Endpoint, Error, Handle, Message,
    wire::{HEADER_SIZE, Packet, header},
};

const PROTOCOL: u16 = 8;
const VERSION: u16 = 1;
const IMPORT: u32 = 1;
const ID: usize = 32;
/// Header, outcome, rejection, ID with zeros after it.
pub const REPLY_BYTES: usize = HEADER_SIZE + 2 + ID;
/// The worker always answers within this time once it has the request.
pub const LIMIT_NS: u64 = 16_000_000_000;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Outcome {
    /// Stored as a new theme. The look on screen has not changed.
    Saved(ThemeId),
    /// A theme with this ID is installed already; nothing was replaced.
    Exists(ThemeId),
    /// No room for another theme (`MAX_THEMES`).
    Full,
    /// The file is not an acceptable theme.
    Rejected(Rejection),
    /// The file could not be read: gone, access removed, or not a file.
    Unreadable,
    /// The reader or the settings service failed. Says nothing about the file.
    Failed,
}

impl Outcome {
    fn write(self, buf: &mut [u8; REPLY_BYTES]) -> Result<usize, Error> {
        let (code, reason, id) = match self {
            Self::Saved(id) => (0, 0, Some(id)),
            Self::Exists(id) => (1, 0, Some(id)),
            Self::Full => (2, 0, None),
            Self::Rejected(reason) => (3, reason as u8, None),
            Self::Unreadable => (4, 0, None),
            Self::Failed => (5, 0, None),
        };
        let len = header(buf, PROTOCOL, VERSION, IMPORT, 0, 2 + ID)
            .map_err(|_| Error::InvalidArgument)?;
        let payload = &mut buf[HEADER_SIZE..];
        payload.fill(0);
        payload[0] = code;
        payload[1] = reason;
        if let Some(id) = id {
            payload[2..2 + id.name().len()].copy_from_slice(id.name().as_bytes());
        }
        Ok(len)
    }

    fn decode(bytes: &[u8]) -> Option<Self> {
        let payload = packet(bytes)?;
        let (&[code, reason], id) = payload.split_first_chunk()?;
        if id.len() != ID {
            return None;
        }
        let end = id.iter().rposition(|&b| b != 0).map_or(0, |at| at + 1);
        let id = &id[..end];
        let theme = || ThemeId::new(core::str::from_utf8(id).ok()?);
        match (code, reason) {
            (0, 0) => Some(Self::Saved(theme()?)),
            (1, 0) => Some(Self::Exists(theme()?)),
            _ if !id.is_empty() => None,
            (2, 0) => Some(Self::Full),
            (3, reason) => Rejection::from_exit(reason.into()).map(Self::Rejected),
            (4, 0) => Some(Self::Unreadable),
            (5, 0) => Some(Self::Failed),
            _ => None,
        }
    }

    /// The worker's answer.
    pub fn message(self, buf: &mut [u8; REPLY_BYTES]) -> Result<Message<'_>, Error> {
        let len = self.write(buf)?;
        let mut message = Message::new(buf)?;
        message.set_len(len)?;
        Ok(message)
    }
}

fn packet(bytes: &[u8]) -> Option<&[u8]> {
    let packet = Packet::decode(bytes).ok()?;
    (packet.protocol == PROTOCOL
        && packet.version == VERSION
        && packet.op == IMPORT
        && packet.flags == 0)
        .then_some(packet.payload)
}

/// Whether the worker received a well-formed request (its capability aside).
pub fn is_request(bytes: &[u8]) -> bool {
    packet(bytes).is_some_and(<[u8]>::is_empty)
}

/// A sender to the import worker (`theme-import`).
#[derive(Clone, Copy)]
pub struct Importer(pub Endpoint);

impl Importer {
    /// Save the theme in `file`, a read-only capability the user picked. This
    /// moves `file` away and blocks for up to [`LIMIT_NS`], longer if another
    /// import is running: call it off the main loop.
    pub fn import(self, file: Handle, deadline: Deadline) -> Result<Outcome, Error> {
        let mut buf = [0; REPLY_BYTES];
        let len = header(&mut buf, PROTOCOL, VERSION, IMPORT, 0, 0)
            .map_err(|_| Error::InvalidArgument)?;
        let mut message = Message::new(&mut buf)?;
        message.set_len(len)?;
        message.push_cap(file)?;
        self.0.call(&mut message, deadline)?;
        if message.caps().next().is_some() {
            for handle in message.caps() {
                let _ = handle.close();
            }
            return Err(Error::InvalidArgument);
        }
        Outcome::decode(message.bytes()).ok_or(Error::InvalidArgument)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn outcomes_survive_the_wire_and_nothing_else_does() {
        let id = ThemeId::new("my-theme").unwrap();
        let fixed = [
            Outcome::Saved(id),
            Outcome::Exists(ThemeId::new(&"x".repeat(32)).unwrap()),
            Outcome::Full,
            Outcome::Unreadable,
            Outcome::Failed,
        ];
        let rejected = (2..=7).map(|n| Outcome::Rejected(Rejection::from_exit(n).unwrap()));
        for outcome in fixed.into_iter().chain(rejected) {
            let mut buf = [0xaa; REPLY_BYTES];
            assert_eq!(outcome.write(&mut buf), Ok(REPLY_BYTES));
            assert_eq!(Outcome::decode(&buf), Some(outcome));
            assert!(!is_request(&buf));
            for len in 0..REPLY_BYTES {
                assert_eq!(Outcome::decode(&buf[..len]), None);
            }
            // Another protocol, version, operation, flag or an unknown code.
            for at in [4, 6, 8, 12, HEADER_SIZE] {
                let mut bad = buf;
                bad[at] ^= 0x40;
                assert_eq!(Outcome::decode(&bad), None, "{outcome:?} {at}");
            }
            // An ID with a path in it, or an ID where none belongs.
            let mut bad = buf;
            bad[HEADER_SIZE + 2] = b'/';
            assert_eq!(Outcome::decode(&bad), None);
        }
    }

    #[test]
    fn a_request_is_an_empty_import() {
        let mut buf = [0; REPLY_BYTES];
        let len = header(&mut buf, PROTOCOL, VERSION, IMPORT, 0, 0).unwrap();
        assert!(is_request(&buf[..len]));
        assert!(!is_request(&buf[..len + 1]));
        assert!(!is_request(&[]));
        for at in [4, 6, 8, 12] {
            let mut bad = buf;
            bad[at] ^= 0x40;
            assert!(!is_request(&bad[..len]));
        }
    }
}
