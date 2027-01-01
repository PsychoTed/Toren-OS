// SPDX-License-Identifier: MIT OR Apache-2.0
//! USB mass storage, Bulk-Only Transport 1.0 with SCSI commands (SPC/SBC): the command and
//! status wrappers and the few commands the storage mode uses. Pure, tested on the host.

pub const CBW_SIZE: usize = 31;
pub const CSW_SIZE: usize = 13;
const CBW_SIGNATURE: u32 = 0x4342_5355;
const CSW_SIGNATURE: u32 = 0x5342_5355;

pub const INQUIRY_SIZE: usize = 36;
pub const CAPACITY_SIZE: usize = 8;
pub const LONG_CAPACITY_SIZE: usize = 32;
pub const SENSE_SIZE: usize = 18;

/// A SCSI command block (at most 16 bytes) and its data direction.
#[derive(Clone, Copy)]
pub struct Command {
    pub block: [u8; 16],
    pub length: u8,
    pub data_in: bool,
    pub transfer: u32,
}

fn command(bytes: &[u8], data_in: bool, transfer: u32) -> Command {
    let mut block = [0; 16];
    block[..bytes.len()].copy_from_slice(bytes);
    Command {
        block,
        length: bytes.len() as u8,
        data_in,
        transfer,
    }
}

pub fn test_unit_ready() -> Command {
    command(&[0; 6], false, 0)
}

pub fn request_sense() -> Command {
    command(
        &[0x03, 0, 0, 0, SENSE_SIZE as u8, 0],
        true,
        SENSE_SIZE as u32,
    )
}

pub fn inquiry() -> Command {
    command(
        &[0x12, 0, 0, 0, INQUIRY_SIZE as u8, 0],
        true,
        INQUIRY_SIZE as u32,
    )
}

pub fn read_capacity() -> Command {
    command(
        &[0x25, 0, 0, 0, 0, 0, 0, 0, 0, 0],
        true,
        CAPACITY_SIZE as u32,
    )
}

/// READ CAPACITY(16), for a disk whose size does not fit in the answer to [`read_capacity`].
pub fn read_long_capacity() -> Command {
    let mut cdb = [0u8; 16];
    cdb[0] = 0x9e;
    cdb[1] = 0x10;
    cdb[13] = LONG_CAPACITY_SIZE as u8;
    command(&cdb, true, LONG_CAPACITY_SIZE as u32)
}

pub fn synchronize_cache() -> Command {
    command(&[0x35, 0, 0, 0, 0, 0, 0, 0, 0, 0], false, 0)
}

/// A read or write of `count` blocks of `block_size` from `lba`: READ(10) or WRITE(10), which every
/// device knows, and past their 32-bit LBA the 16-byte ones. None past the 16-bit count.
pub fn read_write(write: bool, lba: u64, count: u32, block_size: u32) -> Option<Command> {
    let transfer = count.checked_mul(block_size)?;
    let count = u16::try_from(count).ok()?;
    let mut cdb = [0u8; 16];
    let Ok(short) = u32::try_from(lba) else {
        cdb[0] = if write { 0x8a } else { 0x88 };
        cdb[2..10].copy_from_slice(&lba.to_be_bytes());
        cdb[12..14].copy_from_slice(&count.to_be_bytes());
        return Some(command(&cdb, !write, transfer));
    };
    cdb[0] = if write { 0x2a } else { 0x28 };
    cdb[2..6].copy_from_slice(&short.to_be_bytes());
    cdb[7..9].copy_from_slice(&count.to_be_bytes());
    Some(command(&cdb[..10], !write, transfer))
}

/// The Command Block Wrapper for `cmd` with tag `tag` (LUN 0).
pub fn cbw(tag: u32, cmd: &Command) -> [u8; CBW_SIZE] {
    let mut w = [0; CBW_SIZE];
    w[0..4].copy_from_slice(&CBW_SIGNATURE.to_le_bytes());
    w[4..8].copy_from_slice(&tag.to_le_bytes());
    w[8..12].copy_from_slice(&cmd.transfer.to_le_bytes());
    w[12] = if cmd.data_in { 0x80 } else { 0 };
    w[14] = cmd.length;
    w[15..15 + usize::from(cmd.length)].copy_from_slice(&cmd.block[..usize::from(cmd.length)]);
    w
}

#[derive(Debug, PartialEq, Eq)]
pub enum Status {
    /// Passed, with the residue (bytes not transferred).
    Passed(u32),
    /// Command failed: ask REQUEST SENSE.
    Failed,
    /// Phase error, or a malformed wrapper: the device needs a reset recovery.
    PhaseError,
}

/// Check a Command Status Wrapper against the CBW's tag (BOT 6.3).
pub fn csw(bytes: &[u8; CSW_SIZE], tag: u32) -> Status {
    let word =
        |at: usize| u32::from_le_bytes([bytes[at], bytes[at + 1], bytes[at + 2], bytes[at + 3]]);
    if word(0) != CSW_SIGNATURE || word(4) != tag {
        return Status::PhaseError;
    }
    match bytes[12] {
        0 => Status::Passed(word(8)),
        1 => Status::Failed,
        _ => Status::PhaseError,
    }
}

/// What READ CAPACITY(10) says.
#[derive(Debug, PartialEq, Eq)]
pub enum Capacity {
    /// Blocks, and the size of one.
    Fits(u64, u32),
    /// 2^32 blocks or more: ask [`read_long_capacity`].
    Longer,
    /// A block size other than 512 or 4096, which this driver cannot use.
    Unusable,
}

