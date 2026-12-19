// SPDX-License-Identifier: MIT OR Apache-2.0
//! USB mass storage, Bulk-Only Transport 1.0 with SCSI commands (SPC/SBC): the command and
//! status wrappers and the few commands the storage mode uses. Pure, tested on the host.

pub const CBW_SIZE: usize = 31;
pub const CSW_SIZE: usize = 13;
const CBW_SIGNATURE: u32 = 0x4342_5355;
const CSW_SIGNATURE: u32 = 0x5342_5355;

pub const INQUIRY_SIZE: usize = 36;
pub const CAPACITY_SIZE: usize = 8;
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

pub fn synchronize_cache() -> Command {
    command(&[0x35, 0, 0, 0, 0, 0, 0, 0, 0, 0], false, 0)
}

/// READ(10) or WRITE(10) of `count` blocks of `block_size` from `lba`. None past the 32-bit
/// LBA or 16-bit count of the 10-byte commands.
pub fn read_write(write: bool, lba: u64, count: u32, block_size: u32) -> Option<Command> {
    let lba = u32::try_from(lba).ok()?;
    let count16 = u16::try_from(count).ok()?;
    let mut cdb = [0u8; 10];
    cdb[0] = if write { 0x2a } else { 0x28 };
    cdb[2..6].copy_from_slice(&lba.to_be_bytes());
    cdb[7..9].copy_from_slice(&count16.to_be_bytes());
    Some(command(&cdb, !write, count.checked_mul(block_size)?))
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

/// READ CAPACITY(10): (blocks, block size). None for a size this driver cannot use (more than
/// 2^32 blocks, or a block size other than 512 or 4096).
pub fn capacity(bytes: &[u8; CAPACITY_SIZE]) -> Option<(u64, u32)> {
    let last = u32::from_be_bytes([bytes[0], bytes[1], bytes[2], bytes[3]]);
    let size = u32::from_be_bytes([bytes[4], bytes[5], bytes[6], bytes[7]]);
    (last != u32::MAX && matches!(size, 512 | 4096)).then_some((u64::from(last) + 1, size))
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
        assert!(read_write(false, 1 << 32, 1, 512).is_none());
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
            Some((0x1_0000, 512))
        );
        assert_eq!(capacity(&[0xff; 8]), None);
        assert_eq!(capacity(&[0, 0, 0, 1, 0, 0, 1, 0]), None);
        let mut q = [0u8; INQUIRY_SIZE];
        q[8..32].copy_from_slice(b"SanDisk Cruzer Blade    ");
        let mut out = [0; 40];
        let n = model(&q, &mut out);
        assert_eq!(&out[..n], b"SanDisk Cruzer Blade");
    }
}
