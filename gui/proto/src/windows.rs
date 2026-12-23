// SPDX-License-Identifier: MIT OR Apache-2.0
//! How the window server for Linux programs asks the compositor for windows (ADR-0055): protocol 13 on the
//! endpoint `windows`, which the kernel gives the compositor (receive) and the shell of a terminal window
//! (send). A window that it gets is an ordinary connection of its own ([`crate::PROTOCOL`]).
//!
//! | Op | Request | Answer |
//! |---|---|---|
//! | 1 `SCREEN` | empty | `u64` width and height in pixels (32 bits each), `u64` the scale in percent |
//! | 2 `OPEN` | empty | empty, with the window's endpoint (send and grant), or without if there is no room |
//!
//! The answer has the request's op.

use libtoren::wire::{DecodeError, HEADER_SIZE, Packet, header};

pub const PROTOCOL: u16 = 13;
pub const VERSION: u16 = 1;
/// The longest message in either direction.
pub const MAX_ENCODED: usize = HEADER_SIZE + 16;

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
#[repr(u32)]
pub enum Request {
    Screen = 1,
    Open = 2,
}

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
    /// Also the answer to [`Request::Open`]: the endpoint, if there is one, is the message's capability.
    pub fn encode(self, out: &mut [u8]) -> Result<usize, DecodeError> {
        header(out, PROTOCOL, VERSION, self as u32, 0, 0)
    }

    pub fn decode(bytes: &[u8]) -> Result<Request, DecodeError> {
        let packet = packet(bytes, |_| true)?;
        if !packet.payload.is_empty() {
            return Err(DecodeError::Length);
        }
        match packet.op {
            1 => Ok(Request::Screen),
            2 => Ok(Request::Open),
            _ => Err(DecodeError::Operation),
        }
    }
}

impl Screen {
    pub fn encode(self, out: &mut [u8]) -> Result<usize, DecodeError> {
        let len = header(out, PROTOCOL, VERSION, Request::Screen as u32, 0, 16)?;
        let size = crate::pair(self.width, self.height).to_le_bytes();
        let scale = u64::from(self.scale).to_le_bytes();
        out[HEADER_SIZE..len].copy_from_slice([size, scale].as_flattened());
        Ok(len)
    }

    pub fn decode(bytes: &[u8]) -> Result<Screen, DecodeError> {
        let packet = packet(bytes, |op| op == Request::Screen as u32)?;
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
        for request in [Request::Screen, Request::Open] {
            let len = request.encode(&mut bytes).unwrap();
            assert_eq!(Request::decode(&bytes[..len]), Ok(request));
            assert!(Screen::decode(&bytes[..len]).is_err());
        }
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
