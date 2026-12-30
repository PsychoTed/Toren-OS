// SPDX-License-Identifier: MIT OR Apache-2.0
//! How the window server for Linux programs asks the compositor for windows (ADR-0055): protocol 13 on the
//! endpoint `windows`, which the kernel gives the compositor (receive) and the shell of a terminal window
//! (send). A window that it gets is an ordinary connection of its own ([`crate::PROTOCOL`]).
//!
//! A shell asks with `START` before a command that the user typed. The endpoint that it gets is the command's
//! own way to ask for windows, and only through it can the command's first window get the focus.
//!
//! | Op | Request | Answer |
//! |---|---|---|
//! | 1 `SCREEN` | empty | `u64` width and height in pixels (32 bits each), `u64` the scale in percent |
//! | 2 `OPEN` | empty | empty, with the window's endpoint (send and grant), or without if there is no room |
//! | 3 `START` | `u64` when the shell read the Enter that ended the line, on the monotonic clock | empty, with an endpoint for `SCREEN` and `OPEN` (send, transferable), or without |
//! | 4 `ENDED` | empty | empty |
//! | 5 `REFUSED` | empty | empty |
//! | 6 `HOME` | empty | empty |
//!
//! `ENDED` is for the installed app that the endpoint belongs to: its first program has ended. The desktop takes back the files
//! that the user picked for it. An app can say so itself, and then only loses them early.
//!
//! `REFUSED` is for that app too: it runs, and did not take the last file that the user wanted to open with it.
//!
//! `HOME` is for that app too: it tries to reach the home network, and the user has not said yet whether it may. The desktop asks,
//! once for each time that the app was started.
//!
//! The answer has the request's op.

use libtoren::wire::{DecodeError, HEADER_SIZE, Packet, header};

pub const PROTOCOL: u16 = 13;
pub const VERSION: u16 = 3;
/// The longest message in either direction.
pub const MAX_ENCODED: usize = HEADER_SIZE + 16;

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Request {
    Screen,
    Open,
    Start {
        /// When the shell read the Enter.
        read: u64,
    },
    Ended,
    Refused,
    Home,
}

const SCREEN: u32 = 1;
const OPEN: u32 = 2;
const START: u32 = 3;
const ENDED: u32 = 4;
const REFUSED: u32 = 5;
const HOME: u32 = 6;

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct Screen {
    pub width: u32,
    pub height: u32,
    /// In percent.
    pub scale: u16,
}

fn packet(bytes: &[u8], op: impl Fn(u32) -> bool) -> Result<Packet<'_>, DecodeError> {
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
    if !op(packet.op) {
        return Err(DecodeError::Operation);
    }
    Ok(packet)
}

impl Request {
    pub fn encode(self, out: &mut [u8]) -> Result<usize, DecodeError> {
        let Request::Start { read } = self else {
            return self.encode_answer(out);
        };
        let len = header(out, PROTOCOL, VERSION, START, 0, 8)?;
        out[HEADER_SIZE..len].copy_from_slice(&read.to_le_bytes());
        Ok(len)
    }

    /// The answer to all but [`Request::Screen`]: the endpoint, if there is one, is the message's capability.
    pub fn encode_answer(self, out: &mut [u8]) -> Result<usize, DecodeError> {
        let op = match self {
            Request::Screen => SCREEN,
            Request::Open => OPEN,
            Request::Start { .. } => START,
            Request::Ended => ENDED,
            Request::Refused => REFUSED,
            Request::Home => HOME,
        };
        header(out, PROTOCOL, VERSION, op, 0, 0)
    }

    pub fn decode(bytes: &[u8]) -> Result<Request, DecodeError> {
        let packet = packet(bytes, |_| true)?;
        if packet.op == START {
            let [read] = crate::decode_words(packet.payload)?;
            return Ok(Request::Start { read });
        }
        if !packet.payload.is_empty() {
            return Err(DecodeError::Length);
        }
        match packet.op {
            SCREEN => Ok(Request::Screen),
            OPEN => Ok(Request::Open),
            ENDED => Ok(Request::Ended),
            REFUSED => Ok(Request::Refused),
            HOME => Ok(Request::Home),
            _ => Err(DecodeError::Operation),
        }
    }
}

impl Screen {
    pub fn encode(self, out: &mut [u8]) -> Result<usize, DecodeError> {
        let len = header(out, PROTOCOL, VERSION, SCREEN, 0, 16)?;
        let size = crate::pair(self.width, self.height).to_le_bytes();
        let scale = u64::from(self.scale).to_le_bytes();
        out[HEADER_SIZE..len].copy_from_slice([size, scale].as_flattened());
        Ok(len)
    }

    pub fn decode(bytes: &[u8]) -> Result<Screen, DecodeError> {
        let packet = packet(bytes, |op| op == SCREEN)?;
        let [size, scale] = crate::decode_words(packet.payload)?;
        let (width, height) = crate::split(size);
        let scale = u16::try_from(scale).map_err(|_| DecodeError::Value)?;
        if width == 0 || height == 0 || !crate::valid_scale(scale) {
            return Err(DecodeError::Value);
        }
        Ok(Screen {
            width,
            height,
            scale,
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn there_and_back() {
        let mut bytes = [0; MAX_ENCODED];
        let start = Request::Start { read: u64::MAX - 1 };
        for request in [
            Request::Screen,
            Request::Open,
            start,
            Request::Ended,
            Request::Refused,
            Request::Home,
        ] {
            let len = request.encode(&mut bytes).unwrap();
            assert_eq!(Request::decode(&bytes[..len]), Ok(request));
            assert!(Screen::decode(&bytes[..len]).is_err());
        }
        // The answer to it has no time.
        let len = start.encode_answer(&mut bytes).unwrap();
        assert_eq!(Request::decode(&bytes[..len]), Err(DecodeError::Length));
        let screen = Screen {
            width: 3840,
            height: 2160,
            scale: 200,
        };
        let len = screen.encode(&mut bytes).unwrap();
        assert_eq!(Screen::decode(&bytes[..len]), Ok(screen));
        assert!(Request::decode(&bytes[..len]).is_err());
        let small = Screen { width: 0, ..screen };
        let len = small.encode(&mut bytes).unwrap();
        assert_eq!(Screen::decode(&bytes[..len]), Err(DecodeError::Value));
    }
}
