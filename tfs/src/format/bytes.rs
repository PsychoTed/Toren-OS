// SPDX-License-Identifier: MIT OR Apache-2.0
//! Läsning och skrivning av little-endian-fält på fasta positioner.
//!
//! Positionerna är konstanter som motsvarar tabellerna i `docs/TFS_FORMAT.md`. Alla anrop sker på
//! buffertar med fast storlek, så intervallen ligger alltid inom bufferten (testerna går igenom
//! varje fält på varje struktur).

#![expect(
    clippy::arithmetic_side_effects,
    reason = "fixed positions in buffers of a fixed size, see above"
)]

use super::error::FormatError;

pub(crate) fn get_array<const N: usize>(buf: &[u8], off: usize) -> [u8; N] {
    let mut a = [0u8; N];
    a.copy_from_slice(&buf[off..off + N]);
    a
}

pub(crate) fn get_u8(buf: &[u8], off: usize) -> u8 {
    buf[off]
}

pub(crate) fn get_u16(buf: &[u8], off: usize) -> u16 {
    u16::from_le_bytes(get_array(buf, off))
}

pub(crate) fn get_u32(buf: &[u8], off: usize) -> u32 {
    u32::from_le_bytes(get_array(buf, off))
}

pub(crate) fn get_u64(buf: &[u8], off: usize) -> u64 {
    u64::from_le_bytes(get_array(buf, off))
}

pub(crate) fn put(buf: &mut [u8], off: usize, src: &[u8]) {
    buf[off..off + src.len()].copy_from_slice(src);
}

pub(crate) fn put_u8(buf: &mut [u8], off: usize, v: u8) {
    buf[off] = v;
}

pub(crate) fn put_u16(buf: &mut [u8], off: usize, v: u16) {
    put(buf, off, &v.to_le_bytes());
}

pub(crate) fn put_u32(buf: &mut [u8], off: usize, v: u32) {
    put(buf, off, &v.to_le_bytes());
}

pub(crate) fn put_u64(buf: &mut [u8], off: usize, v: u64) {
    put(buf, off, &v.to_le_bytes());
}

/// Kräver att `buf[start..end]` bara innehåller nollor. Felet anger första byte som inte är noll,
/// räknat från strukturens början (`base` + position i `buf`).
pub(crate) fn require_zero(
    buf: &[u8],
    start: usize,
    end: usize,
    base: usize,
) -> Result<(), FormatError> {
    match buf[start..end].iter().position(|&b| b != 0) {
        None => Ok(()),
        Some(i) => Err(FormatError::ReservedNotZero {
            offset: base + start + i,
        }),
    }
}
