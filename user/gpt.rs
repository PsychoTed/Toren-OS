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
pub const EFI_SYSTEM: Guid = guid(
    0xC12A_7328,
    0xF81F,
    0x11D2,
    [0xBA, 0x4B, 0x00, 0xA0, 0xC9, 0x3E, 0xC9, 0x3B],
);
pub const MS_BASIC_DATA: Guid = guid(
    0xEBD0_A0A2,
    0xB9E5,
    0x4433,
    [0x87, 0xC0, 0x68, 0xB6, 0xB7, 0x26, 0x99, 0xC7],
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

/// One MBR partition entry (only for listings).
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
    /// The four MBR entries (`Kind::Mbr` only).
    pub mbr: [MbrEntry; 4],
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
            mbr: [MbrEntry {
                kind: 0,
                first: 0,
                sectors: 0,
            }; 4],
        }
    }

    /// Whether a partition on this table may be written: both headers and the protective MBR
    /// are valid and agree. Anything less is served read-only.
    pub fn writable(&self) -> bool {
        self.kind == Kind::Gpt && self.status == 0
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
    /// Both headers describe the same table.
    fn agrees(&self, other: &Header) -> bool {
        self.first_usable == other.first_usable
            && self.last_usable == other.last_usable
            && self.disk_guid == other.disk_guid
            && self.slots == other.slots
            && self.entry_size == other.entry_size
            && self.entries_crc == other.entries_crc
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

/// Read and check the header in sector `at` and its entry array. `Ok(None)`: not a valid
/// header. `Err`: the disk failed to read.
fn header(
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
    let mut h = Header {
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
pub fn read(dev: &mut impl Sectors) -> Result<Table, &'static str> {
    let mut buf = [0u8; MAX_SECTOR];
    let sectors = dev.sectors();
    let b = sector(dev, &mut buf)?;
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
    let primary = header(dev, &mut buf, 1)?;
    let backup_at = match &primary {
        Some(p) if p.alternate > p.last_usable && p.alternate <= last => p.alternate,
        _ => last,
    };
    let mut backup = header(dev, &mut buf, backup_at)?;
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
            let b = sector(dev, &mut buf)?;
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
                let mut table = Table::new(Kind::Mbr);
                table.mbr = mbr;
                table.used = mbr.iter().filter(|m| m.kind != 0).count() as u32;
                table
            } else {
                Table::new(Kind::None)
            });
        }
    };
    if backup.is_some() && backup_at != last {
        status |= BACKUP_MOVED;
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
        mbr: [MbrEntry::default(); 4],
    })
}

/// One used entry, as read again for a listing.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Entry {
    /// Slot in the array, 0-based.
    pub slot: u32,
    pub kind: Guid,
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
                first: u64_at(e, 32),
                last: u64_at(e, 40),
                attributes: u64_at(e, 48),
                name: [0; 72],
            };
            entry.kind.copy_from_slice(&e[..16]);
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
/// scratch marker. Order: backup array and header, primary array and header, protective MBR
/// last, so a cut-off write leaves no protective MBR pointing at a half-written table.
pub fn create(
    dev: &mut impl Sectors,
    disk_guid: Guid,
    part_guid: Guid,
) -> Result<(u64, u64), &'static str> {
    let size = dev.sector_size();
    let sectors = dev.sectors();
    let mut buf = [0u8; MAX_SECTOR];
    sector(dev, &mut buf)?;
    let (first, last) = new_partition(size, sectors).ok_or("disk too small for a partition")?;
    let array = u64::from(NEW_SLOTS) * ENTRY as u64 / size;
    let first_usable = 2 + array;
    let last_usable = sectors - 2 - array;
    let mut entry = [0u8; ENTRY];
    entry[..16].copy_from_slice(&TOREN_TFS);
    entry[16..32].copy_from_slice(&part_guid);
    entry[32..40].copy_from_slice(&first.to_le_bytes());
    entry[40..48].copy_from_slice(&last.to_le_bytes());
    for (i, unit) in "Toren TFS".encode_utf16().enumerate() {
        entry[56 + 2 * i..58 + 2 * i].copy_from_slice(&unit.to_le_bytes());
    }
    let mut entries_crc = crc32_update(!0, &entry);
    for _ in 1..NEW_SLOTS {
        entries_crc = crc32_update(entries_crc, &[0; ENTRY]);
    }
    let entries_crc = !entries_crc;
    let write_array =
        |dev: &mut _, buf: &mut [u8; MAX_SECTOR], at: u64| -> Result<(), &'static str> {
            for i in 0..array {
                let b = &mut buf[..size as usize];
                b.fill(0);
                if i == 0 {
                    b[..ENTRY].copy_from_slice(&entry);
                }
                Sectors::write(dev, at + i, b)?;
            }
            Ok(())
        };
    let write_header =
        |dev: &mut _, buf: &mut [u8; MAX_SECTOR], at: u64, other: u64, entries: u64| {
            let b = &mut buf[..size as usize];
            b.fill(0);
            b[..8].copy_from_slice(b"EFI PART");
            b[8..12].copy_from_slice(&0x0001_0000u32.to_le_bytes());
            b[12..16].copy_from_slice(&92u32.to_le_bytes());
            b[24..32].copy_from_slice(&at.to_le_bytes());
            b[32..40].copy_from_slice(&other.to_le_bytes());
            b[40..48].copy_from_slice(&first_usable.to_le_bytes());
            b[48..56].copy_from_slice(&last_usable.to_le_bytes());
            b[56..72].copy_from_slice(&disk_guid);
            b[72..80].copy_from_slice(&entries.to_le_bytes());
            b[80..84].copy_from_slice(&NEW_SLOTS.to_le_bytes());
            b[84..88].copy_from_slice(&(ENTRY as u32).to_le_bytes());
            b[88..92].copy_from_slice(&entries_crc.to_le_bytes());
            let crc = crc32(&b[..92]);
            b[16..20].copy_from_slice(&crc.to_le_bytes());
            Sectors::write(dev, at, b)
        };
    let last_lba = sectors - 1;
    write_array(dev, &mut buf, last_usable + 1)?;
    write_header(dev, &mut buf, last_lba, 1, last_usable + 1)?;
    write_array(dev, &mut buf, 2)?;
    write_header(dev, &mut buf, 1, last_lba, 2)?;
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
    Ok((first, last))
}

#[cfg(test)]
mod tests {
    use super::*;
    extern crate std;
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
}
