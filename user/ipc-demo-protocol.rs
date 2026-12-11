// SPDX-License-Identifier: MIT OR Apache-2.0

use libtoren::wire::{DecodeError, Packet, header};

pub const PROTOCOL: u16 = 1;
pub const VERSION: u16 = 1;
pub const PING: u32 = 1;
pub const ECHO: u32 = 2;
pub const NOTIFY: u32 = 3;
pub const FAILURE: u32 = 0xffff_ffff;

pub fn decode(bytes: &[u8]) -> Result<Packet<'_>, DecodeError> {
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
    Ok(packet)
}

pub fn encode(buf: &mut [u8], op: u32, length: usize) -> Result<usize, DecodeError> {
    header(buf, PROTOCOL, VERSION, op, 0, length)
}
