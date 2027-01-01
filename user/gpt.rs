// SPDX-License-Identifier: MIT OR Apache-2.0
//! GPT partition tables (UEFI 2.10, chapter 5): the partition layer's read-only parser, and the
//! writer of a fresh table with one Toren partition, which only a virtual test disk ever gets
//! (docs/STORAGE_DRIVERS.md, "Partition layer"). Shared with `#[path]` by the block service
//! (`block-serve.rs`) and by `tfs-client` (type names for `lsblk`).
//!
//! The bytes come from a disk anyone may have written: every value is range-checked with checked
//! arithmetic, and anything unexpected fails closed (the table counts as damaged or unsupported
//! and nothing on the disk is served). No allocation and no `unsafe`; the largest buffer is one
//! sector, since the drivers run on a 16 KiB stack.

/// A GUID in its on-disk byte order (the first three fields little-endian).
pub type Guid = [u8; 16];

/// Build a GUID from its text form's fields, e.g. `C12A7328-F81F-11D2-BA4B-00A0C93EC93B` is
/// `guid(0xC12A7328, 0xF81F, 0x11D2, [0xBA, 0x4B, 0x00, 0xA0, 0xC9, 0x3E, 0xC9, 0x3B])`.
pub const fn guid(a: u32, b: u16, c: u16, d: [u8; 8]) -> Guid {
    let a = a.to_le_bytes();
    let b = b.to_le_bytes();
    let c = c.to_le_bytes();
    [
        a[0], a[1], a[2], a[3], b[0], b[1], c[0], c[1], d[0], d[1], d[2], d[3], d[4], d[5], d[6],
        d[7],
    ]
}

/// Toren's TFS partition type (chosen 2026-12-16, random version 4 GUID).
pub const TOREN_TFS: Guid = guid(
    0x74FE_EB0D,
    0xDC47,
    0x4976,
    [0x8A, 0xAB, 0xAE, 0x87, 0xB2, 0x05, 0x80, 0x72],
);
/// A system slot of an installed Toren (ADR-0058, step 2; chosen 2026-12-23, random version 4
/// GUID). Its own type, so firmware and other systems leave it alone.
pub const TOREN_SLOT: Guid = guid(
    0x02E8_4EFE,
    0xEA52,
    0x4D22,
    [0xAF, 0xEC, 0x5B, 0x32, 0x36, 0x52, 0x38, 0x97],
);
/// Where an installed Toren keeps memory that programs do not use (ADR-0039; chosen 2027-01-01, random version 4 GUID). What is in
/// it is encrypted with a key that is never written down, and means nothing after a restart.
pub const TOREN_SWAP: Guid = guid(
    0xD1C4_3838,
    0xBBC4,
    0x45D1,
    [0xB0, 0xFF, 0x44, 0x8D, 0xD7, 0xAC, 0x96, 0x94],
);
pub const EFI_SYSTEM: Guid = guid(
    0xC12A_7328,
    0xF81F,
    0x11D2,
    [0xBA, 0x4B, 0x00, 0xA0, 0xC9, 0x3E, 0xC9, 0x3B],
);
/// Linux' own file systems.
pub const LINUX_FS: Guid = guid(
    0x0FC6_3DAF,
    0x8483,
    0x4772,
    [0x8E, 0x79, 0x3D, 0x69, 0xD8, 0x47, 0x7D, 0xE4],
);
pub const MS_BASIC_DATA: Guid = guid(
    0xEBD0_A0A2,
    0xB9E5,
    0x4433,
    [0x87, 0xC0, 0x68, 0xB6, 0xB7, 0x26, 0x99, 0xC7],
);
/// Windows' recovery tools.
pub const MS_RECOVERY: Guid = guid(
    0xDE94_BBA4,
    0x06D1,
    0x4D40,
    [0xA1, 0x6A, 0xBF, 0xD5, 0x01, 0x79, 0xD6, 0xAC],
);
pub const MS_RESERVED: Guid = guid(
    0xE3C9_E316,
    0x0B5C,
    0x4DB8,
    [0x81, 0x7D, 0xF9, 0x2D, 0xF0, 0x02, 0x15, 0xAE],
);

/// Names of well-known partition types, for listings only: nothing is ever decided by them
/// except [`TOREN_TFS`].
const TYPE_NAMES: &[(Guid, &str)] = &[
    (TOREN_TFS, "Toren TFS"),
    (TOREN_SLOT, "Toren system"),
    (TOREN_SWAP, "Toren swap"),
    (EFI_SYSTEM, "EFI system"),
    (MS_BASIC_DATA, "Microsoft basic data"),
    (MS_RESERVED, "Microsoft reserved"),
    (
        guid(
            0xDE94_BBA4,
            0x06D1,
            0x4D40,
            [0xA1, 0x6A, 0xBF, 0xD5, 0x01, 0x79, 0xD6, 0xAC],
        ),
        "Windows recovery",
    ),
    (
        guid(
            0x0FC6_3DAF,
            0x8483,
            0x4772,
            [0x8E, 0x79, 0x3D, 0x69, 0xD8, 0x47, 0x7D, 0xE4],
        ),
        "Linux filesystem",
    ),
    (
        guid(
            0x4F68_BCE3,
            0xE8CD,
            0x4DB1,
            [0x96, 0xE7, 0xFB, 0xCA, 0xF9, 0x84, 0xB7, 0x09],
        ),
        "Linux root (x86-64)",
    ),
    (
        guid(
            0x933A_C7E1,
            0x2EB4,
            0x4F13,
            [0xB8, 0x44, 0x0E, 0x14, 0xE2, 0xAE, 0xF9, 0x15],
        ),
        "Linux home",
    ),
    (
        guid(
            0x0657_FD6D,
            0xA4AB,
            0x43C4,
            [0x84, 0xE5, 0x09, 0x33, 0xC8, 0x4B, 0x4F, 0x4F],
        ),
        "Linux swap",
    ),
    (
        guid(
            0xE6D6_D379,
            0xF507,
            0x44C2,
            [0xA2, 0x3C, 0x23, 0x8F, 0x2A, 0x3D, 0xF9, 0x28],
        ),
        "Linux LVM",
    ),
    (
        guid(
            0x2168_6148,
            0x6449,
            0x6E6F,
            [0x74, 0x4E, 0x65, 0x65, 0x64, 0x45, 0x46, 0x49],
        ),
        "BIOS boot",
    ),
    (
        guid(
            0x7C34_57EF,
            0x0000,
            0x11AA,
            [0xAA, 0x11, 0x00, 0x30, 0x65, 0x43, 0xEC, 0xAC],
        ),
        "Apple APFS",
    ),
    (
        guid(
            0x4846_5300,
            0x0000,
            0x11AA,
            [0xAA, 0x11, 0x00, 0x30, 0x65, 0x43, 0xEC, 0xAC],
        ),
        "Apple HFS+",
    ),
];

/// The name of a GPT partition type, if it is a well-known one.
pub fn type_name(guid: &Guid) -> Option<&'static str> {
    TYPE_NAMES
        .iter()
        .find(|(g, _)| g == guid)
        .map(|(_, name)| *name)
}

/// The name of an MBR partition type byte, if it is a common one.
pub fn mbr_type_name(kind: u8) -> Option<&'static str> {
    Some(match kind {
        0x01 | 0x04 | 0x06 | 0x0e => "FAT12/16",
        0x05 | 0x0f | 0x85 => "extended",
        0x07 => "NTFS/exFAT",
        0x0b | 0x0c => "FAT32",
        0x27 => "Windows recovery",
        0x82 => "Linux swap",
        0x83 => "Linux",
        0x8e => "Linux LVM",
        0xee => "GPT protective",
        0xef => "EFI system",
        _ => return None,
    })
}

/// Largest supported sector size; also the size of the one sector buffer.
pub const MAX_SECTOR: usize = 4096;
/// Most used entries a table may have. More fails closed (no real table comes near it).
pub const MAX_USED: usize = 128;
/// Largest entry array that is read (bytes). Real tables have 16 KiB.
const MAX_ARRAY: u64 = 1 << 20;
/// Entry slots in a table this module writes (the usual 128 x 128 bytes).
const NEW_SLOTS: u32 = 128;
const ENTRY: usize = 128;
/// Partitions this module writes start and end on this boundary (bytes).
const ALIGN: u64 = 1 << 20;
/// The block size the file service uses: a served partition starts and ends on it.
pub const BLOCK: u64 = 4096;

/// What a disk holds at its start and end.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Kind {
    /// No MBR signature and no GPT: blank, or data this module does not know.
    None,
    /// A GPT (at least one valid header with its entry array).
    Gpt,
    /// An MBR partition table without GPT. Listed, never served.
    Mbr,
    /// Signs of a GPT (protective MBR or a header signature) but no valid header and entry
    /// array, or entries that overlap or leave the usable range. Nothing is served.
    Damaged(&'static str),
}

/// [`Table::status`] bits: anything set makes a served partition read-only until the user
/// repairs the table (the installer, later).
pub const PRIMARY_BAD: u8 = 1;
pub const BACKUP_BAD: u8 = 2;
/// The two headers are valid but describe different tables.
pub const MISMATCH: u8 = 4;
/// No protective MBR in LBA 0 (GPT found anyway).
pub const NO_PROTECTIVE_MBR: u8 = 8;
/// The backup header is valid but not in the disk's last sector (the disk grew).
pub const BACKUP_MOVED: u8 = 16;
/// A header, its entry array or the usable range is not where a standard GPT has them
/// ([`metadata_zones`]). The block driver refuses writes to those zones outside the install
/// boot, so such a table could not be kept consistent: it is served read-only.
pub const NONSTANDARD: u8 = 32;
/// MBR only: the chain of logical partitions is damaged, so the ones after the damage are not
/// listed (what was found before it is).
pub const LOGICAL_DAMAGED: u8 = 64;
/// MBR only: there are more logical partitions than are listed: more than [`MAX_LOGICAL`], or a
/// second extended partition.
pub const LOGICAL_MORE: u8 = 128;

/// The text of the MBR status bits, for the driver's log line and every listing.
pub const MBR_PROBLEMS: [(u8, &str); 2] = [
    (
        LOGICAL_DAMAGED,
        "the list of logical partitions is damaged, some may be missing here",
    ),
    (
        LOGICAL_MORE,
        "there are more logical partitions than are listed here",
    ),
];

/// Whether a partition's type allows the FAT/exFAT write endpoint (`block-fat`) to open it:
/// GPT Microsoft basic data (`gpt` = its type GUID), or MBR FAT12/16/32 or 0x07 (exFAT shares
/// it with NTFS; the boot sector decides, [`fat_boot_sector`]). Never the EFI system partition
/// (GPT or MBR 0xEF): Windows' and other systems' boot files live there, and only the installer
/// writes Toren's.
pub fn fat_type(gpt: Option<&Guid>, mbr: u8) -> bool {
    match gpt {
        Some(kind) => *kind == MS_BASIC_DATA,
        None => matches!(mbr, 0x01 | 0x04 | 0x06 | 0x07 | 0x0b | 0x0c | 0x0e),
    }
}

/// Whether a partition's first sector (512 bytes or more) is a FAT12/16/32 or exFAT boot
/// sector: the exFAT name, or a FAT BIOS parameter block that makes sense (the checks Linux's
/// `vfat` makes, as `foreign-fs`'s probe). NTFS, BitLocker and anything else are refused.
pub fn fat_boot_sector(b: &[u8]) -> bool {
    if b.len() < 512 {
        return false;
    }
    if &b[3..11] == b"EXFAT   " {
        return b[510] == 0x55 && b[511] == 0xAA;
    }
    if &b[3..11] == b"NTFS    " || &b[3..11] == b"-FVE-FS-" {
        return false;
    }
    let le16 = |at: usize| u16::from_le_bytes([b[at], b[at + 1]]);
    let jump = (b[0] == 0xEB && b[2] == 0x90) || b[0] == 0xE9;
    jump && b[510] == 0x55
        && b[511] == 0xAA
        && matches!(le16(11), 512 | 1024 | 2048 | 4096)
        && b[13].is_power_of_two()
        && le16(14) != 0
        && (1..=4).contains(&b[16])
        && (b[21] == 0xF0 || b[21] >= 0xF8)
}

/// Bytes of a standard GPT entry array (128 entries of 128 bytes).
pub const STANDARD_ARRAY: u64 = 16384;

/// The two GPT metadata zones of a disk of `sectors` sectors of `size` bytes: sectors
/// `0..head_end` (protective MBR, primary header, a standard entry array) and
/// `tail_start..sectors` (a standard backup entry array and the backup header). Outside the
/// install boot (and the blank virtual test disk) the block drivers refuse every write there,
/// so the partition server cannot change the partition table in normal use
/// (`../disk-serve.rs` computes the same zones; docs/STORAGE_DRIVERS.md "Partition layer").
pub fn metadata_zones(size: u64, sectors: u64) -> (u64, u64) {
    let array = STANDARD_ARRAY.div_ceil(size.max(1));
    (2 + array, sectors.saturating_sub(1 + array))
}

/// Logical partitions listed from an MBR extended partition (its EBR chain). A chain with more
/// ends the listing there, with [`LOGICAL_MORE`] set.
pub const MAX_LOGICAL: usize = 16;
/// [`Table::mbr`] slots: the four primary entries, then the logical partitions. Partition
/// number = slot + 1, so the first logical partition is number 5, as in Linux.
pub const MBR_SLOTS: usize = 4 + MAX_LOGICAL;

/// Whether an MBR type byte marks an extended partition (a container of logical ones).
pub fn mbr_extended(kind: u8) -> bool {
    matches!(kind, 0x05 | 0x0f | 0x85)
}

/// One MBR partition entry.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct MbrEntry {
    pub kind: u8,
    pub first: u64,
    pub sectors: u64,
}

/// A parsed table.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Table {
    pub kind: Kind,
    pub status: u8,
    /// The header in use (the primary unless it is damaged).
    pub entries_lba: u64,
    pub entry_size: u32,
    pub slots: u32,
    /// Used entries.
    pub used: u32,
    /// The first Toren TFS entry: slot (0-based), first and last LBA.
    pub toren: Option<(u32, u64, u64)>,
    /// Toren TFS entries in all.
    pub toren_count: u32,
    /// The checksum of the entry array, to see whether a table is still the one that was shown.
    pub crc: u32,
    /// The four primary MBR entries, then the logical partitions of the first extended one
    /// (`Kind::Mbr` only; `MBR_SLOTS`). Unused slots have `kind` 0.
    pub mbr: [MbrEntry; MBR_SLOTS],
}

impl Table {
    /// No table read yet.
    pub const fn none() -> Table {
        Table::new(Kind::None)
    }

    const fn new(kind: Kind) -> Table {
        Table {
            kind,
            status: 0,
            entries_lba: 0,
            entry_size: 0,
            slots: 0,
            used: 0,
            toren: None,
            toren_count: 0,
            crc: 0,
            mbr: [MbrEntry {
                kind: 0,
                first: 0,
                sectors: 0,
            }; MBR_SLOTS],
        }
    }

    /// Whether a partition on this table may be written: both headers and the protective MBR
    /// are valid and agree. Anything less is served read-only.
    ///
    /// A table made for a smaller disk ([`BACKUP_MOVED`] alone, e.g. the hardware test image on
    /// a bigger USB stick, or the Raspberry Pi's on a bigger memory card) is fine too. Such
    /// writes stay inside the partition, which lies inside the primary's usable range, so the
    /// table itself is never touched; Linux and Windows treat this case the same (a warning,
    /// the partitions usable).
    pub fn writable(&self) -> bool {
        self.kind == Kind::Gpt && self.status & !BACKUP_MOVED == 0
    }
}

