// SPDX-License-Identifier: MIT OR Apache-2.0
//! Registers, commands and card registers (pure, unit-tested). Sources: "SD Host Controller
//! Simplified Specification" 3.00 (chapter 2) and "Physical Layer Simplified Specification" 9.10
//! (chapters 4 and 5), both by the SD Association.

pub const PAGE: u64 = 4096;
pub const SECTOR: u64 = 512;

/// The DMA memory: the descriptors, small answers, and the bounce buffer.
pub const DMA_PAGES: u64 = 32;
pub const DESCRIPTORS: u64 = 0;
pub const ANSWER: u64 = 0x800;
pub const DATA: u64 = 0x1_0000;
pub const DATA_BYTES: u64 = 0x1_0000;
const _: () = assert!(DATA + DATA_BYTES == DMA_PAGES * PAGE);

pub const BLOCK_SIZE: u64 = 0x04;
pub const BLOCK_COUNT: u64 = 0x06;
pub const ARGUMENT: u64 = 0x08;
pub const TRANSFER_MODE: u64 = 0x0c;
pub const COMMAND: u64 = 0x0e;
pub const RESPONSE: u64 = 0x10;
pub const PRESENT: u64 = 0x24;
pub const HOST_CONTROL: u64 = 0x28;
pub const POWER: u64 = 0x29;
pub const CLOCK: u64 = 0x2c;
pub const TIMEOUT: u64 = 0x2e;
pub const RESET: u64 = 0x2f;
pub const STATUS: u64 = 0x30;
pub const STATUS_ON: u64 = 0x34;
pub const SIGNAL_ON: u64 = 0x38;
pub const CAPABILITIES: u64 = 0x40;
pub const DESCRIPTOR_ADDRESS: u64 = 0x58;
pub const VERSION: u64 = 0xfe;

/// `PRESENT`: a command or its data is under way.
pub const COMMAND_BUSY: u32 = 1;
pub const DATA_BUSY: u32 = 1 << 1;
/// The card's write protection switch: set when the card may be written.
pub const WRITABLE: u32 = 1 << 19;

/// `HOST_CONTROL`
pub const FOUR_BITS: u8 = 1 << 1;
pub const HIGH_SPEED: u8 = 1 << 2;
pub const ADMA2: u8 = 2 << 3;

pub const RESET_COMMAND: u8 = 1 << 1;
pub const RESET_DATA: u8 = 1 << 2;

/// `STATUS`
pub const COMMAND_DONE: u32 = 1;
pub const TRANSFER_DONE: u32 = 1 << 1;
pub const ERROR: u32 = 1 << 15;
/// Everything that ends a command badly, with the summary bit.
pub const ERRORS: u32 = 0x03ff_8000;
/// No answer from the card at all.
pub const NO_ANSWER: u32 = 1 << 16;

pub const CAP_ADMA2: u32 = 1 << 19;
pub const CAP_HIGH_SPEED: u32 = 1 << 21;

/// `CLOCK`
pub const CLOCK_INTERNAL: u16 = 1;
pub const CLOCK_STABLE: u16 = 1 << 1;
pub const CLOCK_TO_CARD: u16 = 1 << 2;

/// While the card is identified (at most 400 kHz), at default speed and at high speed.
pub const HZ_IDENTIFY: u32 = 400_000;
pub const HZ_DEFAULT: u32 = 25_000_000;
pub const HZ_HIGH: u32 = 50_000_000;

/// The answer that a command brings.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Answer {
    None,
    /// The card's status, or its address (R1, R6, R7).
    Short,
    /// The same, and the card may be busy afterwards (R1b).
    Busy,
    /// The operating conditions, without a checksum (R3).
    Conditions,
    /// A register of 128 bits (R2).
    Long,
}

/// Data that goes with a command.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub struct Data {
    /// Where in the DMA memory.
    pub at: u64,
    pub block: u16,
    pub blocks: u16,
    pub write: bool,
}

