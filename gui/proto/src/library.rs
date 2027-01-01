// SPDX-License-Identifier: MIT OR Apache-2.0
//! How the window of the app library asks the package service (ADR-0065): protocol 15 on the endpoint `packages`, which
//! the kernel gives the window (send) and the service (receive).
//!
//! | Op | Request | Answer |
//! |---|---|---|
//! | 1 `STATE` | | [`State`] |
//! | 2 `SHELF` | | `u64` a length, with a memory object to read: all apps there are, as text that `toren-shelf` reads. Empty if the service has none yet |
//! | 3 `INSTALLED` | | the same for the apps that are installed |
//! | 4 `LOOK` | `u8`: 1 to ask the server although it is not long since the last time, and the user's language (`sv`), which what is installed from then on is to be in | `u8` 1, or 0 if the service is busy |
//! | 5 `INSTALL` | an app's id | the same |
//! | 6 `REMOVE` | an app's id | the same |
//! | 7 `STOP` | | the same; 0 if there is nothing to stop |
//! | 8 `ICONS` | | as for `SHELF`: the apps' pictures, as `toren_shelf::icons` reads them |
//! | 9 `UPDATE` | | as for `INSTALL`: every installed app that has a newer version |
//!
//! The service does one thing at a time and goes on with it when the window closes. The pictures make way for everything else, and
//! what was chosen when Toren was installed for `INSTALL`, `REMOVE` and `UPDATE` ([`State::gives_way`]).
//! The window asks for the state now and
//! then. There is one window; the kernel lets no other program ask.

use libtoren::wire::{DecodeError, HEADER_SIZE, Packet, header};

pub const PROTOCOL: u16 = 15;
pub const VERSION: u16 = 2;
/// As long as a file's name can be.
pub const ID: usize = 255;
/// What comes before the id in a state.
const NUMBERS: usize = 4 + 4 + 4 + 1 + 4 + 8 + 8 + 1;
/// The longest message in either direction.
pub const MAX_ENCODED: usize = HEADER_SIZE + NUMBERS + ID;