/// A disk as the parser sees it.
pub trait Sectors {
    fn sector_size(&self) -> u64;
    fn sectors(&self) -> u64;
    /// Read `buf.len() / sector_size` whole sectors from `lba`.
    fn read(&mut self, lba: u64, buf: &mut [u8]) -> Result<(), &'static str>;
    /// Write `buf.len() / sector_size` whole sectors to `lba`.
    fn write(&mut self, lba: u64, buf: &[u8]) -> Result<(), &'static str>;
}

/// CRC-32 (IEEE 802.3, the one GPT uses), continued over `data`. Start with `!0`, finish with
/// `!`.
pub fn crc32_update(mut crc: u32, data: &[u8]) -> u32 {
    for &byte in data {
        crc ^= u32::from(byte);
        for _ in 0..8 {
            crc = (crc >> 1) ^ (0xEDB8_8320 & (crc & 1).wrapping_neg());
        }
    }
    crc
}

pub fn crc32(data: &[u8]) -> u32 {
    !crc32_update(!0, data)
}

fn u16_at(b: &[u8], at: usize) -> u16 {
    u16::from_le_bytes([b[at], b[at + 1]])
}
fn u32_at(b: &[u8], at: usize) -> u32 {
    u32::from_le_bytes([b[at], b[at + 1], b[at + 2], b[at + 3]])
}
fn u64_at(b: &[u8], at: usize) -> u64 {
    let mut v = [0; 8];
    v.copy_from_slice(&b[at..at + 8]);
    u64::from_le_bytes(v)
}

/// A header that passed every check, with its entry array's facts.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct Header {
    alternate: u64,
    first_usable: u64,
    last_usable: u64,
    disk_guid: Guid,
    entries_lba: u64,
    slots: u32,
    entry_size: u32,
    entries_crc: u32,
    used: u32,
    toren: Option<(u32, u64, u64)>,
    toren_count: u32,
}

impl Header {
    /// The size of the entry array.
    fn array_bytes(&self) -> u64 {
        u64::from(self.slots) * u64::from(self.entry_size)
    }

    /// Both headers describe a table of the same shape on the same disk, whatever is in it.
    fn same_shape(&self, other: &Header) -> bool {
        self.first_usable == other.first_usable
            && self.last_usable == other.last_usable
            && self.disk_guid == other.disk_guid
            && self.slots == other.slots
            && self.entry_size == other.entry_size
    }

    /// Both headers describe the same table.
    fn agrees(&self, other: &Header) -> bool {
        self.same_shape(other) && self.entries_crc == other.entries_crc
    }
}

/// The sector buffer for one sector of `dev`.
fn sector<'a>(
    dev: &impl Sectors,
    buf: &'a mut [u8; MAX_SECTOR],
) -> Result<&'a mut [u8], &'static str> {
    let size = dev.sector_size();
    if !(512..=MAX_SECTOR as u64).contains(&size) || !size.is_power_of_two() {
        return Err("unsupported sector size");
    }
    Ok(&mut buf[..size as usize])
}

/// Read and check the header in sector `at`, without its entry array (`used` and `toren` stay
/// empty). `Ok(None)`: not a valid header. `Err`: the disk failed to read.
fn head(
    dev: &mut impl Sectors,
    buf: &mut [u8; MAX_SECTOR],
    at: u64,
) -> Result<Option<Header>, &'static str> {
    let sectors = dev.sectors();
    let size = dev.sector_size();
    let b = sector(dev, buf)?;
    dev.read(at, b)?;
    if &b[..8] != b"EFI PART" || u16_at(b, 10) != 1 {
        return Ok(None);
    }
    let header_size = u32_at(b, 12) as usize;
    if header_size < 92 || header_size > b.len() {
        return Ok(None);
    }
    let crc = !crc32_update(crc32_update(!0, &b[..16]), &[0; 4]);
    let crc = !crc32_update(!crc, &b[20..header_size]);
    if crc != u32_at(b, 16) || u64_at(b, 24) != at {
        return Ok(None);
    }
    let mut disk_guid = [0; 16];
    disk_guid.copy_from_slice(&b[56..72]);
    let h = Header {
        alternate: u64_at(b, 32),
        first_usable: u64_at(b, 40),
        last_usable: u64_at(b, 48),
        disk_guid,
        entries_lba: u64_at(b, 72),
        slots: u32_at(b, 80),
        entry_size: u32_at(b, 84),
        entries_crc: u32_at(b, 88),
        used: 0,
        toren: None,
        toren_count: 0,
    };
    // The usable range lies on the disk, after LBA 1 and before the last LBA.
    if h.first_usable < 2 || h.first_usable > h.last_usable || h.last_usable >= sectors - 1 {
        return Ok(None);
    }
    // Entries: at least 128 bytes, a power of two, never across a sector boundary.
    let entry = u64::from(h.entry_size);
    if entry < ENTRY as u64 || !entry.is_power_of_two() || entry > size || h.slots == 0 {
        return Ok(None);
    }
    let Some(bytes) = u64::from(h.slots)
        .checked_mul(entry)
        .filter(|&b| b <= MAX_ARRAY)
    else {
        return Ok(None);
    };
    let array_sectors = bytes.div_ceil(size);
    // The array lies outside the usable range, off LBA 0 and off its own header.
    let Some(array_end) = h.entries_lba.checked_add(array_sectors) else {
        return Ok(None);
    };
    let outside = array_end <= h.first_usable || h.entries_lba > h.last_usable;
    if h.entries_lba < 1
        || array_end > sectors
        || !outside
        || (h.entries_lba..array_end).contains(&at)
    {
        return Ok(None);
    }
    Ok(Some(h))
}

/// Read and check the header in sector `at` and its entry array. `Ok(None)`: not a valid
/// header. `Err`: the disk failed to read.
fn header(
    dev: &mut impl Sectors,
    buf: &mut [u8; MAX_SECTOR],
    at: u64,
) -> Result<Option<Header>, &'static str> {
    let Some(mut h) = head(dev, buf, at)? else {
        return Ok(None);
    };
    let size = dev.sector_size();
    // `head` has bounded both.
    let bytes = h.array_bytes();
    let array_end = h.entries_lba + bytes.div_ceil(size);
    // The array: CRC over exactly `bytes`, used entries checked one by one. `ranges` holds the
    // used ones for the overlap check.
    let mut ranges = [(0u64, 0u64); MAX_USED];
    let mut crc = !0;
    let mut left = bytes;
    let mut slot = 0u32;
    for lba in h.entries_lba..array_end {
        let b = sector(dev, buf)?;
        dev.read(lba, b)?;
        let take = left.min(size) as usize;
        crc = crc32_update(crc, &b[..take]);
        left -= take as u64;
        for e in b[..take].chunks_exact(h.entry_size as usize) {
            let this = slot;
            slot += 1;
            if e[..16].iter().all(|&x| x == 0) {
                continue;
            }
            let (first, last) = (u64_at(e, 32), u64_at(e, 40));
            if first > last || first < h.first_usable || last > h.last_usable {
                return Ok(None);
            }
            if h.used as usize == MAX_USED {
                return Ok(None);
            }
            if ranges[..h.used as usize]
                .iter()
                .any(|&(f, l)| first <= l && f <= last)
            {
                return Ok(None);
            }
            ranges[h.used as usize] = (first, last);
            h.used += 1;
            if e[..16] == TOREN_TFS {
                h.toren_count += 1;
                if h.toren.is_none() {
                    h.toren = Some((this, first, last));
                }
            }
        }
    }
    if !crc != h.entries_crc {
        return Ok(None);
    }
    Ok(Some(h))
}

/// Read the disk's partition table: protective MBR, primary header and array, backup header
/// and array. `Err` only when the disk failed to read.
#[cfg(test)]
pub fn read(dev: &mut impl Sectors) -> Result<Table, &'static str> {
    read_with(dev, &mut [0u8; MAX_SECTOR])
}

/// [`read`] with the caller's sector buffer: the drivers' stack (16 KiB) has no room for one
/// more.
pub fn read_with(
    dev: &mut impl Sectors,
    buf: &mut [u8; MAX_SECTOR],
) -> Result<Table, &'static str> {
    let sectors = dev.sectors();
    let b = sector(dev, buf)?;
    if sectors < 3 {
        return Ok(Table::new(Kind::None));
    }
    dev.read(0, b)?;
    let signature = b[510] == 0x55 && b[511] == 0xAA;
    let mut mbr = [MbrEntry::default(); 4];
    for (i, m) in mbr.iter_mut().enumerate() {
        let e = &b[446 + 16 * i..462 + 16 * i];
        *m = MbrEntry {
            kind: e[4],
            first: u64::from(u32_at(e, 8)),
            sectors: u64::from(u32_at(e, 12)),
        };
    }
    let protective = signature && mbr.iter().any(|m| m.kind == 0xEE);
    let last = sectors - 1;
    let primary = header(dev, buf, 1)?;
    let backup_at = match &primary {
        Some(p) if p.alternate > p.last_usable && p.alternate <= last => p.alternate,
        _ => last,
    };
    let mut backup = header(dev, buf, backup_at)?;
    if backup.is_some_and(|b| b.alternate != 1) {
        backup = None;
    }
    let mut status = 0;
    if !protective {
        status |= NO_PROTECTIVE_MBR;
    }
    let used = match (&primary, &backup) {
        (Some(p), Some(b)) => {
            if !p.agrees(b) {
                status |= MISMATCH;
            }
            p
        }
        (Some(p), None) => {
            status |= BACKUP_BAD;
            p
        }
        (None, Some(b)) => {
            status |= PRIMARY_BAD;
            b
        }
        (None, None) => {
            let b = sector(dev, buf)?;
            let mut gpt_signature = false;
            for lba in [1, last] {
                dev.read(lba, b)?;
                gpt_signature |= &b[..8] == b"EFI PART";
            }
            return Ok(if protective || gpt_signature {
                Table::new(Kind::Damaged(
                    "no valid GPT header with a valid entry array",
                ))
            } else if signature {
                // Built in place: a second copy of the entries would cost the drivers' small
                // stacks (16 KiB) another half KiB.
                let mut table = Table::new(Kind::Mbr);
                table.mbr[..4].copy_from_slice(&mbr);
                table.status = logical(dev, buf, &mut table.mbr)?;
                table.used = table.mbr.iter().filter(|m| m.kind != 0).count() as u32;
                table
            } else {
                Table::new(Kind::None)
            });
        }
    };
    if backup.is_some() && backup_at != last {
        status |= BACKUP_MOVED;
    }
    let size = dev.sector_size();
    // A table written for a smaller disk (an image copied whole to a bigger USB stick) is
    // judged against the disk it was made for: its backup header's sector + 1. The usable
    // range then still ends before that backup array, so partitions never reach it.
    let made_for = if status & BACKUP_MOVED != 0 {
        backup_at + 1
    } else {
        sectors
    };
    let (head_end, tail_start) = metadata_zones(size, made_for);
    let zoned = |from: u64, to: u64| to <= head_end || (from >= tail_start && to <= made_for);
    let standard = |h: &Header, at: u64| {
        // The header's own checks already bounded these sums by the disk's size.
        let array = (u64::from(h.slots) * u64::from(h.entry_size)).div_ceil(size);
        zoned(at, at + 1)
            && zoned(h.entries_lba, h.entries_lba + array)
            && h.first_usable >= head_end
            && h.last_usable < tail_start
    };
    if primary.as_ref().is_some_and(|p| !standard(p, 1))
        || backup.as_ref().is_some_and(|b| !standard(b, backup_at))
    {
        status |= NONSTANDARD;
    }
    Ok(Table {
        kind: Kind::Gpt,
        status,
        entries_lba: used.entries_lba,
        entry_size: used.entry_size,
        slots: used.slots,
        used: used.used,
        toren: used.toren,
        toren_count: used.toren_count,
        crc: used.entries_crc,
        mbr: [MbrEntry::default(); MBR_SLOTS],
    })
}

/// Follow the EBR chain of the first extended partition among the primary entries and add its
/// logical partitions to `mbr[4..]`. Every EBR and every logical partition must lie inside the
/// extended partition, and each next EBR must come after the current one, so a damaged or
/// looping chain ends the listing (what was found before stays). Returns the status bits that
/// say what is missing ([`LOGICAL_DAMAGED`], [`LOGICAL_MORE`]). `Err` only when the disk failed
/// to read.
fn logical(
    dev: &mut impl Sectors,
    buf: &mut [u8; MAX_SECTOR],
    mbr: &mut [MbrEntry; MBR_SLOTS],
) -> Result<u8, &'static str> {
    let mut extended = mbr[..4].iter().filter(|m| mbr_extended(m.kind)).copied();
    let Some(ext) = extended.next() else {
        return Ok(0);
    };
    let status = if extended.next().is_some() {
        LOGICAL_MORE
    } else {
        0
    };
    let base = ext.first;
    let Some(end) = base
        .checked_add(ext.sectors)
        .filter(|&end| base > 0 && end > base && end <= dev.sectors())
    else {
        return Ok(status | LOGICAL_DAMAGED);
    };
    let mut at = base;
    let mut slot = 4;
    // Each EBR holds at most one logical partition; empty links are allowed but bounded.
    for _ in 0..MAX_LOGICAL * 4 {
        let b = sector(dev, buf)?;
        dev.read(at, b)?;
        if b[510] != 0x55 || b[511] != 0xAA {
            return Ok(status | LOGICAL_DAMAGED);
        }
        let (e, next) = (&b[446..462], &b[462..478]);
        let (kind, start, sectors) = (e[4], u64::from(u32_at(e, 8)), u64::from(u32_at(e, 12)));
        if kind != 0 && sectors != 0 {
            // Relative to this EBR, after it.
            let first = at.checked_add(start).filter(|_| start != 0);
            let Some(first) = first.filter(|&f| f.checked_add(sectors).is_some_and(|e| e <= end))
            else {
                return Ok(status | LOGICAL_DAMAGED);
            };
            if slot == MBR_SLOTS {
                return Ok(status | LOGICAL_MORE);
            }
            mbr[slot] = MbrEntry {
                kind,
                first,
                sectors,
            };
            slot += 1;
        }
        // The next EBR: relative to the extended partition's start.
        let link = u64::from(u32_at(next, 8));
        if next[4] == 0 || link == 0 {
            return Ok(status);
        }
        match base.checked_add(link) {
            Some(n) if mbr_extended(next[4]) && n > at && n < end => at = n,
            _ => return Ok(status | LOGICAL_DAMAGED),
        }
    }
    // A chain of (almost only) empty links: given up, not read to its end.
    Ok(status | LOGICAL_MORE)
}

/// One used entry, as read again for a listing.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Entry {
    /// Slot in the array, 0-based.
    pub slot: u32,
    pub kind: Guid,
    /// The partition's own GUID.
    pub guid: Guid,
    pub first: u64,
    pub last: u64,
    pub attributes: u64,
    /// UTF-16LE, zero-padded.
    pub name: [u8; 72],
}

/// Visit the used entries of a [`Kind::Gpt`] table, from the `from`th (0-based) on, reading the
/// array again with `buf` as the sector buffer, until `visit` returns `false`. The array was
/// checked by [`read`]; this only lists it.
pub fn entries(
    dev: &mut impl Sectors,
    table: &Table,
    from: u32,
    buf: &mut [u8; MAX_SECTOR],
    mut visit: impl FnMut(&Entry) -> bool,
) -> Result<(), &'static str> {
    if table.kind != Kind::Gpt || from >= table.used {
        return Ok(());
    }
    let size = dev.sector_size();
    let per_sector = (size / u64::from(table.entry_size)) as u32;
    let mut seen = 0;
    let mut slot = 0;
    let mut lba = table.entries_lba;
    while slot < table.slots {
        let b = sector(dev, buf)?;
        dev.read(lba, b)?;
        let here = per_sector.min(table.slots - slot) as usize;
        for e in b.chunks_exact(table.entry_size as usize).take(here) {
            let this = slot;
            slot += 1;
            if e[..16].iter().all(|&x| x == 0) {
                continue;
            }
            seen += 1;
            if seen <= from {
                continue;
            }
            let mut entry = Entry {
                slot: this,
                kind: [0; 16],
                guid: [0; 16],
                first: u64_at(e, 32),
                last: u64_at(e, 40),
                attributes: u64_at(e, 48),
                name: [0; 72],
            };
            entry.kind.copy_from_slice(&e[..16]);
            entry.guid.copy_from_slice(&e[16..32]);
            entry.name.copy_from_slice(&e[56..128]);
            if !visit(&entry) {
                return Ok(());
            }
        }
        lba += 1;
    }
    Ok(())
}