/// The value for `COMMAND`.
pub fn command(index: u8, answer: Answer, data: bool) -> u16 {
    let checks = 1 << 3 | 1 << 4; // checksum and index
    let flags = match answer {
        Answer::None => 0,
        Answer::Long => 1 | 1 << 3,
        Answer::Conditions => 2,
        Answer::Short => 2 | checks,
        Answer::Busy => 3 | checks,
    };
    u16::from(index) << 8 | flags | u16::from(data) << 5
}

/// The value for `TRANSFER_MODE`. The controller ends a run of blocks itself (command 12).
pub fn transfer_mode(data: Data) -> u16 {
    const DMA: u16 = 1;
    const COUNT: u16 = 1 << 1;
    const STOP: u16 = 1 << 2;
    const READ: u16 = 1 << 4;
    const MANY: u16 = 1 << 5;
    DMA | if data.write { 0 } else { READ }
        | if data.blocks > 1 {
            COUNT | STOP | MANY
        } else {
            0
        }
}

/// At most this much per descriptor: a length of 64 KiB is written as 0, which some controllers
/// get wrong.
const PIECE: u32 = 0x8000;

/// The descriptors for `bytes` at `address`, as two words each. `None` if it does not fit, or
/// the controller could not reach it.
pub fn descriptors(address: u64, bytes: u64) -> Option<impl Iterator<Item = [u32; 2]>> {
    const VALID: u32 = 1;
    const END: u32 = 1 << 1;
    const TRANSFER: u32 = 2 << 4;
    let first = u32::try_from(address).ok()?;
    let bytes = u32::try_from(bytes)
        .ok()
        .filter(|&b| b > 0 && b.is_multiple_of(4) && u64::from(b) <= DATA_BYTES)?;
    first.checked_add(bytes)?;
    let count = bytes.div_ceil(PIECE);
    (first.is_multiple_of(4)).then(|| {
        (0..count).map(move |n| {
            let length = (bytes - n * PIECE).min(PIECE);
            let end = if n + 1 == count { END } else { 0 };
            [length << 16 | TRANSFER | VALID | end, first + n * PIECE]
        })
    })
}

/// The clock that everything is divided from, in Hz.
pub fn base_clock(capabilities: u32, version: u16) -> Option<u32> {
    let mhz = if version & 0xff >= 2 {
        capabilities >> 8 & 0xff
    } else {
        capabilities >> 8 & 0x3f
    };
    (mhz != 0).then_some(mhz * 1_000_000)
}

/// The divider bits of `CLOCK` for at most `hz`, and the clock that gives.
pub fn divider(base: u32, hz: u32, version: u16) -> (u16, u32) {
    // The clock is the base through 2n, or the base itself for n = 0.
    let mut n = if base <= hz {
        0
    } else {
        base.div_ceil(hz).div_ceil(2)
    };
    if version & 0xff >= 2 {
        n = n.min(1023);
    } else if n != 0 {
        n = n.next_power_of_two().min(128);
    }
    let bits = (n & 0xff) << 8 | (n >> 8) << 6;
    (bits as u16, if n == 0 { base } else { base / (2 * n) })
}

/// The bits for `POWER`: 3.3 V, or 3.0 V.
pub fn power(capabilities: u32) -> Option<u8> {
    if capabilities & 1 << 24 != 0 {
        Some(7 << 1 | 1)
    } else if capabilities & 1 << 25 != 0 {
        Some(6 << 1 | 1)
    } else {
        None
    }
}

/// Bits `high..=low` of a 128-bit card register, as the four response registers hold it: without
/// its last byte, the checksum.
fn field(register: &[u32; 4], high: u32, low: u32) -> u32 {
    let value = register
        .iter()
        .rev()
        .fold(0u128, |v, &word| v << 32 | u128::from(word));
    (value >> (low - 8)) as u32 & (u32::MAX >> (31 - (high - low)))
}

/// What the card says about itself in its CSD register.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub struct Size {
    pub sectors: u64,
    pub read_only: bool,
}