const STATE: u32 = 1;
const SHELF: u32 = 2;
const INSTALLED: u32 = 3;
const LOOK: u32 = 4;
const INSTALL: u32 = 5;
const REMOVE: u32 = 6;
const STOP: u32 = 7;
const ICONS: u32 = 8;
const UPDATE: u32 = 9;

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Request<'a> {
    State,
    Shelf,
    Installed,
    Icons,
    Look { now: bool, language: &'a str },
    Install(&'a str),
    Remove(&'a str),
    Update,
    Stop,
}

/// What the service does.
#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
#[repr(u8)]
pub enum Work {
    #[default]
    Nothing = 0,
    /// Fetches the list of apps.
    Looks = 1,
    /// Fetches what the app runs on, which other apps can share.
    FetchesRuntime = 2,
    FetchesApp = 3,
    /// Before and after something is fetched.
    Installs = 4,
    Removes = 5,
    /// Removes what it fetched, after it was stopped or could not go on.
    CleansUp = 6,
    /// Fetches the apps' pictures. It does other things as if it did nothing.
    FetchesIcons = 7,
}

impl Work {
    const ALL: [Self; 8] = [
        Work::Nothing,
        Work::Looks,
        Work::FetchesRuntime,
        Work::FetchesApp,
        Work::Installs,
        Work::Removes,
        Work::CleansUp,
        Work::FetchesIcons,
    ];
}

#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub struct State<'a> {
    /// Changes when there is a new answer to `SHELF`. 0: there is none.
    pub shelf: u32,
    /// The same for `INSTALLED`.
    pub installed: u32,
    /// The same for `ICONS`.
    pub icons: u32,
    pub work: Work,
    /// Why the last thing failed, as `user/packages-exit.rs` has it. 0: it did not.
    pub trouble: u32,
    /// Bytes, of those that are fetched now.
    pub done: u64,
    pub of: u64,
    /// The service does it by itself, for what the user chose when Toren was installed. It makes way for what the user wants now,
    /// and goes on with it afterwards.
    pub gives_way: bool,
    /// The app that this is about. Empty for the list.
    pub id: &'a str,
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

fn text(bytes: &[u8]) -> Result<&str, DecodeError> {
    let text = core::str::from_utf8(bytes).map_err(|_| DecodeError::Value)?;
    match text.len() {
        0..=ID => Ok(text),
        _ => Err(DecodeError::Length),
    }
}

fn id(bytes: &[u8]) -> Result<&str, DecodeError> {
    let id = text(bytes)?;
    if id.is_empty() {
        return Err(DecodeError::Value);
    }
    Ok(id)
}

/// It becomes the name of a folder.
fn language(bytes: &[u8]) -> Result<&str, DecodeError> {
    let code = text(bytes)?;
    let is_code = matches!(code.len(), 2 | 3) && code.bytes().all(|b| b.is_ascii_lowercase());
    is_code.then_some(code).ok_or(DecodeError::Value)
}

fn flag(bytes: &[u8]) -> Result<bool, DecodeError> {
    match bytes {
        [0] => Ok(false),
        [1] => Ok(true),
        [_] => Err(DecodeError::Value),
        _ => Err(DecodeError::Length),
    }
}

impl<'a> Request<'a> {
    fn op(self) -> u32 {
        match self {
            Request::State => STATE,
            Request::Shelf => SHELF,
            Request::Installed => INSTALLED,
            Request::Icons => ICONS,
            Request::Look { .. } => LOOK,
            Request::Install(_) => INSTALL,
            Request::Remove(_) => REMOVE,
            Request::Update => UPDATE,
            Request::Stop => STOP,
        }
    }

    pub fn encode(self, out: &mut [u8]) -> Result<usize, DecodeError> {
        let payload = match self {
            Request::Look { now, language } => {
                let now = [u8::from(now)];
                return encode(LOOK, [&now, language.as_bytes()], out);
            }
            Request::Install(id) | Request::Remove(id) => id.as_bytes(),
            _ => &[],
        };
        encode(self.op(), [payload, &[]], out)
    }

    pub fn decode(bytes: &'a [u8]) -> Result<Self, DecodeError> {
        let (op, rest) = payload(bytes)?;
        let request = match op {
            LOOK => {
                let (now, rest) = rest.split_at_checked(1).ok_or(DecodeError::Length)?;
                let (now, language) = (flag(now)?, language(rest)?);
                return Ok(Request::Look { now, language });
            }
            INSTALL => return Ok(Request::Install(id(rest)?)),
            REMOVE => return Ok(Request::Remove(id(rest)?)),
            STATE => Request::State,
            SHELF => Request::Shelf,
            INSTALLED => Request::Installed,
            ICONS => Request::Icons,
            UPDATE => Request::Update,
            STOP => Request::Stop,
            _ => return Err(DecodeError::Operation),
        };
        if !rest.is_empty() {
            return Err(DecodeError::Length);
        }
        Ok(request)
    }

    /// The answer to `SHELF`, `INSTALLED` and `ICONS`: how long what is in the memory object is, or `None` without one.
    pub fn encode_text(self, len: Option<u64>, out: &mut [u8]) -> Result<usize, DecodeError> {
        let len = len.map(u64::to_le_bytes);
        let len = len.as_ref().map_or(&[][..], |len| len);
        encode(self.op(), [len, &[]], out)
    }

    pub fn decode_text(self, bytes: &[u8]) -> Result<Option<u64>, DecodeError> {
        let (op, rest) = payload(bytes)?;
        if op != self.op() {
            return Err(DecodeError::Operation);
        }
        if rest.is_empty() {
            return Ok(None);
        }
        let len = rest.try_into().map_err(|_| DecodeError::Length)?;
        Ok(Some(u64::from_le_bytes(len)))
    }

    /// The answer to what the service is to do: whether it does.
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

impl<'a> State<'a> {
    pub fn encode(&self, out: &mut [u8]) -> Result<usize, DecodeError> {
        let mut numbers = [0; NUMBERS];
        numbers[..4].copy_from_slice(&self.shelf.to_le_bytes());
        numbers[4..8].copy_from_slice(&self.installed.to_le_bytes());
        numbers[8..12].copy_from_slice(&self.icons.to_le_bytes());
        numbers[12] = self.work as u8;
        numbers[13..17].copy_from_slice(&self.trouble.to_le_bytes());
        numbers[17..25].copy_from_slice(&self.done.to_le_bytes());
        numbers[25..33].copy_from_slice(&self.of.to_le_bytes());
        numbers[33] = self.gives_way.into();
        encode(STATE, [&numbers, self.id.as_bytes()], out)
    }

    pub fn decode(bytes: &'a [u8]) -> Result<Self, DecodeError> {
        let (op, rest) = payload(bytes)?;
        if op != STATE {
            return Err(DecodeError::Operation);
        }
        let (shelf, rest) = rest.split_first_chunk().ok_or(DecodeError::Length)?;
        let (installed, rest) = rest.split_first_chunk().ok_or(DecodeError::Length)?;
        let (icons, rest) = rest.split_first_chunk().ok_or(DecodeError::Length)?;
        let ([work], rest) = rest.split_first_chunk().ok_or(DecodeError::Length)?;
        let (trouble, rest) = rest.split_first_chunk().ok_or(DecodeError::Length)?;
        let (done, rest) = rest.split_first_chunk().ok_or(DecodeError::Length)?;
        let (of, rest) = rest.split_first_chunk().ok_or(DecodeError::Length)?;
        let (gives_way, id) = rest.split_at_checked(1).ok_or(DecodeError::Length)?;
        let mut all = Work::ALL.into_iter();
        Ok(State {
            shelf: u32::from_le_bytes(*shelf),
            installed: u32::from_le_bytes(*installed),
            icons: u32::from_le_bytes(*icons),
            work: all
                .find(|known| *known as u8 == *work)
                .ok_or(DecodeError::Value)?,
            trouble: u32::from_le_bytes(*trouble),
            done: u64::from_le_bytes(*done),
            of: u64::from_le_bytes(*of),
            gives_way: flag(gives_way)?,
            id: text(id)?,
        })
    }
}

#[cfg(test)]
mod tests {
    extern crate std;

    use super::*;

    const APP: &str = "org.kde.kmines";

    #[test]
    fn requests_there_and_back() {
        let mut bytes = [0; MAX_ENCODED];
        let long = "a".repeat(ID);
        for request in [
            Request::State,
            Request::Shelf,
            Request::Installed,
            Request::Icons,
            Request::Look {
                now: false,
                language: "en",
            },
            Request::Look {
                now: true,
                language: "sv",
            },
            Request::Install(APP),
            Request::Remove(&long),
            Request::Update,
            Request::Stop,
        ] {
            let len = request.encode(&mut bytes).unwrap();
            assert_eq!(Request::decode(&bytes[..len]), Ok(request));
            assert!(Request::decode(&bytes[..len - 1]).is_err());
            let len = request.encode_yes(true, &mut bytes).unwrap();
            assert_eq!(request.decode_yes(&bytes[..len]), Ok(true));
            for text in [None, Some(1 << 40)] {
                let len = request.encode_text(text, &mut bytes).unwrap();
                assert_eq!(request.decode_text(&bytes[..len]), Ok(text));
            }
        }
        let look = |language| Request::Look {
            now: true,
            language,
        };
        for wrong in [
            Request::Install(""),
            Request::Remove(""),
            look(""),
            look(".."),
            look("a/b"),
        ] {
            let len = wrong.encode(&mut bytes).unwrap();
            assert_eq!(Request::decode(&bytes[..len]), Err(DecodeError::Value));
        }
        let len = encode(STATE, [&[1], &[]], &mut bytes).unwrap();
        assert_eq!(Request::decode(&bytes[..len]), Err(DecodeError::Length));
        assert_eq!(
            Request::Stop.decode_yes(&bytes[..len]),
            Err(DecodeError::Operation)
        );
    }

    #[test]
    fn a_state_there_and_back() {
        let mut bytes = [0; MAX_ENCODED];
        let long = "a".repeat(ID);
        for work in Work::ALL {
            for id in ["", APP, &long] {
                let state = State {
                    shelf: 1,
                    installed: 2,
                    icons: 6,
                    work,
                    trouble: 3 << 24,
                    done: 4,
                    of: 5 << 40,
                    gives_way: !id.is_empty(),
                    id,
                };
                let len = state.encode(&mut bytes).unwrap();
                assert_eq!(State::decode(&bytes[..len]), Ok(state));
            }
        }
        let len = State::default().encode(&mut bytes).unwrap();
        assert!(State::decode(&bytes[..len - 1]).is_err());
        bytes[HEADER_SIZE + 12] = 8;
        assert_eq!(State::decode(&bytes[..len]), Err(DecodeError::Value));
    }
}