/// Where [`create`] puts the Toren partition on a disk of `sectors` sectors of `size` bytes:
/// first and last LBA, or `None` when the disk is too small.
pub fn new_partition(size: u64, sectors: u64) -> Option<(u64, u64)> {
    let array = u64::from(NEW_SLOTS) * ENTRY as u64 / size;
    let first_usable = 2 + array;
    let last_usable = sectors.checked_sub(2 + array)?;
    let first = (first_usable * size).div_ceil(ALIGN) * ALIGN / size;
    let end = (last_usable + 1) * size / ALIGN * ALIGN / size;
    (end > first).then(|| (first, end - 1))
}

/// Write a new GPT with one Toren TFS partition over the whole usable range (1 MiB aligned).
/// Only for a virtual test disk: the caller has checked that the disk is blank or carries the
/// scratch marker. See [`write_table`] for the write order.
pub fn create(
    dev: &mut impl Sectors,
    disk_guid: Guid,
    part_guid: Guid,
) -> Result<(u64, u64), &'static str> {
    let size = dev.sector_size();
    let (first, last) =
        new_partition(size, dev.sectors()).ok_or("disk too small for a partition")?;
    write_table(
        dev,
        disk_guid,
        &[NewEntry {
            kind: TOREN_TFS,
            guid: part_guid,
            first,
            last,
            name: "Toren TFS",
        }],
    )?;
    Ok((first, last))
}

/// The smallest Toren partition the installer accepts.
pub const MIN_TOREN_BYTES: u64 = 1 << 30;
/// The EFI system partition of the one-system layout, which the installer made until ADR-0058
/// step 2. `update` converts it.
pub const OLD_ESP_BYTES: u64 = 256 << 20;
/// A new installation: the EFI system partition (the "selector") and each system slot.
const NEW_SIZES: (u64, u64) = (64 << 20, 256 << 20);
/// The same after a conversion: everything lies in the old EFI system partition.
const CONVERTED_SIZES: (u64, u64) = (36 << 20, 110 << 20);
/// GPT slots (0-based) of the partitions. The Toren partition keeps the one it had in the old
/// layout, and the system slots come after it.
pub const ESP_ENTRY: u32 = 0;
pub const TOREN_ENTRY: u32 = 1;
/// The entry of slot A; slot B's is the next one.
pub const SLOT_ENTRY: u32 = 2;

/// First and last LBA.
pub type Range = (u64, u64);

/// Where the partitions of an installed disk are, all 1 MiB aligned: on the disk come the EFI
/// system partition, slot A, slot B and the Toren partition.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Layout {
    pub esp: Range,
    pub toren: Range,
    /// The two system slots; `None` in the old layout.
    pub slots: Option<[Range; 2]>,
    /// Right after the Toren partition, if there is one.
    pub swap: Option<Range>,
}

impl Layout {
    /// The last sector of all of them.
    pub fn last(&self) -> u64 {
        self.swap.unwrap_or(self.toren).1
    }

    /// The same with `bytes` of the Toren partition, whole MiB, for swapping instead. Without, if the Toren partition would be too small.
    pub fn with_swap(self, size: u64, bytes: u64) -> Layout {
        let sectors = bytes / ALIGN * ALIGN / size;
        let (first, last) = self.toren;
        match (last + 1 - first).checked_sub(sectors) {
            Some(left) if sectors > 0 && left * size >= MIN_TOREN_BYTES => Layout {
                toren: (first, last - sectors),
                swap: Some((last + 1 - sectors, last)),
                ..self
            },
            _ => self,
        }
    }
}

/// How much of `place` bytes on a disk the installer takes for swapping on a computer with `memory` bytes (ADR-0039): twice the
/// memory below 2 GiB, as much as the memory up to 16 GiB, and not more than an eighth of the place.
pub fn swap_bytes(memory: u64, place: u64) -> u64 {
    const GIB: u64 = 1 << 30;
    let wanted = if memory < 2 * GIB { 2 * memory } else { memory };
    wanted.min(16 * GIB).min(place / 8) / ALIGN * ALIGN
}

/// The partitions in `area`, one after the other. The area is 1 MiB aligned.
fn layout(size: u64, (first, last): Range, esp: u64, slot: Option<u64>) -> Option<Layout> {
    let mut at = first;
    let mut take = |bytes: u64| {
        let range = (at, at.checked_add(bytes / size)?.checked_sub(1)?);
        at = range.1.checked_add(1)?;
        Some(range)
    };
    let esp = take(esp)?;
    let slots = match slot {
        Some(slot) => Some([take(slot)?, take(slot)?]),
        None => None,
    };
    let toren_bytes = last.checked_add(1)?.checked_sub(at)?.checked_mul(size)?;
    (toren_bytes >= MIN_TOREN_BYTES).then_some(Layout {
        esp,
        toren: (at, last),
        slots,
        swap: None,
    })
}

/// The layout the installer gives a disk of `sectors` sectors of `size` bytes: the selector and
/// the two slots from the first aligned MiB, then the Toren partition over the rest of the usable
/// range. `None` when the Toren partition would be smaller than [`MIN_TOREN_BYTES`].
pub fn install_layout(size: u64, sectors: u64) -> Option<Layout> {
    layout_in(size, new_partition(size, sectors)?)
}

/// The same in a part of a disk: `area` is the first and last LBA of 1 MiB aligned space that
/// nothing else uses.
pub fn layout_in(size: u64, area: Range) -> Option<Layout> {
    layout(size, area, NEW_SIZES.0, Some(NEW_SIZES.1))
}

/// The layout the installer made before the slots: one system in the EFI system partition.
pub fn old_layout(size: u64, sectors: u64) -> Option<Layout> {
    layout(size, new_partition(size, sectors)?, OLD_ESP_BYTES, None)
}

/// [`old_layout`] after its conversion. The Toren partition is the same.
pub fn converted_layout(size: u64, sectors: u64) -> Option<Layout> {
    let area = new_partition(size, sectors)?;
    layout(size, area, CONVERTED_SIZES.0, Some(CONVERTED_SIZES.1))
}

/// The layout of a disk the installer made or `update` converted, read again with `buf` as the
/// sector buffer. `None` for any other disk: an update writes only to partitions it knows
/// completely (ADR-0058). Two shapes count:
///
/// - The start partition, slot A, slot B and the only Toren partition, one right after the other,
///   with the sizes of a new or a converted installation. They may lie anywhere among other
///   partitions, and have any numbers.
/// - The layout before the slots, which has the disk for itself.
///
/// The table may be damaged in the ways an interrupted [`convert`] leaves it ([`CONVERT_STATUS`]),
/// but only on a disk that `convert` works on: the caller looks at [`Table::status`].
pub fn installed_layout(
    dev: &mut impl Sectors,
    table: &Table,
    buf: &mut [u8; MAX_SECTOR],
) -> Result<Option<Layout>, &'static str> {
    if table.kind != Kind::Gpt || table.status & !CONVERT_STATUS != 0 || table.toren_count != 1 {
        return Ok(None);
    }
    let Some((toren_slot, first, last)) = table.toren else {
        return Ok(None);
    };
    let toren = (first, last);
    let (size, sectors) = (dev.sector_size(), dev.sectors());
    let old = old_layout(size, sectors);
    let mut is_old = false;
    let mut slots = [None; 2];
    let mut slot_count = 0usize;
    let mut swap = None;
    entries(dev, table, 0, buf, |e| {
        let range = (e.first, e.last);
        if e.kind == TOREN_SWAP && e.first == last + 1 {
            swap = Some(range);
        }
        if e.kind == TOREN_SLOT {
            if let Some(place) = slots.get_mut(slot_count) {
                *place = Some(range);
            }
            slot_count += 1;
        }
        is_old |=
            e.slot == ESP_ENTRY && e.kind == EFI_SYSTEM && old.is_some_and(|o| o.esp == range);
        true
    })?;
    if is_old && old.is_some_and(|o| o.toren == toren) && table.used == 2 {
        return Ok(old.filter(|_| toren_slot == TOREN_ENTRY));
    }
    let [Some(mut a), Some(mut b)] = slots else {
        return Ok(None);
    };
    if slot_count != 2 {
        return Ok(None);
    }
    if a.0 > b.0 {
        core::mem::swap(&mut a, &mut b);
    }
    let mut esp = None;
    entries(dev, table, 0, buf, |e| {
        if e.kind == EFI_SYSTEM && e.last + 1 == a.0 {
            esp = Some((e.first, e.last));
        }
        esp.is_none()
    })?;
    let Some(esp) = esp else {
        return Ok(None);
    };
    let found = Layout {
        esp,
        toren,
        slots: Some([a, b]),
        swap: None,
    };
    let area = (esp.0, toren.1);
    let aligned = (esp.0 * size).is_multiple_of(ALIGN);
    let known = [NEW_SIZES, CONVERTED_SIZES]
        .into_iter()
        .any(|(esp, slot)| layout(size, area, esp, Some(slot)) == Some(found));
    let sound = table.status == 0 || converted_layout(size, sectors) == Some(found);
    Ok((aligned && known && sound).then_some(Layout { swap, ..found }))
}

/// The table status bits an interrupted [`convert`] can leave.
pub const CONVERT_STATUS: u8 = PRIMARY_BAD | BACKUP_BAD | MISMATCH;

/// Convert the table of a disk with the old layout to [`converted_layout`]: the EFI system
/// partition gets shorter and the two slots (with the GUIDs `slots`) get its freed space. The
/// disk's GUID and the Toren partition's whole entry are kept as they are, byte for byte.
///
/// One of the two copies of the table is always valid: a damaged one is written first, then
/// `flush`, then the other one, then `flush`. Interrupted at any point, it can be done again, also
/// on a table that is already converted. The protective MBR is not written. The caller has
/// checked the disk with [`installed_layout`].
pub fn convert<D: Sectors>(
    dev: &mut D,
    slots: [Guid; 2],
    mut flush: impl FnMut(&mut D) -> Result<(), &'static str>,
) -> Result<(), &'static str> {
    const CHANGED: &str = "the partition table changed since it was read";
    let size = dev.sector_size();
    let layout = converted_layout(size, dev.sectors()).ok_or("disk too small")?;
    let [a, b] = layout.slots.ok_or("no slots")?;
    let mut buf = [0u8; MAX_SECTOR];
    let last = dev.sectors() - 1;
    let primary = header(dev, &mut buf, 1)?;
    let backup = header(dev, &mut buf, last)?;
    let good = primary.or(backup).ok_or(CHANGED)?;
    if u64::from(good.entry_size) != ENTRY as u64
        || good.toren != Some((TOREN_ENTRY, layout.toren.0, layout.toren.1))
    {
        return Err(CHANGED);
    }
    // The first two entries, in the array's first sector (512 bytes hold four).
    dev.read(good.entries_lba, sector(dev, &mut buf)?)?;
    let mut raw = [[0u8; ENTRY]; 4];
    raw[0].copy_from_slice(&buf[..ENTRY]);
    raw[1].copy_from_slice(&buf[ENTRY..2 * ENTRY]);
    if raw[0][..16] != EFI_SYSTEM || u64_at(&raw[0], 32) != layout.esp.0 {
        return Err(CHANGED);
    }
    raw[0][40..48].copy_from_slice(&layout.esp.1.to_le_bytes());
    for (entry, ((first, last), (guid, name))) in raw[2..]
        .iter_mut()
        .zip([a, b].into_iter().zip(slots.into_iter().zip(SLOT_NAMES)))
    {
        *entry = NewEntry {
            kind: TOREN_SLOT,
            guid,
            first,
            last,
            name,
        }
        .raw();
    }
    let entries = |slot: usize| raw.get(slot).copied().unwrap_or([0; ENTRY]);
    let order = if primary.is_some() {
        [Side::Backup, Side::Primary]
    } else {
        [Side::Primary, Side::Backup]
    };
    for copy in order {
        write_copy(dev, &mut buf, copy, good.disk_guid, &entries)?;
        flush(dev)?;
    }
    Ok(())
}

/// How many partitions an installation has at most.
pub const PARTS: usize = 5;

/// Free space that Toren can be installed in, beside the partitions of an intact table.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Room {
    /// The largest free space, or the one that was asked for, 1 MiB aligned.
    pub area: Range,
    /// Free places in the entry array, 0-based, for the start partition, the Toren partition,
    /// slot A, slot B and the swap partition.
    pub entries: [u32; 5],
}

/// Why there is no [`Room`].
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum NoRoom {
    /// No partition table that partitions can be added to (none at all, or an MBR).
    NoGpt,
    /// The table is damaged or not a usual one. It is not repaired and nothing is added to it.
    NotIntact,
    /// Toren is on the disk already.
    Installed,
    /// The entry array is full.
    Full,
    /// The largest free space is too small.
    Small,
}

/// The free spaces between the partitions `used`, 1 MiB aligned, in no order.
fn spaces(size: u64, usable: Range, used: &[Range]) -> impl Iterator<Item = Range> {
    // One begins where the usable range or a partition's end is, and goes up to the next partition.
    let starts = used.iter().map(|&(_, last)| last + 1);
    core::iter::once(usable.0)
        .chain(starts)
        .filter(|&start| !used.iter().any(|&(f, l)| f <= start && start <= l))
        .filter_map(move |start| {
            let ends = used.iter().map(|&(first, _)| first);
            let end = ends
                .filter(|&first| first > start)
                .fold(usable.1 + 1, u64::min);
            // On the disk, so no overflow in bytes.
            let from = (start * size).div_ceil(ALIGN) * ALIGN / size;
            let to = end * size / ALIGN * ALIGN / size;
            (to > from).then(|| (from, to - 1))
        })
}

