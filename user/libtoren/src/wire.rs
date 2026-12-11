// SPDX-License-Identifier: MIT OR Apache-2.0

pub const HEADER_SIZE: usize = 16;
pub const MAX_MESSAGE: usize = 4096;

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum DecodeError {
    Length,
    Protocol,
    Version,
    Operation,
    Flags,
    Value,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct Packet<'a> {
    pub protocol: u16,
    pub version: u16,
    pub op: u32,
    pub flags: u32,
    pub payload: &'a [u8],
}

impl Packet<'_> {
    pub fn decode(bytes: &[u8]) -> Result<Packet<'_>, DecodeError> {
        let [header, payload] = [bytes.get(..HEADER_SIZE), bytes.get(HEADER_SIZE..)];
        let (header, payload) = (
            header.ok_or(DecodeError::Length)?,
            payload.ok_or(DecodeError::Length)?,
        );
        if bytes.len() > MAX_MESSAGE || u32_at(header, 0) != Some(payload.len() as u32) {
            return Err(DecodeError::Length);
        }
        Ok(Packet {
            protocol: u16::from_le_bytes([header[4], header[5]]),
            version: u16::from_le_bytes([header[6], header[7]]),
            op: u32_at(header, 8).ok_or(DecodeError::Length)?,
            flags: u32_at(header, 12).ok_or(DecodeError::Length)?,
            payload,
        })
    }
}

pub fn header(
    out: &mut [u8],
    protocol: u16,
    version: u16,
    op: u32,
    flags: u32,
    payload_len: usize,
) -> Result<usize, DecodeError> {
    let len = HEADER_SIZE
        .checked_add(payload_len)
        .filter(|len| *len <= MAX_MESSAGE && *len <= out.len())
        .ok_or(DecodeError::Length)?;
    out[..4].copy_from_slice(&(payload_len as u32).to_le_bytes());
    out[4..6].copy_from_slice(&protocol.to_le_bytes());
    out[6..8].copy_from_slice(&version.to_le_bytes());
    out[8..12].copy_from_slice(&op.to_le_bytes());
    out[12..16].copy_from_slice(&flags.to_le_bytes());
    Ok(len)
}

pub fn u32_at(bytes: &[u8], offset: usize) -> Option<u32> {
    Some(u32::from_le_bytes(
        bytes.get(offset..)?.get(..4)?.try_into().ok()?,
    ))
}

pub fn u64_at(bytes: &[u8], offset: usize) -> Option<u64> {
    Some(u64::from_le_bytes(
        bytes.get(offset..)?.get(..8)?.try_into().ok()?,
    ))
}