pub fn size(csd: &[u32; 4]) -> Result<Size, &'static str> {
    let sectors = match field(csd, 127, 126) {
        0 => {
            let block = field(csd, 83, 80);
            if !(9..=11).contains(&block) {
                return Err("card block size");
            }
            (u64::from(field(csd, 73, 62)) + 1) << (field(csd, 49, 47) + 2 + block - 9)
        }
        1 => (u64::from(field(csd, 69, 48)) + 1) * 1024,
        // Over 2 TB: other commands for the address.
        _ => return Err("card over 2 TB"),
    };
    Ok(Size {
        sectors,
        read_only: field(csd, 13, 12) != 0,
    })
}

/// The card's name and serial number, from its CID register.
pub struct Name {
    text: [u8; 13],
    pub serial: u32,
}

pub fn name(cid: &[u32; 4]) -> Name {
    let mut text = *b"SD card      ";
    for (n, byte) in (0u32..).zip(&mut text[8..]) {
        let c = field(cid, 103 - 8 * n, 96 - 8 * n) as u8;
        *byte = if c.is_ascii_graphic() { c } else { b' ' };
    }
    Name {
        text,
        serial: field(cid, 55, 24),
    }
}

impl Name {
    pub fn text(&self) -> &str {
        core::str::from_utf8(&self.text).unwrap_or("").trim_end()
    }
}

/// From the first four bytes of the SCR register: the card has four data lines, and command 6.
pub fn features(scr: [u8; 4]) -> (bool, bool) {
    (scr[1] & 1 << 2 != 0, scr[0] & 0xf >= 1)
}

/// Command 6's argument to choose high speed, and whether its 64 bytes of answer say so.
pub const SWITCH_HIGH_SPEED: u32 = 0x80ff_fff1;
pub fn high_speed_chosen(group1: u8) -> bool {
    group1 & 0xf == 1
}

/// Bits of the card's status that say that something went wrong (R1).
pub const CARD_ERRORS: u32 = 0xfdf9_8008;
/// The card is in its transfer state and ready for data.
pub fn ready(status: u32) -> bool {
    status >> 9 & 0xf == 4 && status & 1 << 8 != 0
}

/// Where the registers lie in their page, from the BAR.
pub fn register_offset(bar: u32) -> u64 {
    u64::from(bar & 0xffff_fff0) % PAGE
}

/// `count` sectors from `sector` lie on a disk of `capacity` sectors.
pub fn check_request(capacity: u64, sector: u64, count: u64) -> Result<(), &'static str> {
    match sector.checked_add(count) {
        Some(end) if count > 0 && end <= capacity => Ok(()),
        _ => Err("request beyond disk end"),
    }
}