/// The largest free space on a disk with other systems. Reads the table again, and nothing is
/// written. The caller has dealt with a table that a cut-off [`add`] left ([`half_added`]):
/// `status` is ignored for the bits that it can leave when `half` is set. With `from`, not the largest
/// but what is free from that sector on.
#[inline(never)] // the list of partitions is 2 KiB, on a small stack
pub fn room(
    dev: &mut impl Sectors,
    table: &Table,
    half: bool,
    from: Option<u64>,
    buf: &mut [u8; MAX_SECTOR],
) -> Result<Result<Room, NoRoom>, &'static str> {
    match table.kind {
        Kind::Gpt => {}
        Kind::None | Kind::Mbr => return Ok(Err(NoRoom::NoGpt)),
        Kind::Damaged(_) => return Ok(Err(NoRoom::NotIntact)),
    }
    let ignored = if half { CONVERT_STATUS } else { 0 };
    if table.status & !ignored != 0 {
        return Ok(Err(NoRoom::NotIntact));
    }
    let size = dev.sector_size();
    let last_lba = dev.sectors() - 1;
    // The usable range is in both headers; the array's place says which one is in use.
    let at = if table.status & PRIMARY_BAD != 0 {
        last_lba
    } else {
        1
    };
    let Some(head) = head(dev, buf, at)? else {
        return Ok(Err(NoRoom::NotIntact));
    };
    let mut used = [(0u64, 0u64); MAX_USED];
    let mut count = 0usize;
    let mut toren = false;
    let mut free = [0u32; PARTS];
    let mut free_count = 0usize;
    let mut next = 0u32;
    entries(dev, table, 0, buf, |e| {
        while next < e.slot && free_count < PARTS {
            free[free_count] = next;
            free_count += 1;
            next += 1;
        }
        next = e.slot + 1;
        toren |= e.kind == TOREN_TFS || e.kind == TOREN_SLOT;
        if let Some(place) = used.get_mut(count) {
            *place = (e.first, e.last);
            count += 1;
        }
        true
    })?;
    while next < table.slots && free_count < PARTS {
        free[free_count] = next;
        free_count += 1;
        next += 1;
    }
    if toren {
        return Ok(Err(NoRoom::Installed));
    }
    if free_count < PARTS {
        return Ok(Err(NoRoom::Full));
    }
    let used = &used[..count];
    let mut best: Option<Range> = None;
    for space in spaces(size, (head.first_usable, head.last_usable), used) {
        let space = match from {
            None => space,
            Some(at) if space.0 <= at && at < space.1 && (at * size).is_multiple_of(ALIGN) => {
                (at, space.1)
            }
            Some(_) => continue,
        };
        if best.is_none_or(|(f, l)| space.1 - space.0 > l - f) {
            best = Some(space);
        }
    }
    Ok(match best.filter(|&area| layout_in(size, area).is_some()) {
        Some(area) => Ok(Room {
            area,
            entries: free,
        }),
        None => Err(NoRoom::Small),
    })
}

/// Add the partitions of `layout` to the table of a disk with other systems (docs/INSTALLER.md,
/// mode B), in the free places of `room`, with the GUIDs `guids` (the order of [`Room::entries`]).
/// Every other entry, the disk's GUID and the shape of the table stay byte for byte. The protective
/// MBR is not written.
///
/// `table` is what the user was shown: a table that is not the same any more is refused before
/// anything is written. The backup copy is written first, then `flush`, then the primary, so one of
/// the two is always valid, and [`half_added`] knows a table that was cut off.
#[inline(never)] // its sector buffer must not sit in the caller's frame
pub fn add<D: Sectors>(
    dev: &mut D,
    table: &Table,
    room: &Room,
    layout: &Layout,
    guids: [Guid; PARTS],
    mut flush: impl FnMut(&mut D) -> Result<(), &'static str>,
) -> Result<(), &'static str> {
    const CHANGED: &str = "the partition table changed since it was read";
    let mut buf = [0u8; MAX_SECTOR];
    let now = read_with(dev, &mut buf)?;
    let still = self::room(dev, &now, false, Some(room.area.0), &mut buf)?;
    let inside = layout.esp.0 >= room.area.0 && layout.last() <= room.area.1;
    let asked = layout_in(dev.sector_size(), (layout.esp.0, layout.toren.1))
        .filter(|_| {
            layout
                .swap
                .is_none_or(|(first, last)| first == layout.toren.1 + 1 && last > first)
        })
        .map(|asked| Layout {
            swap: layout.swap,
            ..asked
        });
    if now != *table || still != Ok(*room) || !inside || asked != Some(*layout) {
        return Err(CHANGED);
    }
    let [a, b] = layout.slots.ok_or("no slots")?;
    let last = dev.sectors() - 1;
    let new = [
        (EFI_SYSTEM, layout.esp, "EFI system partition"),
        (TOREN_TFS, layout.toren, "Toren TFS"),
        (TOREN_SLOT, a, SLOT_NAMES[0]),
        (TOREN_SLOT, b, SLOT_NAMES[1]),
        (TOREN_SWAP, layout.swap.unwrap_or_default(), SWAP_NAME),
    ];
    let entry = |slot: u32| {
        let i = room.entries.iter().position(|&e| e == slot)?;
        if i == PARTS - 1 && layout.swap.is_none() {
            return None;
        }
        let (kind, (first, last), name) = new[i];
        Some(
            NewEntry {
                kind,
                guid: guids[i],
                first,
                last,
                name,
            }
            .raw(),
        )
    };
    copy_table(dev, &mut buf, 1, last, entry)?;
    flush(dev)?;
    copy_table(dev, &mut buf, last, 1, |_| None)?;
    flush(dev)
}

/// Write the copy of the table whose header is in sector `to` from the one in sector `from`, which
/// is valid, with the entries that `change` gives in place of theirs. First the array, then the
/// header. The copy that is written keeps its place, so its own header must be readable.
fn copy_table(
    dev: &mut impl Sectors,
    buf: &mut [u8; MAX_SECTOR],
    from: u64,
    to: u64,
    change: impl Fn(u32) -> Option<[u8; ENTRY]>,
) -> Result<(), &'static str> {
    const BAD: &str = "a copy of the partition table cannot be read";
    let source = header(dev, buf, from)?.ok_or(BAD)?;
    let target = head(dev, buf, to)?.ok_or(BAD)?;
    if !source.same_shape(&target) || source.alternate != to || target.alternate != from {
        return Err(BAD);
    }
    let size = dev.sector_size();
    let mut left = source.array_bytes();
    let mut crc = !0;
    let mut slot = 0u32;
    for i in 0..left.div_ceil(size) {
        let b = sector(dev, buf)?;
        dev.read(source.entries_lba + i, b)?;
        let take = left.min(size) as usize;
        left -= take as u64;
        for e in b[..take].chunks_exact_mut(source.entry_size as usize) {
            if let Some(new) = change(slot) {
                e.fill(0);
                e[..ENTRY].copy_from_slice(&new);
            }
            slot += 1;
        }
        crc = crc32_update(crc, &b[..take]);
        dev.write(target.entries_lba + i, b)?;
    }
    let b = sector(dev, buf)?;
    dev.read(from, b)?;
    let length = u32_at(b, 12) as usize;
    if !(92..=b.len()).contains(&length) {
        return Err(BAD);
    }
    b[16..20].fill(0);
    b[24..32].copy_from_slice(&to.to_le_bytes());
    b[32..40].copy_from_slice(&from.to_le_bytes());
    b[72..80].copy_from_slice(&target.entries_lba.to_le_bytes());
    b[88..92].copy_from_slice(&(!crc).to_le_bytes());
    let crc = crc32(&b[..length]);
    b[16..20].copy_from_slice(&crc.to_le_bytes());
    dev.write(to, b)
}

/// How a table that a cut-off [`add`] left is made whole again.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Half {
    /// Only the primary is valid, and it is the old table: the backup is written from it.
    Back,
    /// The backup is the whole new table, and the partitions were complete before it was written:
    /// the primary is written from it.
    Forward,
}

/// Whether the two copies of the table differ just as a cut-off [`add`] leaves them: both headers
/// can be read and agree on the shape, and the backup has the primary's entries plus nothing but
/// Toren's in places that are empty in the primary. `None` for every other damage, which is not
/// this program's to repair, and for an intact table.
#[inline(never)] // its sector buffer must not sit in the caller's frame
pub fn half_added(
    dev: &mut impl Sectors,
    table: &Table,
    buf: &mut [u8; MAX_SECTOR],
) -> Result<Option<Half>, &'static str> {
    if table.kind != Kind::Gpt || table.status == 0 || table.status & !CONVERT_STATUS != 0 {
        return Ok(None);
    }
    let last = dev.sectors() - 1;
    let (Some(p), Some(b)) = (head(dev, buf, 1)?, head(dev, buf, last)?) else {
        return Ok(None);
    };
    if !p.same_shape(&b) || p.alternate != last || b.alternate != 1 {
        return Ok(None);
    }
    let mut other = [0u8; MAX_SECTOR];
    let size = dev.sector_size();
    let mut left = p.array_bytes();
    let mut added = 0;
    for i in 0..left.div_ceil(size) {
        let old = sector(dev, buf)?;
        dev.read(p.entries_lba + i, old)?;
        let new = sector(dev, &mut other)?;
        dev.read(b.entries_lba + i, new)?;
        let take = left.min(size) as usize;
        left -= take as u64;
        let entry = p.entry_size as usize;
        for (o, n) in old[..take]
            .chunks_exact(entry)
            .zip(new[..take].chunks_exact(entry))
        {
            if o == n {
                continue;
            }
            let kinds = [EFI_SYSTEM, TOREN_TFS, TOREN_SLOT, TOREN_SWAP];
            if o.iter().any(|&x| x != 0) || !kinds.iter().any(|k| n[..16] == *k) {
                return Ok(None);
            }
            added += 1;
        }
    }
    if added > PARTS {
        return Ok(None);
    }
    if header(dev, buf, last)?.is_some_and(|b| b.toren.is_some()) {
        return Ok(Some(Half::Forward));
    }
    Ok(header(dev, buf, 1)?.map(|_| Half::Back))
}

/// Make a table whole that [`half_added`] knows.
#[inline(never)] // its sector buffer must not sit in the caller's frame
pub fn mend<D: Sectors>(
    dev: &mut D,
    half: Half,
    flush: impl FnOnce(&mut D) -> Result<(), &'static str>,
) -> Result<(), &'static str> {
    let mut buf = [0u8; MAX_SECTOR];
    let last = dev.sectors() - 1;
    let (from, to) = match half {
        Half::Back => (1, last),
        Half::Forward => (last, 1),
    };
    copy_table(dev, &mut buf, from, to, |_| None)?;
    flush(dev)
}

/// A change that a person asked for, of a disk's table that is intact.
#[derive(Clone, Copy, Debug)]
pub enum Edit<'a> {
    /// A new partition in a free space, 1 MiB aligned at both ends. It gets the first empty place.
    Create(NewEntry<'a>),
    /// The partition with this 0-based place and GUID goes. What is in it stays on the disk, but nothing
    /// finds it any more.
    Delete(u32, Guid),
}

/// Every free space that [`Edit::Create`] can use, in the order of the disk. Nothing for a table that
/// cannot be changed.
#[inline(never)] // the list of partitions is 2 KiB, on a small stack
pub fn free(
    dev: &mut impl Sectors,
    table: &Table,
    buf: &mut [u8; MAX_SECTOR],
    mut visit: impl FnMut(Range),
) -> Result<(), &'static str> {
    if table.kind != Kind::Gpt || table.status != 0 {
        return Ok(());
    }
    let Some(head) = head(dev, buf, 1)? else {
        return Ok(());
    };
    let mut used = [(0u64, 0u64); MAX_USED];
    let mut count = 0usize;
    entries(dev, table, 0, buf, |e| {
        if let Some(place) = used.get_mut(count) {
            *place = (e.first, e.last);
            count += 1;
        }
        true
    })?;
    let used = &used[..count];
    let usable = (head.first_usable, head.last_usable);
    let mut from = 0;
    while let Some(next) = spaces(dev.sector_size(), usable, used)
        .filter(|space| space.0 >= from)
        .min()
    {
        visit(next);
        from = next.1 + 1;
    }
    Ok(())
}

/// Make one change, and return the place of the entry. Every other entry stays byte for byte, and so does the
/// protective MBR.
///
/// `table` is what the person was shown: one that is not the same any more is refused before anything is
/// written. As in [`add`] the backup copy is written first. A change that was cut off is known by [`half_edited`].
pub fn edit<D: Sectors>(
    dev: &mut D,
    table: &Table,
    edit: &Edit<'_>,
    buf: &mut [u8; MAX_SECTOR],
    mut flush: impl FnMut(&mut D) -> Result<(), &'static str>,
) -> Result<u32, &'static str> {
    let now = read_with(dev, buf)?;
    if now != *table || now.kind != Kind::Gpt || now.status != 0 {
        return Err("the partition table changed since it was read, or is damaged");
    }
    let (slot, raw) = match edit {
        Edit::Create(new) => {
            let size = dev.sector_size();
            let aligned = |lba: u64| {
                lba.checked_mul(size)
                    .is_some_and(|at| at.is_multiple_of(ALIGN))
            };
            let mut fits = false;
            free(dev, &now, buf, |(first, last)| {
                fits |= first <= new.first && new.first <= new.last && new.last <= last;
            })?;
            if !fits || !aligned(new.first) || !aligned(new.last + 1) {
                return Err("there is no such free space");
            }
            if new.kind == [0; 16] || new.guid == [0; 16] || new.name.encode_utf16().count() > 36 {
                return Err("not a partition");
            }
            let mut place = 0;
            entries(dev, &now, 0, buf, |e| {
                let taken = e.slot == place;
                place += u32::from(taken);
                taken
            })?;
            if place >= now.slots {
                return Err("the partition table is full");
            }
            (place, new.raw())
        }
        Edit::Delete(slot, guid) => {
            let mut known = false;
            entries(dev, &now, 0, buf, |e| {
                known = e.slot == *slot && e.guid == *guid;
                e.slot < *slot
            })?;
            if !known {
                return Err("there is no such partition");
            }
            (*slot, [0; ENTRY])
        }
    };
    let last = dev.sectors() - 1;
    copy_table(dev, buf, 1, last, |n| (n == slot).then_some(raw))?;
    flush(dev)?;
    copy_table(dev, buf, last, 1, |_| None)?;
    flush(dev)?;
    Ok(slot)
}

/// How [`mend`] makes a table whole of which one copy is damaged, or whose copies differ, as a cut-off
/// [`edit`] leaves it. `None` for an intact table and every other damage. While the primary is valid it counts,
/// because every system goes by it: then the change was not made. For a person to decide, since the
/// damage can have another cause. [`half_added`] is asked first: an installation is finished instead.
pub fn half_edited(
    dev: &mut impl Sectors,
    table: &Table,
    buf: &mut [u8; MAX_SECTOR],
) -> Result<Option<Half>, &'static str> {
    if table.kind != Kind::Gpt || table.status == 0 || table.status & !CONVERT_STATUS != 0 {
        return Ok(None);
    }
    let last = dev.sectors() - 1;
    let (Some(p), Some(b)) = (head(dev, buf, 1)?, head(dev, buf, last)?) else {
        return Ok(None);
    };
    if !p.same_shape(&b) || p.alternate != last || b.alternate != 1 {
        return Ok(None);
    }
    Ok(Some(match table.status & PRIMARY_BAD {
        0 => Half::Back,
        _ => Half::Forward,
    }))
}

/// The GPT names of the two slots.
pub const SLOT_NAMES: [&str; 2] = ["Toren system A", "Toren system B"];
/// And of the swap partition.
pub const SWAP_NAME: &str = "Toren swap";

/// The descriptors of an ISO 9660 file system begin at 32 KiB.
const ERASED_START: u64 = 64 * 1024;

/// Overwrite every place a partition table of this module's shape can be found with zeros: the
/// protective MBR, the primary header and entry array, and the backup array and header at the
/// end of the disk. After this the disk has no table (mode A, step 1 of docs/INSTALLER.md).
/// The start goes up to [`ERASED_START`], so that a stick with an ISO on it is not taken for a CD.
pub fn erase(dev: &mut impl Sectors) -> Result<(), &'static str> {
    let size = dev.sector_size();
    let sectors = dev.sectors();
    let mut buf = [0u8; MAX_SECTOR];
    sector(dev, &mut buf)?;
    let array = u64::from(NEW_SLOTS) * ENTRY as u64 / size;
    let head = 2 + array;
    if sectors < 2 * head {
        return Err("disk too small");
    }
    let zero = &buf[..size as usize];
    for lba in (0..head.max(ERASED_START / size)).chain(sectors - head + 1..sectors) {
        dev.write(lba, zero)?;
    }
    Ok(())
}

/// One entry for [`write_table`].
#[derive(Clone, Copy, Debug)]
pub struct NewEntry<'a> {
    pub kind: Guid,
    pub guid: Guid,
    pub first: u64,
    pub last: u64,
    /// At most 36 UTF-16 code units.
    pub name: &'a str,
}

