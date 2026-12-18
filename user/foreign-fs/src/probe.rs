// SPDX-License-Identifier: MIT OR Apache-2.0
//! Which file system a partition holds, from its signatures alone.

use alloc::vec;

use crate::io::BLOCK;
use crate::{Disk, Error};

/// A file system recognized by its signature.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Kind {
    /// FAT12, FAT16 or FAT32.
    Fat,
    /// exFAT: recognized, not read yet.
    ExFat,
    /// ext2, ext3 or ext4.
    Ext,
    Ntfs,
    /// A BitLocker-encrypted volume (usually NTFS inside): needs the
    /// recovery key, which Toren does not handle.
    BitLocker,
    /// A LUKS-encrypted volume (Linux).
    Luks,
    Btrfs,
    Xfs,
    /// Linux swap space.
    Swap,
}

impl Kind {
    pub fn name(self) -> &'static str {
        match self {
            Kind::Fat => "FAT",
            Kind::ExFat => "exFAT",
            Kind::Ext => "ext2/3/4",
            Kind::Ntfs => "NTFS",
            Kind::BitLocker => "BitLocker",
            Kind::Luks => "LUKS",
            Kind::Btrfs => "btrfs",
            Kind::Xfs => "XFS",
            Kind::Swap => "Linux swap",
        }
    }

    /// Whether [`crate::Volume::open`] reads this kind.
    pub fn readable(self) -> bool {
        matches!(self, Kind::Fat | Kind::Ext | Kind::Ntfs)
    }
}

/// Offset of the btrfs superblock and of its magic inside it.
const BTRFS_SUPER: u64 = 0x1_0000;
const BTRFS_MAGIC_AT: usize = 0x40;

/// The kind of file system on `disk`, or [`Error::UnknownFormat`].
/// Reads at most two blocks.
pub fn probe(disk: &mut dyn Disk) -> Result<Kind, Error> {
    let size = disk.size();
    let len = usize::try_from(size).map_or(BLOCK, |size| size.min(BLOCK));
    if len < 512 {
        return Err(Error::UnknownFormat);
    }
    let mut first = vec![0u8; len];
    disk.read_block(0, &mut first).map_err(|_| Error::Io)?;
    if let Some(kind) = probe_first_block(&first) {
        return Ok(kind);
    }
    if size >= BTRFS_SUPER + BLOCK as u64 {
        let mut block = vec![0u8; BLOCK];
        disk.read_block(BTRFS_SUPER, &mut block)
            .map_err(|_| Error::Io)?;
        if &block[BTRFS_MAGIC_AT..BTRFS_MAGIC_AT + 8] == b"_BHRfS_M" {
            return Ok(Kind::Btrfs);
        }
    }
    Err(Error::UnknownFormat)
}

fn le16(bytes: &[u8], at: usize) -> u16 {
    u16::from_le_bytes([bytes[at], bytes[at + 1]])
}

/// Signatures in the first 4 KiB (at least 512 bytes of it).
fn probe_first_block(b: &[u8]) -> Option<Kind> {
    let oem = &b[3..11];
    // Boot-sector file systems name themselves in the OEM field.
    if oem == b"NTFS    " {
        return Some(Kind::Ntfs);
    }
    if oem == b"EXFAT   " {
        return Some(Kind::ExFat);
    }
    if oem == b"-FVE-FS-" {
        return Some(Kind::BitLocker);
    }
    if b.starts_with(b"LUKS\xba\xbe") {
        return Some(Kind::Luks);
    }
    if b.starts_with(b"XFSB") {
        return Some(Kind::Xfs);
    }
    // The ext superblock starts at byte 1024; its magic is at offset 56.
    if b.len() >= 2048 && le16(b, 1024 + 56) == 0xEF53 {
        return Some(Kind::Ext);
    }
    if b.len() == BLOCK && (&b[BLOCK - 10..] == b"SWAPSPACE2" || &b[BLOCK - 10..] == b"SWAP-SPACE")
    {
        return Some(Kind::Swap);
    }
    if is_fat_boot_sector(b) {
        return Some(Kind::Fat);
    }
    None
}

