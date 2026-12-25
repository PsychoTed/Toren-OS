// SPDX-License-Identifier: MIT OR Apache-2.0
//! Reading `sys_info` answers (syscall 42, ABI 0.28; docs/ABI.md, "System
//! information").
//!
//! An answer is a sequence of records: `u16 tag, u16 size, u32 0`, then
//! `size - 8` bytes of little-endian payload. [`Records`] walks them and
//! stops at the first malformed header; [`Record`]'s readers return 0 or ""
//! past the end of a payload, so a reader built for a newer, longer record
//! still works with an older kernel's shorter one (and the other way round,
//! unknown trailing fields are ignored).

/// Kinds (stable numbers).
pub mod kind {
    pub const MEMORY: u64 = 1;
    pub const CPU: u64 = 2;
    pub const IRQ: u64 = 3;
    pub const PROCESSES: u64 = 4;
    pub const CAPS: u64 = 5;
    pub const EVENTS: u64 = 6;
    pub const SECURITY: u64 = 7;
    pub const ACPI: u64 = 8;
    pub const PCI: u64 = 9;
    pub const PLATFORM: u64 = 10;
    pub const POOLS: u64 = 11;
    /// Uptime, timer calibration and the RTC date (ABI 0.30).
    pub const CLOCK: u64 = 12;
    /// Hardware and firmware data the kernel left out (ABI 0.50).
    pub const SKIPPED: u64 = 13;
    /// The system log's lines (ABI 0.54); the argument is the first line's number.
    pub const SYSTEM_LOG: u64 = 14;
    /// The hardware log's lines (ABI 0.55), as `SYSTEM_LOG`, and whether it is on.
    pub const HARDWARE_LOG: u64 = 15;
    /// How busy the computer is, in one record that names no program (ABI 0.76).
    pub const TOTALS: u64 = 16;
    /// The IOMMUs and what they can do (ABI 0.79), and what they do (ABI 0.80 and 0.81).
    pub const IOMMU: u64 = 17;
}

/// Most bytes one call returns.
pub const MAX: usize = 64 * 1024;

/// "Unknown" in a u32 field (CPU topology).
pub const NONE_U32: u32 = u32::MAX;

/// One record: its tag and payload.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct Record<'a> {
    pub tag: u16,
    pub payload: &'a [u8],
}

impl<'a> Record<'a> {
    fn get<const N: usize>(&self, at: usize) -> [u8; N] {
        let mut b = [0u8; N];
        if let Some(src) = at.checked_add(N).and_then(|end| self.payload.get(at..end)) {
            b.copy_from_slice(src);
        }
        b
    }

    pub fn u8(&self, at: usize) -> u8 {
        self.get::<1>(at)[0]
    }

    pub fn u16(&self, at: usize) -> u16 {
        u16::from_le_bytes(self.get(at))
    }

    pub fn u32(&self, at: usize) -> u32 {
        u32::from_le_bytes(self.get(at))
    }

    pub fn u64(&self, at: usize) -> u64 {
        u64::from_le_bytes(self.get(at))
    }

    /// A zero-padded string field of `width` bytes; "" if it is missing or
    /// not UTF-8.
    pub fn str(&self, at: usize, width: usize) -> &'a str {
        let Some(bytes) = at
            .checked_add(width)
            .and_then(|end| self.payload.get(at..end))
        else {
            return "";
        };
        let len = bytes.iter().position(|&b| b == 0).unwrap_or(bytes.len());
        core::str::from_utf8(&bytes[..len]).unwrap_or("")
    }
}

/// The records of an answer.
#[derive(Clone)]
pub struct Records<'a> {
    rest: &'a [u8],
}

impl<'a> Records<'a> {
    pub fn new(answer: &'a [u8]) -> Self {
        Records { rest: answer }
    }
}

impl<'a> Iterator for Records<'a> {
    type Item = Record<'a>;

    fn next(&mut self) -> Option<Record<'a>> {
        let header = self.rest.get(..8)?;
        let tag = u16::from_le_bytes([header[0], header[1]]);
        let size = usize::from(u16::from_le_bytes([header[2], header[3]]));
        if size < 8 || size % 8 != 0 || size > self.rest.len() {
            self.rest = &[];
            return None;
        }
        let payload = &self.rest[8..size];
        self.rest = &self.rest[size..];
        Some(Record { tag, payload })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn walks_records_and_reads_fields() {
        let mut a = [0u8; 40];
        a[..4].copy_from_slice(&[7, 0, 16, 0]);
        a[8..16].copy_from_slice(&0x1122_3344_5566_7788u64.to_le_bytes());
        a[16..20].copy_from_slice(&[8, 0, 24, 0]);
        a[24..27].copy_from_slice(b"abc");
        let mut r = Records::new(&a);
        let first = r.next().unwrap();
        assert_eq!(first.tag, 7);
        assert_eq!(first.u64(0), 0x1122_3344_5566_7788);
        assert_eq!(first.u32(4), 0x1122_3344);
        // Past the end: 0, never a panic.
        assert_eq!(first.u64(4), 0);
        assert_eq!(first.u64(usize::MAX), 0);
        let second = r.next().unwrap();
        assert_eq!(second.str(0, 16), "abc");
        assert_eq!(second.str(8, 16), "");
        assert_eq!(r.next(), None);
    }

    #[test]
    fn stops_at_a_bad_header() {
        // Size not a multiple of 8, size past the end, size below 8.
        for size in [12u16, 64, 0] {
            let mut a = [0u8; 16];
            a[2..4].copy_from_slice(&size.to_le_bytes());
            assert_eq!(Records::new(&a).count(), 0);
        }
        assert_eq!(Records::new(&[1, 2, 3]).count(), 0);
    }
}