/// The self-test's write pattern, as in `ahci-driver` (tests/run.sh checks it on the image file).
pub fn pattern(sector: u64, index: usize) -> u8 {
    (((sector & 0xff) as u8).wrapping_mul(31)) ^ (index as u8) ^ 0x5a
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A register as the controller shows it, from fields (value, lowest bit).
    fn register(fields: &[(u128, u32)]) -> [u32; 4] {
        let value = fields.iter().fold(0u128, |v, &(f, low)| v | f << low) >> 8;
        core::array::from_fn(|n| (value >> (32 * n)) as u32)
    }

    #[test]
    fn commands() {
        // The values that the specification's tables give.
        assert_eq!(command(0, Answer::None, false), 0x0000);
        assert_eq!(command(2, Answer::Long, false), 0x0209);
        assert_eq!(command(7, Answer::Busy, false), 0x071b);
        assert_eq!(command(8, Answer::Short, false), 0x081a);
        assert_eq!(command(18, Answer::Short, true), 0x123a);
        assert_eq!(command(41, Answer::Conditions, false), 0x2902);
        let data = |blocks, write| Data {
            at: 0,
            block: 512,
            blocks,
            write,
        };
        assert_eq!(transfer_mode(data(1, false)), 0x11);
        assert_eq!(transfer_mode(data(2, false)), 0x37);
        assert_eq!(transfer_mode(data(2, true)), 0x27);
    }

    #[test]
    fn descriptor_list() {
        let list = |address, bytes| descriptors(address, bytes).map(|d| d.collect::<Vec<_>>());
        assert_eq!(list(0x1000, 512).unwrap(), [[512 << 16 | 0x23, 0x1000]]);
        assert_eq!(
            list(0x1_0000, 0x1_0000).unwrap(),
            [[0x8000_0021, 0x1_0000], [0x8000_0023, 0x1_8000]]
        );
        assert!(list(1 << 32, 512).is_none());
        assert!(list(0xffff_ff00, 512).is_none());
        assert!(list(0x1000, 0).is_none() && list(0x1000, 0x1_0200).is_none());
        assert!(list(0x1002, 512).is_none());
    }

    #[test]
    fn clocks() {
        assert_eq!(base_clock(200 << 8, 2), Some(200_000_000));
        assert_eq!(base_clock(0xc0 << 8 | 52 << 8, 1), Some(52_000_000));
        assert_eq!(base_clock(0, 2), None);
        // 200 MHz: through 2 * 250, 2 * 4 and 2 * 2.
        assert_eq!(divider(200_000_000, HZ_IDENTIFY, 2), (0xfa00, 400_000));
        assert_eq!(divider(200_000_000, HZ_DEFAULT, 2), (0x0400, 25_000_000));
        assert_eq!(divider(200_000_000, HZ_HIGH, 2), (0x0200, 50_000_000));
        // Ten bits from version 3 on; powers of two before that.
        assert_eq!(divider(255_000_000, HZ_IDENTIFY, 2), (0x3f40, 399_686));
        assert_eq!(divider(52_000_000, HZ_IDENTIFY, 1), (0x8000, 203_125));
        assert_eq!(divider(52_000_000, HZ_HIGH, 1), (0x0100, 26_000_000));
        assert_eq!(divider(50_000_000, HZ_HIGH, 2), (0, 50_000_000));
        for (base, hz) in [(200_000_000, 1), (52_000_000, HZ_IDENTIFY)] {
            let (bits, _) = divider(base, hz, 2);
            assert_eq!(bits & 0x3f, 0);
        }
    }

    #[test]
    fn card_registers() {
        // Version 2: a 32 GB card.
        let csd = register(&[(1, 126), (0xedc7, 48)]);
        assert_eq!(
            size(&csd),
            Ok(Size {
                sectors: 62_332_928,
                read_only: false
            })
        );
        // Version 1: 1 GiB with blocks of 1024 bytes; write protected.
        let csd = register(&[(10, 80), (4095, 62), (6, 47), (1, 12)]);
        assert_eq!(
            size(&csd),
            Ok(Size {
                sectors: 2_097_152,
                read_only: true
            })
        );
        assert!(size(&register(&[(2, 126)])).is_err());
        assert!(size(&register(&[(0, 126)])).is_err());

        let cid = register(&[
            (3, 120),
            (0x5344, 104),
            (u128::from_be_bytes(*b"\0\0\0\0\0\0\0\0\0\0\0SC32G"), 64),
            (0x1234_5678, 24),
        ]);
        assert_eq!(name(&cid).text(), "SD card SC32G");
        assert_eq!(name(&cid).serial, 0x1234_5678);
        assert_eq!(name(&[0; 4]).text(), "SD card");
    }

    #[test]
    fn answers() {
        assert_eq!(features([0x02, 0x35, 0, 0]), (true, true));
        assert_eq!(features([0x00, 0x01, 0, 0]), (false, false));
        assert!(high_speed_chosen(0x01) && !high_speed_chosen(0x0f));
        assert!(ready(0x900) && !ready(0x800) && !ready(0xe00));
        assert_eq!(power(3 << 24), Some(0x0f));
        assert_eq!(power(1 << 25), Some(0x0d));
        assert_eq!(power(1 << 26), None);
        assert_eq!(register_offset(0xfebf_1004), 0);
        assert_eq!(register_offset(0xfebf_1a00), 0xa00);
        assert!(check_request(10, 9, 1).is_ok());
        assert!(check_request(10, 9, 2).is_err());
        assert!(check_request(10, 0, 0).is_err());
        assert!(check_request(10, u64::MAX, 2).is_err());
    }
}