impl NewEntry<'_> {
    /// The entry as it lies on the disk.
    fn raw(&self) -> [u8; ENTRY] {
        let mut entry = [0u8; ENTRY];
        entry[..16].copy_from_slice(&self.kind);
        entry[16..32].copy_from_slice(&self.guid);
        entry[32..40].copy_from_slice(&self.first.to_le_bytes());
        entry[40..48].copy_from_slice(&self.last.to_le_bytes());
        for (i, unit) in self.name.encode_utf16().take(36).enumerate() {
            entry[56 + 2 * i..58 + 2 * i].copy_from_slice(&unit.to_le_bytes());
        }
        entry
    }
}

/// The usable range of a table this module writes on this disk: first and last LBA.
fn usable(dev: &impl Sectors) -> Result<Range, &'static str> {
    let array = u64::from(NEW_SLOTS) * ENTRY as u64 / dev.sector_size();
    let first = 2 + array;
    dev.sectors()
        .checked_sub(first)
        .filter(|&last| last >= first)
        .map(|last| (first, last))
        .ok_or("disk too small for a partition")
}

/// Write a new GPT (128 slots of 128 bytes, the usual) holding `entries` in slots 0, 1, ...
/// Every entry must lie in the usable range, and none may overlap another. Order: backup array
/// and header, primary array and header, protective MBR last, so a cut-off write leaves no
/// protective MBR pointing at a half-written table.
pub fn write_table(
    dev: &mut impl Sectors,
    disk_guid: Guid,
    entries: &[NewEntry<'_>],
) -> Result<(), &'static str> {
    let size = dev.sector_size();
    let mut buf = [0u8; MAX_SECTOR];
    sector(dev, &mut buf)?;
    let (first_usable, last_usable) = usable(dev)?;
    if entries.len() > NEW_SLOTS as usize {
        return Err("bad entry count");
    }
    for (i, e) in entries.iter().enumerate() {
        let overlaps = entries[..i]
            .iter()
            .any(|o| e.first <= o.last && o.first <= e.last);
        if e.first < first_usable
            || e.last < e.first
            || e.last > last_usable
            || e.name.len() > 36
            || overlaps
        {
            return Err("entry outside the usable range or overlapping");
        }
    }
    let raw = |slot: usize| entries.get(slot).map_or([0; ENTRY], NewEntry::raw);
    write_copy(dev, &mut buf, Side::Backup, disk_guid, &raw)?;
    write_copy(dev, &mut buf, Side::Primary, disk_guid, &raw)?;
    let last_lba = dev.sectors() - 1;
    let b = &mut buf[..size as usize];
    b.fill(0);
    let e = &mut b[446..462];
    e[1..4].copy_from_slice(&[0x00, 0x02, 0x00]);
    e[4] = 0xEE;
    e[5..8].copy_from_slice(&[0xFF, 0xFF, 0xFF]);
    e[8..12].copy_from_slice(&1u32.to_le_bytes());
    e[12..16].copy_from_slice(&(u32::try_from(last_lba).unwrap_or(u32::MAX)).to_le_bytes());
    b[510] = 0x55;
    b[511] = 0xAA;
    dev.write(0, b)?;
    Ok(())
}

/// Which copy of the table.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Side {
    Primary,
    Backup,
}

/// Write one copy of a table, its entry array and then its header. `entries` gives the bytes of
/// each of the [`NEW_SLOTS`] entries.
fn write_copy(
    dev: &mut impl Sectors,
    buf: &mut [u8; MAX_SECTOR],
    copy: Side,
    disk_guid: Guid,
    entries: &impl Fn(usize) -> [u8; ENTRY],
) -> Result<(), &'static str> {
    let size = dev.sector_size() as usize;
    let (first_usable, last_usable) = usable(dev)?;
    let last_lba = dev.sectors() - 1;
    let (at, other, array) = match copy {
        Side::Primary => (1, last_lba, 2),
        Side::Backup => (last_lba, 1, last_usable + 1),
    };
    let b = &mut buf[..size];
    let mut crc = !0;
    let mut slot = 0;
    for lba in (array..).take(NEW_SLOTS as usize * ENTRY / size) {
        for chunk in b.as_chunks_mut::<ENTRY>().0 {
            *chunk = entries(slot);
            slot += 1;
        }
        crc = crc32_update(crc, b);
        dev.write(lba, b)?;
    }
    b.fill(0);
    b[..8].copy_from_slice(b"EFI PART");
    b[8..12].copy_from_slice(&0x0001_0000u32.to_le_bytes());
    b[12..16].copy_from_slice(&92u32.to_le_bytes());
    b[24..32].copy_from_slice(&at.to_le_bytes());
    b[32..40].copy_from_slice(&other.to_le_bytes());
    b[40..48].copy_from_slice(&first_usable.to_le_bytes());
    b[48..56].copy_from_slice(&last_usable.to_le_bytes());
    b[56..72].copy_from_slice(&disk_guid);
    b[72..80].copy_from_slice(&array.to_le_bytes());
    b[80..84].copy_from_slice(&NEW_SLOTS.to_le_bytes());
    b[84..88].copy_from_slice(&(ENTRY as u32).to_le_bytes());
    b[88..92].copy_from_slice(&(!crc).to_le_bytes());
    let crc = crc32(&b[..92]);
    b[16..20].copy_from_slice(&crc.to_le_bytes());
    dev.write(at, b)
}

#[cfg(test)]
mod tests {
    use super::*;
    extern crate std;
    use std::collections::BTreeMap;
    use std::vec;
    use std::vec::Vec;