pub fn capacity(bytes: &[u8; CAPACITY_SIZE]) -> Capacity {
    let last = u32::from_be_bytes([bytes[0], bytes[1], bytes[2], bytes[3]]);
    let size = u32::from_be_bytes([bytes[4], bytes[5], bytes[6], bytes[7]]);
    match (last, size) {
        (u32::MAX, _) => Capacity::Longer,
        (last, 512 | 4096) => Capacity::Fits(u64::from(last) + 1, size),
        _ => Capacity::Unusable,
    }
}

/// The answer to [`read_long_capacity`]: (blocks, block size).
pub fn long_capacity(bytes: &[u8; LONG_CAPACITY_SIZE]) -> Option<(u64, u32)> {
    let [a, b, c, d, e, f, g, h, i, j, k, l, ..] = *bytes;
    let size = u32::from_be_bytes([i, j, k, l]);
    let blocks = u64::from_be_bytes([a, b, c, d, e, f, g, h]).checked_add(1)?;
    // The size in bytes fits in 64 bits too.
    (matches!(size, 512 | 4096) && blocks.checked_mul(u64::from(size)).is_some())
        .then_some((blocks, size))
}

/// Sense key, ASC and ASCQ of fixed-format sense data.
pub fn sense(bytes: &[u8; SENSE_SIZE]) -> (u8, u8, u8) {
    (bytes[2] & 0x0f, bytes[12], bytes[13])
}

/// Vendor and product (INQUIRY bytes 8..32), trimmed printable ASCII, into `out`; its length.
pub fn model(bytes: &[u8; INQUIRY_SIZE], out: &mut [u8; 40]) -> usize {
    let mut len = 0;
    for &b in &bytes[8..32] {
        let b = if (0x20..0x7f).contains(&b) { b } else { b' ' };
        if len < out.len() && !(b == b' ' && (len == 0 || out[len - 1] == b' ')) {
            out[len] = b;
            len += 1;
        }
    }
    while len > 0 && out[len - 1] == b' ' {
        len -= 1;
    }
    len
}

/// Write-protected: the WP bit of MODE SENSE(6)'s header is not asked; a write that fails
/// with DATA PROTECT (sense key 7) shows it instead.
pub const MEDIUM_ERROR: u8 = 3;
pub const DATA_PROTECT: u8 = 7;
pub const NOT_READY: u8 = 2;
pub const UNIT_ATTENTION: u8 = 6;

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn cbw_layout() {
        let w = cbw(7, &read_write(false, 0x0102_0304, 8, 512).unwrap());
        assert_eq!(&w[0..4], b"USBC");
        assert_eq!(u32::from_le_bytes(w[4..8].try_into().unwrap()), 7);
        assert_eq!(u32::from_le_bytes(w[8..12].try_into().unwrap()), 4096);
        assert_eq!(w[12], 0x80);
        assert_eq!(w[14], 10);
        assert_eq!(&w[15..25], &[0x28, 0, 1, 2, 3, 4, 0, 0, 8, 0]);
        let w = cbw(1, &read_write(true, 5, 1, 512).unwrap());
        assert_eq!((w[12], w[15]), (0, 0x2a));
        let w = cbw(1, &read_write(false, 0x01_0203_0405, 9, 512).unwrap());
        assert_eq!((w[12], w[14]), (0x80, 16));
        let long = [0x88, 0, 0, 0, 0, 1, 2, 3, 4, 5, 0, 0, 0, 9, 0, 0];
        assert_eq!(&w[15..31], &long);
        let last = cbw(1, &read_write(true, u32::MAX.into(), 1, 512).unwrap());
        assert_eq!((last[14], last[15]), (10, 0x2a));
        let next = cbw(1, &read_write(true, 1 << 32, 1, 512).unwrap());
        assert_eq!((next[14], next[15]), (16, 0x8a));
        assert!(read_write(false, 0, 1 << 16, 512).is_none());
    }

    #[test]
    fn csw_checks() {
        let mut s = [0u8; CSW_SIZE];
        s[0..4].copy_from_slice(b"USBS");
        s[4..8].copy_from_slice(&9u32.to_le_bytes());
        s[8..12].copy_from_slice(&3u32.to_le_bytes());
        assert_eq!(csw(&s, 9), Status::Passed(3));
        assert_eq!(csw(&s, 8), Status::PhaseError);
        s[12] = 1;
        assert_eq!(csw(&s, 9), Status::Failed);
        s[12] = 2;
        assert_eq!(csw(&s, 9), Status::PhaseError);
    }

    #[test]
    fn capacity_and_model() {
        assert_eq!(
            capacity(&[0, 0, 0xff, 0xff, 0, 0, 2, 0]),
            Capacity::Fits(0x1_0000, 512)
        );
        assert_eq!(
            capacity(&[0xff, 0xff, 0xff, 0xff, 0, 0, 2, 0]),
            Capacity::Longer
        );
        assert_eq!(capacity(&[0, 0, 0, 1, 0, 0, 1, 0]), Capacity::Unusable);
        // 4 TB, in blocks of 512 bytes.
        let mut long = [0u8; LONG_CAPACITY_SIZE];
        long[..12].copy_from_slice(&[0, 0, 0, 1, 0xd1, 0xc0, 0xbe, 0xaf, 0, 0, 2, 0]);
        assert_eq!(long_capacity(&long), Some((7_814_037_168, 512)));
        assert_eq!(long_capacity(&[0xff; LONG_CAPACITY_SIZE]), None);
        long[..8].fill(0xff);
        assert_eq!(long_capacity(&long), None);
        let mut q = [0u8; INQUIRY_SIZE];
        q[8..32].copy_from_slice(b"SanDisk Cruzer Blade    ");
        let mut out = [0; 40];
        let n = model(&q, &mut out);
        assert_eq!(&out[..n], b"SanDisk Cruzer Blade");
    }
}