/// A FAT BIOS parameter block that makes sense: the checks Linux's `vfat`
/// does before it trusts one (fs/fat/inode.c), so a random boot sector with
/// 0x55AA is not taken for FAT.
fn is_fat_boot_sector(b: &[u8]) -> bool {
    let jump = b[0] == 0xEB && b[2] == 0x90 || b[0] == 0xE9;
    let signature = b[510] == 0x55 && b[511] == 0xAA;
    let bytes_per_sector = le16(b, 11);
    let sectors_per_cluster = b[13];
    let reserved = le16(b, 14);
    let fats = b[16];
    let media = b[21];
    jump && signature
        && matches!(bytes_per_sector, 512 | 1024 | 2048 | 4096)
        && sectors_per_cluster.is_power_of_two()
        && reserved != 0
        && (1..=4).contains(&fats)
        && (media == 0xF0 || media >= 0xF8)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::io::tests::MemDisk;
    use alloc::vec::Vec;

    fn fat_sector() -> Vec<u8> {
        let mut b = vec![0u8; BLOCK];
        b[0] = 0xEB;
        b[1] = 0x58;
        b[2] = 0x90;
        b[3..11].copy_from_slice(b"mkfs.fat");
        b[11..13].copy_from_slice(&512u16.to_le_bytes());
        b[13] = 8;
        b[14..16].copy_from_slice(&32u16.to_le_bytes());
        b[16] = 2;
        b[21] = 0xF8;
        b[510] = 0x55;
        b[511] = 0xAA;
        b
    }

    fn probe_bytes(data: Vec<u8>) -> Result<Kind, Error> {
        probe(&mut MemDisk::new(data))
    }

    #[test]
    fn recognizes_signatures() {
        assert_eq!(probe_bytes(fat_sector()), Ok(Kind::Fat));
        for (oem, kind) in [
            (b"NTFS    ", Kind::Ntfs),
            (b"EXFAT   ", Kind::ExFat),
            (b"-FVE-FS-", Kind::BitLocker),
        ] {
            let mut b = vec![0u8; BLOCK];
            b[3..11].copy_from_slice(oem);
            assert_eq!(probe_bytes(b), Ok(kind));
        }
        let mut ext = vec![0u8; BLOCK];
        ext[1080..1082].copy_from_slice(&0xEF53u16.to_le_bytes());
        assert_eq!(probe_bytes(ext), Ok(Kind::Ext));
        let mut luks = vec![0u8; BLOCK];
        luks[..6].copy_from_slice(b"LUKS\xba\xbe");
        assert_eq!(probe_bytes(luks), Ok(Kind::Luks));
        let mut swap = vec![0u8; BLOCK];
        swap[BLOCK - 10..].copy_from_slice(b"SWAPSPACE2");
        assert_eq!(probe_bytes(swap), Ok(Kind::Swap));
        let mut btrfs = vec![0u8; 0x2_0000];
        btrfs[0x1_0040..0x1_0048].copy_from_slice(b"_BHRfS_M");
        assert_eq!(probe_bytes(btrfs), Ok(Kind::Btrfs));
    }

    #[test]
    fn rejects_near_misses() {
        assert_eq!(probe_bytes(vec![0; BLOCK]), Err(Error::UnknownFormat));
        assert_eq!(probe_bytes(vec![0; 100]), Err(Error::UnknownFormat));
        // An MBR: 0x55AA but no sane BPB.
        let mut mbr = vec![0u8; BLOCK];
        mbr[510] = 0x55;
        mbr[511] = 0xAA;
        assert_eq!(probe_bytes(mbr), Err(Error::UnknownFormat));
        for (at, value) in [(11, 0u8), (13, 3), (14, 0), (16, 0), (21, 0x12), (0, 0x00)] {
            let mut b = fat_sector();
            b[at] = value;
            if at == 11 {
                b[12] = 0x03; // 768 bytes per sector
            }
            assert_eq!(probe_bytes(b), Err(Error::UnknownFormat), "byte {at}");
        }
    }

    #[test]
    fn only_three_kinds_are_readable() {
        let all = [
            Kind::Fat,
            Kind::ExFat,
            Kind::Ext,
            Kind::Ntfs,
            Kind::BitLocker,
            Kind::Luks,
            Kind::Btrfs,
            Kind::Xfs,
            Kind::Swap,
        ];
        let readable: Vec<Kind> = all.into_iter().filter(|kind| kind.readable()).collect();
        assert_eq!(readable, [Kind::Fat, Kind::Ext, Kind::Ntfs]);
    }
}