    /// The `n`th used entry (0-based).
    fn entry(dev: &mut Image, table: &Table, n: u32) -> Result<Option<Entry>, &'static str> {
        let mut found = None;
        let mut buf = [0; MAX_SECTOR];
        entries(dev, table, n, &mut buf, |e| {
            found = Some(*e);
            false
        })?;
        Ok(found)
    }

    struct Image {
        size: u64,
        data: Vec<u8>,
        reads: usize,
    }

    impl Image {
        fn new(size: u64, sectors: u64) -> Image {
            Image {
                size,
                data: vec![0; (size * sectors) as usize],
                reads: 0,
            }
        }
        fn at(&mut self, lba: u64) -> &mut [u8] {
            let s = self.size as usize;
            &mut self.data[lba as usize * s..(lba as usize + 1) * s]
        }
    }

    impl Sectors for Image {
        fn sector_size(&self) -> u64 {
            self.size
        }
        fn sectors(&self) -> u64 {
            self.data.len() as u64 / self.size
        }
        fn read(&mut self, lba: u64, buf: &mut [u8]) -> Result<(), &'static str> {
            self.reads += 1;
            let start = (lba * self.size) as usize;
            buf.copy_from_slice(self.data.get(start..start + buf.len()).ok_or("past end")?);
            Ok(())
        }
        fn write(&mut self, lba: u64, buf: &[u8]) -> Result<(), &'static str> {
            let start = (lba * self.size) as usize;
            self.data
                .get_mut(start..start + buf.len())
                .ok_or("past end")?
                .copy_from_slice(buf);
            Ok(())
        }
    }

    const MIB: u64 = 1 << 20;

    fn fresh(size: u64, bytes: u64) -> Image {
        let mut img = Image::new(size, bytes / size);
        create(&mut img, [1; 16], [2; 16]).unwrap();
        img
    }

    /// Add a used entry to slot `slot` of both arrays and fix every CRC.
    fn add(img: &mut Image, slot: usize, kind: Guid, first: u64, last: u64) {
        let size = img.size as usize;
        let last_lba = img.sectors() - 1;
        for header_lba in [1, last_lba] {
            let h = img.at(header_lba).to_vec();
            let entries = u64_at(&h, 72);
            let at = entries as usize * size + slot * ENTRY;
            img.data[at..at + 16].copy_from_slice(&kind);
            img.data[at + 32..at + 40].copy_from_slice(&first.to_le_bytes());
            img.data[at + 40..at + 48].copy_from_slice(&last.to_le_bytes());
            let start = entries as usize * size;
            let crc = crc32(&img.data[start..start + 128 * ENTRY]);
            let h = img.at(header_lba);
            h[88..92].copy_from_slice(&crc.to_le_bytes());
            h[16..20].fill(0);
            let crc = crc32(&h[..92]);
            h[16..20].copy_from_slice(&crc.to_le_bytes());
        }
    }

    #[test]
    fn crc32_matches_the_standard_check_value() {
        assert_eq!(crc32(b"123456789"), 0xCBF4_3926);
    }

    #[test]
    fn guid_bytes_are_mixed_endian() {
        assert_eq!(
            EFI_SYSTEM,
            [
                0x28, 0x73, 0x2A, 0xC1, 0x1F, 0xF8, 0xD2, 0x11, 0xBA, 0x4B, 0x00, 0xA0, 0xC9, 0x3E,
                0xC9, 0x3B
            ]
        );
        assert_eq!(type_name(&TOREN_TFS), Some("Toren TFS"));
        assert_eq!(type_name(&[9; 16]), None);
    }

    #[test]
    fn created_table_reads_back_with_one_toren_partition() {
        for size in [512, 4096] {
            let mut img = fresh(size, 64 * MIB);
            let t = read(&mut img).unwrap();
            assert_eq!(t.kind, Kind::Gpt);
            assert_eq!(t.status, 0, "sector {size}");
            assert!(t.writable());
            assert_eq!(t.used, 1);
            let (slot, first, last) = t.toren.unwrap();
            assert_eq!(slot, 0);
            assert_eq!(first * size, MIB);
            assert_eq!((last + 1) * size % MIB, 0);
            assert_eq!((last + 1) * size, 63 * MIB);
            let e = entry(&mut img, &t, 0).unwrap().unwrap();
            assert_eq!((e.kind, e.first, e.last), (TOREN_TFS, first, last));
            assert_eq!(&e.name[..6], &[b'T', 0, b'o', 0, b'r', 0]);
            assert_eq!(entry(&mut img, &t, 1).unwrap(), None);
        }
    }

    /// Write MBR entry `i` (0..4) of the sector at `lba`.
    fn mbr_entry(img: &mut Image, lba: u64, i: usize, kind: u8, first: u32, sectors: u32) {
        let b = img.at(lba);
        b[510..].copy_from_slice(&[0x55, 0xAA]);
        let e = &mut b[446 + 16 * i..462 + 16 * i];
        e[4] = kind;
        e[8..12].copy_from_slice(&first.to_le_bytes());
        e[12..16].copy_from_slice(&sectors.to_le_bytes());
    }

    fn logicals(t: &Table) -> Vec<(u64, u64)> {
        t.mbr[4..]
            .iter()
            .filter(|m| m.kind != 0)
            .map(|m| (m.first, m.sectors))
            .collect()
    }

    #[test]
    fn mbr_logical_partitions_follow_the_ebr_chain() {
        // Primary 1 at LBA 63 (as old DOS tools lay it out), extended 2 from 2048 to 4095.
        let mut img = Image::new(512, 4096);
        mbr_entry(&mut img, 0, 0, 0x0c, 63, 1985);
        mbr_entry(&mut img, 0, 1, 0x0f, 2048, 2048);
        // EBR 1 at 2048: logical at +63, next EBR at extended + 1024.
        mbr_entry(&mut img, 2048, 0, 0x83, 63, 900);
        mbr_entry(&mut img, 2048, 1, 0x05, 1024, 1024);
        // EBR 2 at 3072: logical at +1, the last.
        mbr_entry(&mut img, 3072, 0, 0x07, 1, 1023);
        let t = read(&mut img).unwrap();
        assert_eq!(t.kind, Kind::Mbr);
        assert_eq!((t.used, t.status), (4, 0));
        assert_eq!(t.mbr[0].first, 63);
        assert!(mbr_extended(t.mbr[1].kind));
        assert_eq!(logicals(&t), [(2111, 900), (3073, 1023)]);
        assert_eq!(t.mbr[5].kind, 0x07);

        // A logical partition past the extended one's end ends the listing.
        mbr_entry(&mut img, 3072, 0, 0x07, 1, 1024);
        let t = read(&mut img).unwrap();
        assert_eq!(logicals(&t), [(2111, 900)]);
        assert_eq!(t.status, LOGICAL_DAMAGED);
        mbr_entry(&mut img, 3072, 0, 0x07, 1, 1023);

        // A link back to itself or to an earlier EBR ends it too (no loop).
        mbr_entry(&mut img, 3072, 1, 0x05, 1024, 10);
        let reads = img.reads;
        let t = read(&mut img).unwrap();
        assert_eq!((logicals(&t).len(), t.status), (2, LOGICAL_DAMAGED));
        assert!(img.reads - reads < 10);
        mbr_entry(&mut img, 3072, 1, 0x05, 0, 0);
        img.at(3072)[462 + 4] = 0;

        // A link outside the extended partition is never read.
        mbr_entry(&mut img, 3072, 1, 0x05, 4000, 10);
        let t = read(&mut img).unwrap();
        assert_eq!((logicals(&t).len(), t.status), (2, LOGICAL_DAMAGED));

        // A second entry that is no link: a partition this parser does not list.
        mbr_entry(&mut img, 3072, 1, 0x83, 512, 10);
        assert_eq!(read(&mut img).unwrap().status, LOGICAL_DAMAGED);
        mbr_entry(&mut img, 3072, 1, 0, 0, 0);
        assert_eq!(read(&mut img).unwrap().status, 0);

        // An EBR without its signature.
        img.at(3072)[510] = 0;
        let t = read(&mut img).unwrap();
        assert_eq!((logicals(&t).len(), t.status), (1, LOGICAL_DAMAGED));
        img.at(3072)[510] = 0x55;

        // Only the first of two extended partitions is followed.
        mbr_entry(&mut img, 0, 2, 0x05, 1000, 10);
        let t = read(&mut img).unwrap();
        assert_eq!((logicals(&t).len(), t.status), (2, LOGICAL_MORE));
        mbr_entry(&mut img, 0, 2, 0, 0, 0);

        // An extended partition past the disk's end lists no logical partitions.
        mbr_entry(&mut img, 0, 1, 0x0f, 2048, 4096);
        let t = read(&mut img).unwrap();
        assert_eq!((t.kind, t.used), (Kind::Mbr, 2));
        assert!(logicals(&t).is_empty());
        assert_eq!(t.status, LOGICAL_DAMAGED);
    }

    #[test]
    fn mbr_logical_partitions_are_bounded() {
        // A chain of 40 EBRs, each with one logical partition of 10 sectors.
        let mut img = Image::new(512, 8192);
        mbr_entry(&mut img, 0, 0, 0x05, 100, 8000);
        for i in 0..40u32 {
            let at = 100 + u64::from(i) * 100;
            mbr_entry(&mut img, at, 0, 0x83, 1, 10);
            mbr_entry(&mut img, at, 1, 0x05, (i + 1) * 100, 100);
        }
        let t = read(&mut img).unwrap();
        assert_eq!(logicals(&t).len(), MAX_LOGICAL);
        assert_eq!(t.used as usize, 1 + MAX_LOGICAL);
        assert_eq!(t.status, LOGICAL_MORE);
        // Exactly the limit: complete.
        mbr_entry(&mut img, 100 + 15 * 100, 1, 0, 0, 0);
        let t = read(&mut img).unwrap();
        assert_eq!((logicals(&t).len(), t.status), (MAX_LOGICAL, 0));
        mbr_entry(&mut img, 100 + 15 * 100, 1, 0x05, 1600, 100);
        assert_eq!(t.mbr[4].first, 101);
        // Empty EBRs only: the loop is bounded as well.
        for i in 0..40u32 {
            img.at(100 + u64::from(i) * 100)[446 + 4] = 0;
        }
        let reads = img.reads;
        let t = read(&mut img).unwrap();
        assert!(logicals(&t).is_empty());
        assert_eq!(t.status, LOGICAL_DAMAGED); // the last link leads to a sector without an EBR
        assert!(img.reads - reads <= MAX_LOGICAL * 4 + 4);
    }

    #[test]
    fn blank_mbr_and_unknown_disks() {
        let mut img = Image::new(512, 4096);
        assert_eq!(read(&mut img).unwrap().kind, Kind::None);
        img.at(0)[510..].copy_from_slice(&[0x55, 0xAA]);
        img.at(0)[446 + 4] = 0x07;
        img.at(0)[446 + 8..446 + 12].copy_from_slice(&2048u32.to_le_bytes());
        img.at(0)[446 + 12..446 + 16].copy_from_slice(&1000u32.to_le_bytes());
        let t = read(&mut img).unwrap();
        assert_eq!(t.kind, Kind::Mbr);
        assert_eq!(t.used, 1);
        assert_eq!(
            t.mbr[0],
            MbrEntry {
                kind: 7,
                first: 2048,
                sectors: 1000
            }
        );
        assert!(!t.writable());
        // A protective MBR without any valid header: damaged, never "none".
        img.at(0)[446 + 4] = 0xEE;
        assert!(matches!(read(&mut img).unwrap().kind, Kind::Damaged(_)));
        // A lone header signature at the end, too.
        let mut img = Image::new(512, 4096);
        img.at(4095)[..8].copy_from_slice(b"EFI PART");
        assert!(matches!(read(&mut img).unwrap().kind, Kind::Damaged(_)));
    }

    #[test]
    fn damaged_primary_header_uses_the_backup_read_only() {
        let mut img = fresh(512, 64 * MIB);
        let good = read(&mut img).unwrap();
        img.at(1)[40] ^= 1; // first usable LBA: header CRC no longer matches
        let t = read(&mut img).unwrap();
        assert_eq!(t.kind, Kind::Gpt);
        assert_eq!(t.status, PRIMARY_BAD);
        assert!(!t.writable());
        assert_eq!(t.toren, good.toren);
        assert_ne!(t.entries_lba, good.entries_lba);
        assert_eq!(entry(&mut img, &t, 0).unwrap().unwrap().kind, TOREN_TFS);
    }

    #[test]
    fn damaged_primary_array_uses_the_backup() {
        let mut img = fresh(512, 64 * MIB);
        img.at(2)[200] = 1; // a byte of the primary array: its CRC fails
        let t = read(&mut img).unwrap();
        assert_eq!(t.status, PRIMARY_BAD);
        assert_eq!(t.toren.map(|t| t.0), Some(0));
    }

    #[test]
    fn damaged_backup_is_reported() {
        let mut img = fresh(512, 64 * MIB);
        let last = img.sectors() - 1;
        img.at(last)[0] = b'X';
        let t = read(&mut img).unwrap();
        assert_eq!(t.status, BACKUP_BAD);
        assert!(!t.writable());
    }

    #[test]
    fn both_headers_damaged_fails_closed() {
        let mut img = fresh(512, 64 * MIB);
        let last = img.sectors() - 1;
        img.at(1)[88] ^= 1;
        img.at(last)[88] ^= 1;
        let t = read(&mut img).unwrap();
        assert!(matches!(t.kind, Kind::Damaged(_)));
        assert_eq!(t.toren, None);
    }

    #[test]
    fn headers_that_disagree_are_read_only() {
        let mut img = fresh(512, 64 * MIB);
        let last = img.sectors() - 1;
        let h = img.at(last);
        h[56] ^= 1; // the backup's disk GUID
        h[16..20].fill(0);
        let crc = crc32(&h[..92]);
        h[16..20].copy_from_slice(&crc.to_le_bytes());
        assert_eq!(read(&mut img).unwrap().status, MISMATCH);
    }

    #[test]
    fn missing_protective_mbr_is_read_only() {
        let mut img = fresh(512, 64 * MIB);
        img.at(0)[446 + 4] = 0x07;
        assert_eq!(read(&mut img).unwrap().status, NO_PROTECTIVE_MBR);
    }

    #[test]
    fn several_partitions_and_the_toren_one() {
        let mut img = Image::new(512, 64 * MIB / 512);
        create(&mut img, [1; 16], [2; 16]).unwrap();
        // Make room: the Toren partition from 33 MiB, an ESP and a Windows partition before it.
        let (_, last) = read(&mut img).unwrap().toren.map(|t| (t.1, t.2)).unwrap();
        add(&mut img, 0, EFI_SYSTEM, 2048, 2048 + 32 * 2048 - 1);
        add(&mut img, 1, MS_BASIC_DATA, 34 * 2048, 50 * 2048 - 1);
        add(&mut img, 5, TOREN_TFS, 50 * 2048, last);
        let t = read(&mut img).unwrap();
        assert_eq!(t.status, 0);
        assert_eq!(t.used, 3);
        assert_eq!(t.toren, Some((5, 50 * 2048, last)));
        assert_eq!(entry(&mut img, &t, 1).unwrap().unwrap().kind, MS_BASIC_DATA);
        assert_eq!(entry(&mut img, &t, 2).unwrap().unwrap().slot, 5);
    }

    #[test]
    fn overlapping_or_outside_entries_fail_closed() {
        let mut img = fresh(512, 64 * MIB);
        let (_, first, _) = read(&mut img).unwrap().toren.unwrap();
        add(&mut img, 1, MS_BASIC_DATA, first + 10, first + 20);
        assert!(matches!(read(&mut img).unwrap().kind, Kind::Damaged(_)));
        let mut img = fresh(512, 64 * MIB);
        let last = img.sectors() - 1;
        add(&mut img, 0, TOREN_TFS, 2048, last);
        assert!(matches!(read(&mut img).unwrap().kind, Kind::Damaged(_)));
        let mut img = fresh(512, 64 * MIB);
        add(&mut img, 0, TOREN_TFS, 4096, 2048);
        assert!(matches!(read(&mut img).unwrap().kind, Kind::Damaged(_)));
    }

    #[test]
    fn metadata_zones_hold_the_tables_toren_writes() {
        // The block drivers compute the same zones (disk-protocol.rs) and refuse writes there
        // outside the install boot.
        assert_eq!(metadata_zones(512, 1000), (34, 967));
        assert_eq!(metadata_zones(4096, 1000), (6, 995));
        for size in [512, 4096] {
            let sectors = 64 * MIB / size;
            let (head_end, tail_start) = metadata_zones(size, sectors);
            let (first, last) = new_partition(size, sectors).unwrap();
            assert!(first >= head_end && last < tail_start);
            let l = install_layout(size, sectors * 64).unwrap();
            let (head_end, tail_start) = metadata_zones(size, sectors * 64);
            assert!(l.esp.0 >= head_end && l.toren.1 < tail_start);
        }
    }

    #[test]
    fn only_fat_and_exfat_partitions_may_be_written() {
        assert!(fat_type(Some(&MS_BASIC_DATA), 0));
        assert!(!fat_type(Some(&EFI_SYSTEM), 0));
        assert!(!fat_type(Some(&TOREN_TFS), 0));
        for byte in [0x01, 0x04, 0x06, 0x07, 0x0b, 0x0c, 0x0e] {
            assert!(fat_type(None, byte), "{byte:#x}");
        }
        for byte in [0x00, 0x05, 0x0f, 0x83, 0xee, 0xef] {
            assert!(!fat_type(None, byte), "{byte:#x}");
        }
        // A FAT32 boot sector as mkfs.fat writes it (the fields the check reads).
        let mut fat = [0u8; 512];
        fat[..3].copy_from_slice(&[0xEB, 0x58, 0x90]);
        fat[3..11].copy_from_slice(b"mkfs.fat");
        fat[11..13].copy_from_slice(&512u16.to_le_bytes());
        fat[13] = 8;
        fat[14..16].copy_from_slice(&32u16.to_le_bytes());
        fat[16] = 2;
        fat[21] = 0xF8;
        fat[510..].copy_from_slice(&[0x55, 0xAA]);
        assert!(fat_boot_sector(&fat));
        let mut exfat = [0u8; 512];
        exfat[..3].copy_from_slice(&[0xEB, 0x76, 0x90]);
        exfat[3..11].copy_from_slice(b"EXFAT   ");
        exfat[510..].copy_from_slice(&[0x55, 0xAA]);
        assert!(fat_boot_sector(&exfat));
        let mut ntfs = fat;
        ntfs[3..11].copy_from_slice(b"NTFS    ");
        assert!(!fat_boot_sector(&ntfs));
        let mut bitlocker = fat;
        bitlocker[3..11].copy_from_slice(b"-FVE-FS-");
        assert!(!fat_boot_sector(&bitlocker));
        let mut no_signature = fat;
        no_signature[511] = 0;
        assert!(!fat_boot_sector(&no_signature));
        assert!(!fat_boot_sector(&[0u8; 512]));
        assert!(!fat_boot_sector(&fat[..100]));
    }

    #[test]
    fn a_table_outside_the_standard_zones_is_read_only() {
        // The primary header claims a usable range up to the backup header: valid on its own,
        // but partitions could then reach the zone the drivers never let the partition server
        // write.
        let mut img = fresh(512, 64 * MIB);
        let last = img.sectors() - 2;
        let h = img.at(1);
        h[48..56].copy_from_slice(&last.to_le_bytes());
        h[16..20].fill(0);
        let crc = crc32(&h[..92]);
        h[16..20].copy_from_slice(&crc.to_le_bytes());
        let t = read(&mut img).unwrap();
        assert_ne!(t.status & NONSTANDARD, 0);
        assert!(!t.writable());
    }

    #[test]
    fn a_table_made_for_a_smaller_disk_allows_writes() {
        // The hardware test image copied whole to a bigger USB stick: the backup header sits
        // at the image's end, not the stick's. Its partitions may be written: they stay
        // inside the primary's usable range.
        for size in [512, 4096] {
            let mut img = fresh(size, 64 * MIB);
            img.data.resize((128 * MIB) as usize, 0);
            let t = read(&mut img).unwrap();
            assert_eq!(t.status, BACKUP_MOVED, "sector {size}");
            assert!(t.writable());
            assert_eq!(t.used, 1);
        }
        // A grown table whose usable range reaches the old backup array stays read-only.
        let mut img = fresh(512, 64 * MIB);
        let last = img.sectors() - 2;
        let h = img.at(1);
        h[48..56].copy_from_slice(&last.to_le_bytes());
        h[16..20].fill(0);
        let crc = crc32(&h[..92]);
        h[16..20].copy_from_slice(&crc.to_le_bytes());
        img.data.resize((128 * MIB) as usize, 0);
        let t = read(&mut img).unwrap();
        assert_ne!(t.status & NONSTANDARD, 0);
        assert!(!t.writable());
    }

    #[test]
    fn a_damaged_table_on_a_larger_disk_is_read_only() {
        let old = 64 * MIB as usize;
        // Where the damage is: the protective MBR's signature, the primary header, its
        // entries, the header at the old end, and that header's entries.
        for at in [
            510,
            512 + 56,
            2 * 512 + 5,
            old - 512 + 56,
            old - 33 * 512 + 5,
        ] {
            let mut img = fresh(512, 64 * MIB);
            img.data[at] ^= 1;
            img.data.resize((128 * MIB) as usize, 0);
            assert!(!read(&mut img).unwrap().writable(), "damage at {at}");
        }
    }

    #[test]
    fn another_systems_disk_on_a_larger_one_offers_nothing_to_write() {
        const LINUX: Guid = [
            0xAF, 0x3D, 0xC6, 0x0F, 0x83, 0x84, 0x72, 0x47, 0x8E, 0x79, 0x3D, 0x69, 0xD8, 0x47,
            0x7D, 0xE4,
        ];
        let mut img = fresh(512, 64 * MIB);
        let t = read(&mut img).unwrap();
        let (slot, first, last) = t.toren.unwrap();
        // The same table with Linux's type on its only partition.
        add(&mut img, slot as usize, LINUX, first, last);
        img.data.resize((128 * MIB) as usize, 0);
        let t = read(&mut img).unwrap();
        assert_eq!((t.status, t.used, t.toren), (BACKUP_MOVED, 1, None));
        assert!(!fat_type(Some(&LINUX), 0));
    }

    #[test]
    fn hostile_header_fields_are_rejected() {
        // Each mutation of a field, with the header CRC fixed up, must make that header
        // invalid; the backup then takes over (or both, then damaged).
        let fields: &[(usize, &[u8])] = &[
            (12, &91u32.to_le_bytes()),    // header size too small
            (12, &600u32.to_le_bytes()),   // header size above the sector
            (24, &7u64.to_le_bytes()),     // my LBA
            (40, &1u64.to_le_bytes()),     // first usable LBA overlaps the header
            (48, &u64::MAX.to_le_bytes()), // last usable LBA past the disk
            (72, &u64::MAX.to_le_bytes()), // entries LBA overflow
            (72, &40u64.to_le_bytes()),    // array inside the usable range
            (80, &0u32.to_le_bytes()),     // no slots
            (80, &u32::MAX.to_le_bytes()), // array too large
            (84, &96u32.to_le_bytes()),    // entry size not a power of two
            (84, &1024u32.to_le_bytes()),  // entry size above the sector
            (88, &0u32.to_le_bytes()),     // array CRC
        ];
        for &(at, value) in fields {
            let mut img = fresh(512, 64 * MIB);
            let h = img.at(1);
            h[at..at + value.len()].copy_from_slice(value);
            h[16..20].fill(0);
            let crc = crc32(&h[..92]);
            h[16..20].copy_from_slice(&crc.to_le_bytes());
            let t = read(&mut img).unwrap();
            assert_eq!(t.status, PRIMARY_BAD, "field at {at}");
        }
    }

    #[test]
    fn arbitrary_bytes_never_panic() {
        // A cheap fuzz: random sectors 0, 1, 2 and the last, with valid signatures sprinkled in.
        let mut x = 0x1234_5678_9abc_def0u64;
        let mut next = move || {
            x ^= x << 13;
            x ^= x >> 7;
            x ^= x << 17;
            x
        };
        let base = fresh(512, 4 * MIB);
        for round in 0..3000 {
            let mut img = Image {
                size: 512,
                data: base.data.clone(),
                reads: 0,
            };
            let last = img.sectors() - 1;
            for lba in [0, 1, 2, 3, last - 1, last] {
                if next() % 3 == 0 {
                    for b in img.at(lba).iter_mut() {
                        if next() % 8 == 0 {
                            *b = next() as u8;
                        }
                    }
                }
            }
            if round % 2 == 0 {
                for h in [1, last] {
                    let s = img.at(h);
                    s[16..20].fill(0);
                    let crc = crc32(&s[..92]);
                    s[16..20].copy_from_slice(&crc.to_le_bytes());
                }
            }
            if let Ok(t) = read(&mut img) {
                for n in 0..t.used + 1 {
                    let _ = entry(&mut img, &t, n);
                }
                if let Some((_, first, last)) = t.toren {
                    assert!(first <= last && last < img.sectors());
                }
            }
        }
    }

    #[test]
    fn tiny_disks() {
        let mut img = Image::new(512, 2);
        assert_eq!(read(&mut img).unwrap().kind, Kind::None);
        assert_eq!(new_partition(512, 2048), None);
        let mut img = Image::new(512, 2048);
        assert!(create(&mut img, [1; 16], [2; 16]).is_err());
        assert!(img.data.iter().all(|&b| b == 0));
        assert_eq!(img.reads, 0);
    }

    /// The table of `l`, as the installer (or, without slots, the old installer) writes it.
    fn install(img: &mut Image, l: &Layout) {
        let e = |kind, guid, (first, last), name| NewEntry {
            kind,
            guid: [guid; 16],
            first,
            last,
            name,
        };
        let mut parts = vec![
            e(EFI_SYSTEM, 8, l.esp, "EFI system"),
            e(TOREN_TFS, 9, l.toren, "Toren TFS"),
        ];
        if let Some([a, b]) = l.slots {
            parts.push(e(TOREN_SLOT, 10, a, SLOT_NAMES[0]));
            parts.push(e(TOREN_SLOT, 11, b, SLOT_NAMES[1]));
        }
        write_table(img, [7; 16], &parts).unwrap();
    }

    fn installed(img: &mut impl Sectors) -> (u8, Option<Layout>) {
        let t = read(img).unwrap();
        let found = installed_layout(img, &t, &mut [0; MAX_SECTOR]).unwrap();
        (t.status, found)
    }

    fn bytes(size: u64, (first, last): Range) -> u64 {
        (last + 1 - first) * size
    }

    #[test]
    fn layouts_fill_the_disk_and_are_recognized() {
        for size in [512u64, 4096] {
            let mut img = Image::new(size, 4096 * MIB / size);
            let sectors = img.sectors();
            for (l, esp, slot) in [
                (install_layout(size, sectors), 64, Some(256)),
                (converted_layout(size, sectors), 36, Some(110)),
                (old_layout(size, sectors), 256, None),
            ] {
                let l = l.unwrap();
                assert_eq!(l.esp.0 * size, MIB);
                assert_eq!(bytes(size, l.esp), esp * MIB);
                let mut end = l.esp.1;
                for range in l.slots.iter().flatten() {
                    assert_eq!(range.0, end + 1);
                    assert_eq!(Some(bytes(size, *range)), slot.map(|s| s * MIB));
                    end = range.1;
                }
                assert_eq!(l.slots.is_some(), slot.is_some());
                assert_eq!(l.toren.0, end + 1);
                assert_eq!((l.toren.1 + 1) * size % MIB, 0);
                install(&mut img, &l);
                assert_eq!(installed(&mut img), (0, Some(l)), "sector {size}");
                let t = read(&mut img).unwrap();
                assert_eq!(t.toren, Some((TOREN_ENTRY, l.toren.0, l.toren.1)));
                let e = entry(&mut img, &t, 0).unwrap().unwrap();
                assert_eq!((e.kind, e.guid), (EFI_SYSTEM, [8; 16]));
                // A damaged backup table is reported, for the caller to refuse. With a layout
                // that no conversion works on it is not an installation at all.
                let last = sectors - 1;
                img.at(last)[0] ^= 1;
                let known = (esp != 64).then_some(l);
                assert_eq!(installed(&mut img), (BACKUP_BAD, known));
                // Erasing leaves no table and nothing but zeros where the table was.
                erase(&mut img).unwrap();
                assert_eq!(read(&mut img).unwrap().kind, Kind::None);
                assert!(img.data[..34 * 512].iter().all(|&b| b == 0));
                let end = img.data.len();
                assert!(img.data[end - 33 * 512..].iter().all(|&b| b == 0));
            }
            // The conversion moves nothing but the old system partition's end.
            let old = old_layout(size, sectors).unwrap();
            let new = converted_layout(size, sectors).unwrap();
            assert_eq!(old.toren, new.toren);
            assert_eq!(new.slots.unwrap()[1].1, old.esp.1);
        }
        // Too small for the system partitions + 1 GiB.
        assert_eq!(old_layout(512, 1280 * MIB / 512), None);
        assert!(old_layout(512, 1300 * MIB / 512).is_some());
        assert_eq!(install_layout(512, 1600 * MIB / 512), None);
        assert!(install_layout(512, 1602 * MIB / 512).is_some());
    }

    #[test]
    fn only_the_installers_own_layouts_count_as_installed() {
        let mut img = Image::new(512, 2048 * MIB / 512);
        let l = old_layout(512, img.sectors()).unwrap();
        let new = install_layout(512, img.sectors()).unwrap();
        let [a, b] = new.slots.unwrap();
        let e = |kind, (first, last)| NewEntry {
            kind,
            guid: [1; 16],
            first,
            last,
            name: "x",
        };
        let shorter = (l.toren.0, l.toren.1 - 4096);
        let extra = (l.toren.1 - 4095, l.toren.1);
        let new_shorter = (new.toren.0, new.toren.1 - 4096);
        let others: [&[NewEntry<'_>]; 7] = [
            // Another system's boot partition type, a smaller Toren partition, a third
            // partition, the types swapped, and a Toren partition without an ESP.
            &[e(MS_BASIC_DATA, l.esp), e(TOREN_TFS, l.toren)],
            &[e(EFI_SYSTEM, l.esp), e(TOREN_TFS, shorter)],
            &[
                e(EFI_SYSTEM, l.esp),
                e(TOREN_TFS, shorter),
                e(MS_BASIC_DATA, extra),
            ],
            &[e(TOREN_TFS, l.esp), e(EFI_SYSTEM, l.toren)],
            &[e(TOREN_TFS, l.toren)],
            // With slots: one missing, one of another type.
            &[
                e(EFI_SYSTEM, new.esp),
                e(TOREN_TFS, new.toren),
                e(TOREN_SLOT, a),
            ],
            &[
                e(EFI_SYSTEM, new.esp),
                e(TOREN_TFS, new.toren),
                e(TOREN_SLOT, a),
                e(MS_BASIC_DATA, b),
            ],
        ];
        for (i, parts) in others.iter().enumerate() {
            write_table(&mut img, [1; 16], parts).unwrap();
            assert_eq!(installed(&mut img), (0, None), "layout {i}");
        }
        install(&mut img, &new);
        assert_eq!(installed(&mut img), (0, Some(new)));
        // Another partition does not matter, nor the order in the array.
        add(&mut img, 9, MS_BASIC_DATA, 40, 50);
        assert_eq!(read(&mut img).unwrap().used, 5);
        assert_eq!(installed(&mut img), (0, Some(new)));
        let parts = [
            e(MS_BASIC_DATA, extra),
            e(TOREN_SLOT, b),
            e(TOREN_TFS, new_shorter),
            e(TOREN_SLOT, a),
            e(EFI_SYSTEM, new.esp),
        ];
        write_table(&mut img, [1; 16], &parts).unwrap();
        let shorter = Layout {
            toren: new_shorter,
            ..new
        };
        assert_eq!(installed(&mut img), (0, Some(shorter)));
    }

    /// An image that stops taking writes after `left` of them, as when the power goes.
    struct Cut<'a, D> {
        img: &'a mut D,
        left: usize,
    }

    impl<D: Sectors> Sectors for Cut<'_, D> {
        fn sector_size(&self) -> u64 {
            self.img.sector_size()
        }
        fn sectors(&self) -> u64 {
            self.img.sectors()
        }
        fn read(&mut self, lba: u64, buf: &mut [u8]) -> Result<(), &'static str> {
            self.img.read(lba, buf)
        }
        fn write(&mut self, lba: u64, buf: &[u8]) -> Result<(), &'static str> {
            self.left = self.left.checked_sub(1).ok_or("no power")?;
            self.img.write(lba, buf)
        }
    }

    /// The Toren partition's whole entry in the copy of the table that is in use.
    fn toren_entry(img: &mut Image) -> Vec<u8> {
        let t = read(img).unwrap();
        let at = (t.entries_lba * img.size) as usize + ENTRY;
        img.data[at..at + ENTRY].to_vec()
    }

    #[test]
    fn a_conversion_cut_off_at_any_write_keeps_the_toren_partition() {
        const NEW: [Guid; 2] = [[21; 16], [22; 16]];
        for size in [512u64, 4096] {
            let mut img = Image::new(size, 1400 * MIB / size);
            let old = old_layout(size, img.sectors()).unwrap();
            let new = converted_layout(size, img.sectors()).unwrap();
            install(&mut img, &old);
            let toren = toren_entry(&mut img);
            let mbr = img.at(0).to_vec();
            let head = img.data[..MIB as usize].to_vec();
            let tail_at = img.data.len() - MIB as usize;
            let tail = img.data[tail_at..].to_vec();
            // One write per sector of the two arrays and headers.
            let writes = 2 * (128 * ENTRY / size as usize + 1);
            for cut in 0..=writes {
                img.data[..MIB as usize].copy_from_slice(&head);
                img.data[tail_at..].copy_from_slice(&tail);
                let mut dev = Cut {
                    img: &mut img,
                    left: cut,
                };
                let done = convert(&mut dev, NEW, |_| Ok(()));
                assert_eq!(done.is_ok(), cut == writes, "cut {cut}");
                // Readable, either as before or converted, with the same Toren entry.
                let (status, found) = installed(&mut img);
                assert!(found == Some(old) || found == Some(new), "cut {cut}");
                assert_eq!(status & !CONVERT_STATUS, 0, "cut {cut}");
                assert_eq!(toren_entry(&mut img), toren, "cut {cut}");
                // Cut off a second time, on the state the first cut left, then finished.
                let mut dev = Cut {
                    img: &mut img,
                    left: cut / 2,
                };
                assert!(convert(&mut dev, NEW, |_| Ok(())).is_err());
                assert_eq!(toren_entry(&mut img), toren, "cut {cut}");
                convert(&mut img, NEW, |_| Ok(())).unwrap();
                assert_eq!(installed(&mut img), (0, Some(new)), "cut {cut}");
                assert_eq!(toren_entry(&mut img), toren);
                assert_eq!(img.at(0), &mbr[..]);
            }
            let t = read(&mut img).unwrap();
            let guids: Vec<_> = (0..4)
                .map(|n| entry(&mut img, &t, n).unwrap().unwrap().guid)
                .collect();
            assert_eq!(guids, [[8; 16], [9; 16], [21; 16], [22; 16]]);
            assert_eq!(
                header(&mut img, &mut [0; MAX_SECTOR], 1)
                    .unwrap()
                    .unwrap()
                    .disk_guid,
                [7; 16]
            );
        }
    }

    #[test]
    fn a_disk_without_the_old_layout_is_not_converted() {
        let mut img = Image::new(512, 1400 * MIB / 512);
        let before = img.data.clone();
        assert!(convert(&mut img, [[1; 16]; 2], |_| Ok(())).is_err());
        assert!(img.data == before);
        create(&mut img, [1; 16], [2; 16]).unwrap();
        let before = img.data.clone();
        assert!(convert(&mut img, [[1; 16]; 2], |_| Ok(())).is_err());
        assert!(img.data == before);
    }

    #[test]
    fn erase_removes_a_foreign_table() {
        let mut img = Image::new(512, 64 * MIB / 512);
        let e = |kind, first, last| NewEntry {
            kind,
            guid: [1; 16],
            first,
            last,
            name: "w",
        };
        let parts = [e(EFI_SYSTEM, 2048, 4095), e(MS_BASIC_DATA, 4096, 100_000)];
        write_table(&mut img, [1; 16], &parts).unwrap();
        // Where an ISO says that it is one.
        img.at(64)[1..6].copy_from_slice(b"CD001");
        assert_eq!(read(&mut img).unwrap().used, 2);
        erase(&mut img).unwrap();
        assert!(img.data[..64 * 1024].iter().all(|&b| b == 0));
        assert_eq!(read(&mut img).unwrap().kind, Kind::None);
    }

    #[test]
    fn write_table_refuses_bad_entries() {
        let mut img = Image::new(512, 64 * MIB / 512);
        let last = img.sectors() - 34;
        let e = |first, last| NewEntry {
            kind: TOREN_TFS,
            guid: [1; 16],
            first,
            last,
            name: "x",
        };
        for bad in [
            &[e(33, 100)][..],
            &[e(2048, last + 1)],
            &[e(4096, 2048)],
            &[e(2048, 4095), e(4000, 8000)],
        ] {
            assert!(write_table(&mut img, [1; 16], bad).is_err());
        }
        assert!(img.data.iter().all(|&b| b == 0));
        // None at all is a table too, that partitions are added to later.
        write_table(&mut img, [1; 16], &[]).unwrap();
        let table = read(&mut img).unwrap();
        assert_eq!((table.kind, table.status, table.used), (Kind::Gpt, 0, 0));
    }

    /// A large disk of which only the written sectors take memory.
    #[derive(Clone, PartialEq, Eq)]
    struct Sparse {
        size: u64,
        sectors: u64,
        data: BTreeMap<u64, Vec<u8>>,
    }

    impl Sparse {
        fn new(size: u64, sectors: u64) -> Sparse {
            Sparse {
                size,
                sectors,
                data: BTreeMap::new(),
            }
        }
        fn at(&mut self, lba: u64) -> &mut [u8] {
            assert!(lba < self.sectors);
            let size = self.size as usize;
            self.data.entry(lba).or_insert_with(|| vec![0; size])
        }
        /// Put an entry into both copies, as another system does it.
        fn put(&mut self, slot: usize, kind: Guid, first: u64, last: u64) {
            let last_lba = self.sectors - 1;
            for at in [1, last_lba] {
                let array = u64_at(self.at(at), 72);
                let per = self.size as usize / ENTRY;
                let e = &mut self.at(array + (slot / per) as u64)[slot % per * ENTRY..][..ENTRY];
                e[..16].copy_from_slice(&kind);
                e[32..40].copy_from_slice(&first.to_le_bytes());
                e[40..48].copy_from_slice(&last.to_le_bytes());
                let mut crc = !0;
                for lba in array..array + STANDARD_ARRAY / self.size {
                    crc = crc32_update(crc, self.at(lba));
                }
                let h = self.at(at);
                h[88..92].copy_from_slice(&(!crc).to_le_bytes());
                h[16..20].fill(0);
                let crc = crc32(&h[..92]);
                h[16..20].copy_from_slice(&crc.to_le_bytes());
            }
        }
    }

    impl Sectors for Sparse {
        fn sector_size(&self) -> u64 {
            self.size
        }
        fn sectors(&self) -> u64 {
            self.sectors
        }
        fn read(&mut self, lba: u64, buf: &mut [u8]) -> Result<(), &'static str> {
            assert_eq!(buf.len() as u64, self.size);
            match self.data.get(&lba) {
                Some(sector) => buf.copy_from_slice(sector),
                None => buf.fill(0),
            }
            Ok(())
        }
        fn write(&mut self, lba: u64, buf: &[u8]) -> Result<(), &'static str> {
            assert_eq!(buf.len() as u64, self.size);
            self.at(lba).copy_from_slice(buf);
            Ok(())
        }
    }

    impl Sparse {
        fn guid(&mut self, slot: usize) -> Guid {
            raw_entries(self)[slot][16..32].try_into().unwrap()
        }
    }

    /// A disk like Windows leaves it: a start partition, reserved space, data, room, recovery, and
    /// a little room at the end. Entry 4 (0-based 3) is empty, as after a partition was removed.
    fn beside(size: u64) -> Sparse {
        let mut img = Sparse::new(size, 6144 * MIB / size);
        write_table(&mut img, [7; 16], &[part(size, EFI_SYSTEM, 1, 100)]).unwrap();
        let at = |mib: u64| mib * MIB / size;
        img.put(1, MS_RESERVED, at(101), at(117) - 1);
        img.put(2, MS_BASIC_DATA, at(117), at(500) - 1);
        // Neither starts nor ends on a whole MiB.
        img.put(4, MS_BASIC_DATA, at(3500) - 3, at(4000) + 5);
        assert_eq!(read(&mut img).unwrap().status, 0);
        img
    }

    fn part(size: u64, kind: Guid, from: u64, mib: u64) -> NewEntry<'static> {
        NewEntry {
            kind,
            guid: [9; 16],
            first: from * MIB / size,
            last: (from + mib) * MIB / size - 1,
            name: "x",
        }
    }

    fn find_room(img: &mut Sparse) -> Result<Room, NoRoom> {
        let mut buf = [0; MAX_SECTOR];
        let table = read(img).unwrap();
        let half = half_added(img, &table, &mut buf).unwrap().is_some();
        super::room(img, &table, half, None, &mut buf).unwrap()
    }

    const GUIDS: [Guid; PARTS] = [[21; 16], [22; 16], [23; 16], [24; 16], [25; 16]];

    #[test]
    fn the_largest_free_space_is_found_and_aligned() {
        for size in [512, 4096] {
            let mut img = beside(size);
            let found = find_room(&mut img).unwrap();
            assert_eq!(found.area, (500 * MIB / size, 3499 * MIB / size - 1));
            assert_eq!(found.entries, [3, 5, 6, 7, 8]);
            // The space after the last partition, when the one between is taken.
            let at = |mib: u64| mib * MIB / size;
            img.put(3, MS_BASIC_DATA, at(500), at(3400));
            let found = find_room(&mut img).unwrap();
            assert_eq!(found.area, (at(4001), at(6143) - 1));
            assert_eq!(found.entries, [5, 6, 7, 8, 9]);
            img.put(5, MS_BASIC_DATA, at(4500), at(4600));
            assert_eq!(find_room(&mut img), Err(NoRoom::Small));
        }
    }

    #[test]
    fn a_free_space_that_is_asked_for() {
        for size in [512, 4096] {
            let mut img = beside(size);
            let at = |mib: u64| mib * MIB / size;
            let mut buf = [0; MAX_SECTOR];
            let table = read(&mut img).unwrap();
            let mut from = |lba| super::room(&mut img, &table, false, Some(lba), &mut buf).unwrap();
            assert_eq!(from(at(4001)).map(|r| r.area), Ok((at(4001), at(6143) - 1)));
            assert_eq!(from(at(600)).map(|r| r.area), Ok((at(600), at(3499) - 1)));
            // In a partition, not on a whole MiB, and too near the end.
            for lba in [at(200), at(4001) + 1, at(6000), at(6143)] {
                assert_eq!(from(lba), Err(NoRoom::Small));
            }
        }
    }

    #[test]
    fn disks_that_nothing_is_added_to() {
        let mut img = Sparse::new(512, 2048 * MIB / 512);
        assert_eq!(find_room(&mut img), Err(NoRoom::NoGpt));
        img.at(0)[450] = 0x07;
        img.at(0)[510..].copy_from_slice(&[0x55, 0xAA]);
        assert_eq!(find_room(&mut img), Err(NoRoom::NoGpt));
        // Damage that is not from a cut-off installation.
        let break_it: [fn(&mut Sparse); 4] = [
            |img| img.at(1)[40] ^= 1,
            |img| {
                let last = img.sectors - 1;
                img.at(last)[40] ^= 1
            },
            |img| img.at(0).fill(0),
            |img| img.at(2)[40] ^= 1,
        ];
        for change in break_it {
            let mut img = beside(512);
            change(&mut img);
            assert_eq!(find_room(&mut img), Err(NoRoom::NotIntact));
        }
        // A disk that already has Toren, or a slot of it.
        for kind in [TOREN_TFS, TOREN_SLOT] {
            let mut img = beside(512);
            img.put(5, kind, 4100 * 2048, 4200 * 2048);
            assert_eq!(find_room(&mut img), Err(NoRoom::Installed));
        }
        // No places left in the array.
        let mut img = beside(512);
        for i in 5..126 {
            let at = 4100 * 2048 + i as u64 * 8;
            img.put(i, MS_BASIC_DATA, at, at + 7);
        }
        assert_eq!(find_room(&mut img), Err(NoRoom::Full));
    }

    /// Every entry, with its raw bytes.
    fn raw_entries(img: &mut Sparse) -> Vec<Vec<u8>> {
        let table = read(img).unwrap();
        (table.entries_lba..table.entries_lba + STANDARD_ARRAY / img.size)
            .flat_map(|lba| img.at(lba).to_vec())
            .collect::<Vec<_>>()
            .chunks(ENTRY)
            .map(|e| e.to_vec())
            .collect()
    }

    fn try_add(
        dev: &mut impl Sectors,
        table: &Table,
        room: &Room,
        layout: &Layout,
    ) -> Result<(), &'static str> {
        super::add(dev, table, room, layout, GUIDS, |_| Ok(()))
    }

    #[test]
    fn toren_is_added_beside_the_others() {
        for size in [512, 4096] {
            let mut img = beside(size);
            let before = raw_entries(&mut img);
            let mbr = img.at(0).to_vec();
            let table = read(&mut img).unwrap();
            let room = find_room(&mut img).unwrap();
            // Not all of it: 2 GiB.
            let area = (room.area.0, room.area.0 + 2048 * MIB / size - 1);
            let layout = layout_in(size, area).unwrap().with_swap(size, 256 * MIB);
            assert_eq!(layout.swap, Some((area.1 + 1 - 256 * MIB / size, area.1)));
            assert_eq!(layout.toren.1 + 1, area.1 + 1 - 256 * MIB / size);
            try_add(&mut img, &table, &room, &layout).unwrap();
            let after = raw_entries(&mut img);
            for (slot, (old, new)) in before.iter().zip(&after).enumerate() {
                match room.entries.iter().position(|&e| e as usize == slot) {
                    Some(i) => assert_eq!(new[16..32], GUIDS[i]),
                    None => assert_eq!(old, new, "entry {slot}"),
                }
            }
            assert_eq!(img.at(0), mbr);
            assert_eq!(img.at(1)[56..72], [7; 16]);
            assert_eq!(installed(&mut img), (0, Some(layout)));
            assert_eq!(read(&mut img).unwrap().used, 9);
            assert_eq!(find_room(&mut img), Err(NoRoom::Installed));
        }
    }

    #[test]
    fn how_much_is_for_swapping() {
        const GIB: u64 = 1 << 30;
        assert_eq!(swap_bytes(GIB, 1000 * GIB), 2 * GIB);
        assert_eq!(swap_bytes(8 * GIB, 1000 * GIB), 8 * GIB);
        assert_eq!(swap_bytes(64 * GIB, 1000 * GIB), 16 * GIB);
        assert_eq!(swap_bytes(8 * GIB, 32 * GIB), 4 * GIB);
        // The Toren partition keeps what it needs.
        let all = install_layout(512, 3 * GIB / 512).unwrap();
        assert!(all.with_swap(512, GIB).swap.is_some());
        assert_eq!(all.with_swap(512, 2 * GIB), all);
        assert_eq!(all.with_swap(512, MIB - 1), all);
        assert_eq!(all.with_swap(512, GIB).last(), all.toren.1);
    }

    #[test]
    fn a_table_that_changed_is_not_written() {
        let mut img = beside(512);
        let table = read(&mut img).unwrap();
        let room = find_room(&mut img).unwrap();
        let layout = layout_in(512, room.area).unwrap();
        let wrong = Room {
            area: (room.area.0 - 2048, room.area.1),
            ..room
        };
        let outside = layout_in(512, (room.area.0, room.area.1 + 2048)).unwrap();
        img.put(5, MS_BASIC_DATA, 4100 * 2048, 4200 * 2048);
        let now = read(&mut img).unwrap();
        let data = img.clone();
        assert!(try_add(&mut img, &table, &room, &layout).is_err());
        assert!(try_add(&mut img, &now, &wrong, &layout).is_err());
        assert!(try_add(&mut img, &now, &room, &outside).is_err());
        assert!(img == data);
    }

    #[test]
    fn an_added_table_cut_off_at_any_write_is_mended() {
        for size in [512, 4096] {
            let start = beside(size);
            let table = read(&mut beside(size)).unwrap();
            let mut img = beside(size);
            let old = raw_entries(&mut img);
            let room = find_room(&mut img).unwrap();
            let layout = layout_in(size, room.area)
                .unwrap()
                .with_swap(size, 64 * MIB);
            // The last sector of an array is the 32nd, or the 4th.
            let writes = 2 * (16384 / size as usize + 1);
            for left in 0..=writes {
                img = start.clone();
                let mut cut = Cut {
                    img: &mut img,
                    left,
                };
                let done = try_add(&mut cut, &table, &room, &layout);
                assert_eq!(done.is_ok(), left == writes);
                let now = read(&mut img).unwrap();
                assert_eq!(now.kind, Kind::Gpt, "{left}");
                // Whatever is valid is the old table or the new one.
                let found = installed(&mut img).1;
                assert!(found.is_none() || now.status == 0, "{left}");
                let half = half_added(&mut img, &now, &mut [0; MAX_SECTOR]).unwrap();
                assert_eq!(half.is_some(), now.status != 0, "{left}");
                if let Some(half) = half {
                    assert_eq!(half == Half::Forward, left > writes / 2 - 1, "{left}");
                    // Cut off again while it is mended, and then done.
                    for left in [1, 3, 100] {
                        let mut cut = Cut {
                            img: &mut img,
                            left,
                        };
                        let _ = mend(&mut cut, half, |_| Ok(()));
                        let now = read(&mut img).unwrap();
                        let again = half_added(&mut img, &now, &mut [0; MAX_SECTOR]).unwrap();
                        assert_eq!(again, (now.status != 0).then_some(half));
                    }
                }
                let whole = read(&mut img).unwrap();
                assert_eq!(whole.status, 0);
                if raw_entries(&mut img) == old {
                    assert_eq!(whole, table);
                } else {
                    assert_eq!(installed(&mut img), (0, Some(layout)));
                }
            }
        }
    }

    fn free_spaces(img: &mut Sparse) -> Vec<Range> {
        let table = read(img).unwrap();
        let mut all = Vec::new();
        free(img, &table, &mut [0; MAX_SECTOR], |space| all.push(space)).unwrap();
        all
    }

    fn new_part(size: u64, from: u64, mib: u64) -> Edit<'static> {
        Edit::Create(NewEntry {
            guid: [31; 16],
            name: "Games",
            ..part(size, MS_BASIC_DATA, from, mib)
        })
    }

    #[test]
    fn partitions_come_and_go() {
        for size in [512, 4096] {
            let at = |mib: u64| mib * MIB / size;
            let mut img = beside(size);
            let start = img.clone();
            let spaces = vec![(at(500), at(3499) - 1), (at(4001), at(6143) - 1)];
            assert_eq!(free_spaces(&mut img), spaces);
            let table = read(&mut img).unwrap();
            let before = raw_entries(&mut img);
            // In the middle of the second space, in the first empty place.
            let new = new_part(size, 4100, 1000);
            assert_eq!(
                edit(&mut img, &table, &new, &mut [0; MAX_SECTOR], |_| Ok(())),
                Ok(3)
            );
            let now = read(&mut img).unwrap();
            assert_eq!((now.status, now.used), (0, 5));
            let after = raw_entries(&mut img);
            for (slot, (old, new)) in before.iter().zip(&after).enumerate() {
                assert_eq!(old == new, slot != 3, "entry {slot}");
            }
            let (a, b) = ((at(4001), at(4100) - 1), (at(5100), at(6143) - 1));
            assert_eq!(free_spaces(&mut img), [spaces[0], a, b]);
            // Shown before, or not what is there: nothing is written.
            let data = img.clone();
            for (table, wrong) in [
                (&table, Edit::Delete(3, [31; 16])),
                (&now, Edit::Delete(3, [32; 16])),
                (&now, Edit::Delete(5, [0; 16])),
                (&now, new_part(size, 5000, 200)),
                (&now, new_part(size, 6000, 144)),
                (&now, new_part(size, 0, 1)),
                (&now, new_part(size, 5200, 0)),
            ] {
                assert!(
                    edit(&mut img, table, &wrong, &mut [0; MAX_SECTOR], |_| Ok(())).is_err(),
                    "{wrong:?}"
                );
            }
            let Edit::Create(mut odd) = new_part(size, 5200, 100) else {
                unreachable!()
            };
            odd.first += 1;
            assert!(
                edit(
                    &mut img,
                    &now,
                    &Edit::Create(odd),
                    &mut [0; MAX_SECTOR],
                    |_| Ok(())
                )
                .is_err()
            );
            assert!(img == data);
            // Away again: byte for byte as it was.
            assert_eq!(
                edit(
                    &mut img,
                    &now,
                    &Edit::Delete(3, [31; 16]),
                    &mut [0; MAX_SECTOR],
                    |_| Ok(())
                ),
                Ok(3)
            );
            assert!(raw_entries(&mut img) == before && read(&mut img).unwrap() == table);
            assert!(img.at(1) == start.clone().at(1));
        }
    }

    #[test]
    fn a_change_cut_off_at_any_write_is_made_or_not() {
        for size in [512, 4096] {
            let start = beside(size);
            let table = read(&mut beside(size)).unwrap();
            let old = raw_entries(&mut beside(size));
            for change in [
                new_part(size, 1000, 500),
                Edit::Delete(2, start.clone().guid(2)),
            ] {
                let mut img = start.clone();
                edit(&mut img, &table, &change, &mut [0; MAX_SECTOR], |_| Ok(())).unwrap();
                let new = raw_entries(&mut img);
                let writes = 2 * (16384 / size as usize + 1);
                for left in 0..=writes {
                    let mut img = start.clone();
                    let mut cut = Cut {
                        img: &mut img,
                        left,
                    };
                    let done = edit(&mut cut, &table, &change, &mut [0; MAX_SECTOR], |_| Ok(()));
                    assert_eq!(done.is_ok(), left == writes);
                    let mut now = read(&mut img).unwrap();
                    assert_eq!(now.kind, Kind::Gpt, "{left}");
                    while let Some(half) =
                        half_edited(&mut img, &now, &mut [0; MAX_SECTOR]).unwrap()
                    {
                        // Cut off again while it is mended, and then done.
                        let mut cut = Cut {
                            img: &mut img,
                            left: 2,
                        };
                        let _ = mend(&mut cut, half, |_| Ok(()));
                        let _ = mend(&mut img, half, |_| Ok(()));
                        now = read(&mut img).unwrap();
                    }
                    assert_eq!(now.status, 0, "{left}");
                    let found = raw_entries(&mut img);
                    let made = left > writes / 2 && found != old;
                    assert!(
                        found == if made { new.clone() } else { old.clone() },
                        "{left}"
                    );
                }
            }
        }
    }

    #[test]
    fn an_installation_is_known_only_when_its_parts_fit_together() {
        let size = 512;
        let mut img = beside(size);
        let room = find_room(&mut img).unwrap();
        let table = read(&mut img).unwrap();
        let layout = layout_in(size, room.area).unwrap();
        try_add(&mut img, &table, &room, &layout).unwrap();
        let ok = img.clone();
        let [a, _] = layout.slots.unwrap();
        let e = room.entries.map(|e| e as usize);
        // A second start partition of another system is no hindrance.
        img.put(20, EFI_SYSTEM, 4100 * 2048, 4200 * 2048);
        assert_eq!(installed(&mut img), (0, Some(layout)));
        let wrong: [(usize, Guid, u64, u64); 5] = [
            (20, TOREN_TFS, 4100 * 2048, 4200 * 2048),
            (20, TOREN_SLOT, 4100 * 2048, 4200 * 2048),
            (e[0], MS_BASIC_DATA, layout.esp.0, layout.esp.1),
            (e[2], TOREN_SLOT, a.0, a.1 - 2048),
            (e[1], TOREN_TFS, layout.toren.0 + 2048, layout.toren.1),
        ];
        for (slot, kind, first, last) in wrong {
            img = ok.clone();
            img.put(slot, kind, first, last);
            assert_eq!(installed(&mut img), (0, None), "{slot}");
        }
        // Damaged: only the layout that `convert` makes may be used then.
        img = ok.clone();
        let last = img.sectors - 1;
        img.at(last)[40] ^= 1;
        assert_eq!(installed(&mut img), (BACKUP_BAD, None));
    }
}
