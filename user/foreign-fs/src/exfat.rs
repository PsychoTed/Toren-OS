// SPDX-License-Identifier: MIT OR Apache-2.0
//! exFAT, Toren's own reader (the exFAT preview in `hadris-fat` silently
//! ends a listing at an entry set it cannot parse, docs/FOREIGN_FS.md).
//!
//! Follows Microsoft's "exFAT file system specification" (2019): boot
//! region with checksum, FAT chains or contiguous (`NoFatChain`)
//! allocations, entry sets of a File entry, a Stream Extension entry and
//! File Name entries, verified by their checksum. Bytes between a file's
//! valid data length and its size read as zeros, as the specification says.

use alloc::string::String;
use alloc::vec;
use alloc::vec::Vec;

use crate::io::Cursor;
use crate::{Disk, Entry, EntryKind, Error, Info, Kind, civil_to_unix, expected_len};

mod write;
pub(crate) use write::Writable;

const ENTRY: usize = 32;

/// Entry types (TypeCode, TypeImportance, TypeCategory and InUse bits).
const TYPE_END: u8 = 0x00;
const TYPE_LABEL: u8 = 0x83;
const TYPE_FILE: u8 = 0x85;
const TYPE_STREAM: u8 = 0xC0;
const TYPE_NAME: u8 = 0xC1;
const IN_USE: u8 = 0x80;
/// TypeImportance: set for benign entries, which a reader may skip.
const BENIGN: u8 = 0x20;
/// TypeCategory: set for secondary entries.
const SECONDARY: u8 = 0x40;

const ATTR_DIRECTORY: u16 = 0x10;
/// GeneralSecondaryFlags of the Stream Extension entry.
const NO_FAT_CHAIN: u8 = 0x02;
/// VolumeFlags in the boot sector.
const VOLUME_DIRTY: u16 = 0x02;
const ACTIVE_FAT: u16 = 0x01;

/// The specification's limit for ClusterCount (2^32 - 11). Cluster numbers start at 2, so the
/// number after a valid one also fits in 32 bits.
const MAX_CLUSTERS: u32 = 0xFFFF_FFF5;

/// The specification's limit for a directory's size.
const MAX_DIR_BYTES: u64 = 256 << 20;

fn le16(b: &[u8], at: usize) -> u16 {
    u16::from_le_bytes([b[at], b[at + 1]])
}

fn le32(b: &[u8], at: usize) -> u32 {
    u32::from_le_bytes([b[at], b[at + 1], b[at + 2], b[at + 3]])
}

fn le64(b: &[u8], at: usize) -> u64 {
    let mut bytes = [0u8; 8];
    bytes.copy_from_slice(&b[at..at + 8]);
    u64::from_le_bytes(bytes)
}

/// Where a file's or directory's clusters are.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct Alloc {
    first: u32,
    /// Contiguous from `first`; the FAT is not used.
    contiguous: bool,
    /// Bytes allocated that hold data (the size; `None` for the root
    /// directory, whose size is its cluster chain).
    size: Option<u64>,
}

/// A parsed entry set.
#[derive(Clone, Debug)]
struct Node {
    name: String,
    name_lossy: bool,
    directory: bool,
    /// An unrecognized critical secondary entry: the file cannot be read.
    unknown_critical: bool,
    alloc: Alloc,
    valid_length: u64,
    modified: Option<i64>,
    /// Byte offset of the File entry in its directory, and the set's secondary count.
    at: u64,
    secondaries: usize,
}

pub(crate) struct ExFatFs<D: Disk> {
    io: Cursor<D>,
    sector_shift: u32,
    cluster_shift: u32,
    fat_start: u64,
    heap_start: u64,
    cluster_count: u32,
    root: u32,
    /// Boot sector fields the writer needs: NumberOfFats and VolumeFlags.
    fats: u8,
    flags: u16,
    /// Set by `open_writable`.
    w: Option<alloc::boxed::Box<Writable>>,
}

impl<D: Disk> ExFatFs<D> {
    pub(crate) fn open(mut io: Cursor<D>) -> Result<(Self, Info), Error> {
        let mut boot = [0u8; 512];
        io.read_at(0, &mut boot).map_err(|_| Error::Io)?;
        if &boot[3..11] != b"EXFAT   "
            || boot[11..64].iter().any(|&b| b != 0)
            || le16(&boot, 510) != 0xAA55
        {
            return Err(Error::Corrupt);
        }
        let sector_shift = u32::from(boot[108]);
        let cluster_shift = u32::from(boot[109]);
        if !(9..=12).contains(&sector_shift) || sector_shift + cluster_shift > 25 {
            return Err(Error::Corrupt);
        }
        let fats = boot[110];
        if fats != 1 && fats != 2 {
            return Err(Error::Corrupt);
        }
        let sector = 1u64 << sector_shift;
        verify_boot_checksum(&mut io, sector)?;

        let flags = le16(&boot, 106);
        let fat_offset = u64::from(le32(&boot, 80));
        let fat_length = u64::from(le32(&boot, 84));
        let heap_offset = u64::from(le32(&boot, 88));
        let cluster_count = le32(&boot, 92);
        let root = le32(&boot, 96);
        // The second FAT is the active one when the flag says so (TexFAT).
        let active = if fats == 2 && flags & ACTIVE_FAT != 0 {
            fat_offset + fat_length
        } else {
            fat_offset
        };
        let fs = ExFatFs {
            sector_shift,
            cluster_shift,
            fat_start: active << sector_shift,
            heap_start: heap_offset << sector_shift,
            cluster_count,
            root,
            fats,
            flags,
            w: None,
            io,
        };
        // Everything the boot sector points at must lie on the partition.
        let heap_end =
            (u64::from(cluster_count) << (sector_shift + cluster_shift)).checked_add(fs.heap_start);
        let fat_end = (u64::from(cluster_count) + 2) * 4 + fs.fat_start;
        if cluster_count == 0
            || cluster_count > MAX_CLUSTERS
            || fat_length * sector < (u64::from(cluster_count) + 2) * 4
            || heap_end.is_none_or(|end| end > fs.io.disk_size())
            || fat_end > fs.io.disk_size()
            || !fs.valid_cluster(root)
        {
            return Err(Error::Corrupt);
        }
        let mut fs = fs;
        let label = fs.label()?;
        let dirty = flags & VOLUME_DIRTY != 0;
        Ok((
            fs,
            Info {
                kind: Kind::ExFat,
                label,
                dirty,
            },
        ))
    }

    fn valid_cluster(&self, cluster: u32) -> bool {
        cluster >= 2 && cluster - 2 < self.cluster_count
    }

    fn cluster_bytes(&self) -> u64 {
        1u64 << (self.sector_shift + self.cluster_shift)
    }

    fn cluster_offset(&self, cluster: u32) -> u64 {
        self.heap_start + (u64::from(cluster - 2) << (self.sector_shift + self.cluster_shift))
    }

    /// The next cluster in a FAT chain, or `None` at its end.
    fn next(&mut self, cluster: u32) -> Result<Option<u32>, Error> {
        let mut entry = [0u8; 4];
        self.io
            .read_at(self.fat_start + u64::from(cluster) * 4, &mut entry)
            .map_err(|_| Error::Io)?;
        match u32::from_le_bytes(entry) {
            0xFFFF_FFFF => Ok(None),
            next if self.valid_cluster(next) => Ok(Some(next)),
            _ => Err(Error::Corrupt), // free, bad or out of range inside a chain
        }
    }

    /// Read `buf.len()` bytes of an allocation from byte `offset`. `walk`
    /// caches the last cluster found, so sequential reads do not walk the
    /// chain from its start each time.
    fn read_alloc(
        &mut self,
        alloc: Alloc,
        walk: &mut Walk,
        offset: u64,
        buf: &mut [u8],
    ) -> Result<(), Error> {
        let mut done = 0;
        while done < buf.len() {
            let (disk_at, room) = self.locate(alloc, walk, offset + done as u64)?;
            let n = room.min(buf.len() - done);
            self.io
                .read_at(disk_at, &mut buf[done..done + n])
                .map_err(|_| Error::Io)?;
            done += n;
        }
        Ok(())
    }

    /// The disk offset of byte `at` of an allocation, and how many bytes from there stay in
    /// its cluster.
    fn locate(&mut self, alloc: Alloc, walk: &mut Walk, at: u64) -> Result<(u64, usize), Error> {
        let cluster_bytes = self.cluster_bytes();
        {
            let index = at >> (self.sector_shift + self.cluster_shift);
            let cluster = if alloc.contiguous {
                let cluster = u64::from(alloc.first) + index;
                match u32::try_from(cluster) {
                    Ok(cluster) if self.valid_cluster(cluster) => cluster,
                    _ => return Err(Error::Corrupt),
                }
            } else {
                // From the entry set, so any number; `next` checks the ones after it.
                if !self.valid_cluster(alloc.first) {
                    return Err(Error::Corrupt);
                }
                if walk.index > index || walk.cluster == 0 {
                    *walk = Walk {
                        index: 0,
                        cluster: alloc.first,
                    };
                }
                while walk.index < index {
                    walk.cluster = self.next(walk.cluster)?.ok_or(Error::Corrupt)?;
                    walk.index += 1;
                }
                walk.cluster
            };
            let within = at % cluster_bytes;
            let room = usize::try_from(cluster_bytes - within).unwrap_or(usize::MAX);
            Ok((self.cluster_offset(cluster) + within, room))
        }
    }

    /// Call `each` with every entry set of a directory, in order. Stops at
    /// the end marker, the end of the directory, or when `each` says so.
    fn walk_dir(&mut self, dir: Alloc, each: &mut dyn FnMut(Node) -> bool) -> Result<(), Error> {
        let limit = dir.size.unwrap_or(MAX_DIR_BYTES).min(MAX_DIR_BYTES);
        let mut walk = Walk::default();
        let mut offset = 0u64;
        let mut record = [0u8; ENTRY];
        loop {
            if offset + ENTRY as u64 > limit || !self.dir_has(dir, &mut walk, offset)? {
                return Ok(());
            }
            self.read_alloc(dir, &mut walk, offset, &mut record)?;
            let at = offset;
            offset += ENTRY as u64;
            match record[0] {
                TYPE_END => return Ok(()),
                TYPE_FILE => {}
                _ => continue, // primaries Toren does not list, deleted entries, stray secondaries
            }
            let count = usize::from(record[1]);
            if !(2..=18).contains(&count) {
                return Err(Error::Corrupt);
            }
            let mut set = vec![0u8; (count + 1) * ENTRY];
            set[..ENTRY].copy_from_slice(&record);
            let rest_len = (count * ENTRY) as u64;
            if offset + rest_len > limit {
                return Err(Error::Corrupt);
            }
            for i in 0..count {
                if !self.dir_has(dir, &mut walk, offset)? {
                    return Err(Error::Corrupt);
                }
                self.read_alloc(
                    dir,
                    &mut walk,
                    offset,
                    &mut set[(i + 1) * ENTRY..(i + 2) * ENTRY],
                )?;
                offset += ENTRY as u64;
            }
            let mut node = parse_set(&set)?;
            node.at = at;
            if !each(node) {
                return Ok(());
            }
        }
    }

    /// Whether a directory without a known size (the root) has a byte at
    /// `offset`: its chain is long enough.
    fn dir_has(&mut self, dir: Alloc, walk: &mut Walk, offset: u64) -> Result<bool, Error> {
        if dir.size.is_some() {
            return Ok(true);
        }
        let index = offset >> (self.sector_shift + self.cluster_shift);
        if walk.index > index || walk.cluster == 0 {
            *walk = Walk {
                index: 0,
                cluster: dir.first,
            };
        }
        while walk.index < index {
            match self.next(walk.cluster)? {
                Some(next) => {
                    walk.cluster = next;
                    walk.index += 1;
                }
                None => return Ok(false),
            }
        }
        Ok(true)
    }

    fn root_alloc(&self) -> Alloc {
        Alloc {
            first: self.root,
            contiguous: false,
            size: None,
        }
    }

    fn label(&mut self) -> Result<String, Error> {
        let root = self.root_alloc();
        let mut walk = Walk::default();
        let mut record = [0u8; ENTRY];
        let mut offset = 0;
        // The label is among the first entries; do not read a huge root for it.
        while offset < 64 * ENTRY as u64 && self.dir_has(root, &mut walk, offset)? {
            self.read_alloc(root, &mut walk, offset, &mut record)?;
            offset += ENTRY as u64;
            match record[0] {
                TYPE_END => break,
                TYPE_LABEL => {
                    let count = usize::from(record[1]).min(11);
                    let units: Vec<u16> = (0..count).map(|i| le16(&record, 2 + 2 * i)).collect();
                    return Ok(String::from_utf16_lossy(&units));
                }
                _ => {}
            }
        }
        Ok(String::new())
    }

    /// The entry set at `parts`; `None` for the root.
    fn resolve(&mut self, parts: &[&str]) -> Result<Option<Node>, Error> {
        Ok(self.resolve_in(parts)?.0)
    }

    /// Like `resolve`, with the directory the entry set is in (the root's for the root).
    fn resolve_in(&mut self, parts: &[&str]) -> Result<(Option<Node>, Alloc), Error> {
        let mut current: Option<Node> = None;
        let mut parent = self.root_alloc();
        for part in parts {
            let dir = match &current {
                None => self.root_alloc(),
                Some(node) if node.directory => node.alloc,
                Some(_) => return Err(Error::NotADirectory),
            };
            let mut exact = None;
            let mut folded = None;
            self.walk_dir(dir, &mut |node| {
                if node.name == *part {
                    exact = Some(node);
                    return false;
                }
                if folded.is_none() && fold_eq(&node.name, part) {
                    folded = Some(node);
                }
                true
            })?;
            current = Some(exact.or(folded).ok_or(Error::NotFound)?);
            parent = dir;
        }
        Ok((current, parent))
    }

    pub(crate) fn read_dir(
        &mut self,
        parts: &[&str],
        each: &mut dyn FnMut(Entry) -> bool,
    ) -> Result<(), Error> {
        let dir = match self.resolve(parts)? {
            None => self.root_alloc(),
            Some(node) if node.directory => node.alloc,
            Some(_) => return Err(Error::NotADirectory),
        };
        self.walk_dir(dir, &mut |node| each(to_entry(&node)))
    }

    pub(crate) fn metadata(&mut self, parts: &[&str]) -> Result<Entry, Error> {
        Ok(match self.resolve(parts)? {
            None => crate::fat::root_entry(),
            Some(node) => to_entry(&node),
        })
    }

    pub(crate) fn read(
        &mut self,
        parts: &[&str],
        offset: u64,
        buf: &mut [u8],
    ) -> Result<usize, Error> {
        let node = match self.resolve(parts)? {
            None => return Err(Error::IsADirectory),
            Some(node) if node.directory => return Err(Error::IsADirectory),
            Some(node) => node,
        };
        if node.unknown_critical {
            return Err(Error::Unsupported(
                "an exFAT entry type Toren does not know",
            ));
        }
        let size = node.alloc.size.unwrap_or(0);
        let want = expected_len(size, offset, buf.len());
        let buf = &mut buf[..want];
        // Data up to the valid length comes from the disk, the rest is zeros.
        let from_disk = expected_len(node.valid_length, offset, want);
        if from_disk > 0 {
            let mut walk = Walk::default();
            self.read_alloc(node.alloc, &mut walk, offset, &mut buf[..from_disk])?;
        }
        buf[from_disk..].fill(0);
        Ok(want)
    }
}

/// The last cluster a chain walk reached.
#[derive(Default)]
struct Walk {
    index: u64,
    cluster: u32,
}

/// The boot region checksum (sector 11) over sectors 0 to 10, without
/// VolumeFlags and PercentInUse, which change while mounted.
fn verify_boot_checksum<D: Disk>(io: &mut Cursor<D>, sector: u64) -> Result<(), Error> {
    let len = usize::try_from(sector).map_err(|_| Error::Corrupt)?;
    let mut region = vec![0u8; len * 12];
    io.read_at(0, &mut region).map_err(|_| Error::Io)?;
    let mut sum: u32 = 0;
    for (i, &byte) in region[..len * 11].iter().enumerate() {
        if i == 106 || i == 107 || i == 112 {
            continue;
        }
        sum = sum.rotate_right(1).wrapping_add(u32::from(byte));
    }
    let stored = &region[len * 11..];
    if stored.chunks(4).all(|word| le32(word, 0) == sum) {
        Ok(())
    } else {
        Err(Error::Corrupt)
    }
}

fn set_checksum(set: &[u8]) -> u16 {
    let mut sum: u16 = 0;
    for (i, &byte) in set.iter().enumerate() {
        if i == 2 || i == 3 {
            continue;
        }
        sum = sum.rotate_right(1).wrapping_add(u16::from(byte));
    }
    sum
}

/// Parse an entry set: File entry, Stream Extension, File Name entries, and
/// any other secondaries. A wrong checksum or a missing part is `Corrupt`:
/// never skipped silently, so a listing does not lose files without saying.
fn parse_set(set: &[u8]) -> Result<Node, Error> {
    if set_checksum(set) != le16(set, 2) {
        return Err(Error::Corrupt);
    }
    let file = &set[..ENTRY];
    let stream = &set[ENTRY..2 * ENTRY];
    if stream[0] != TYPE_STREAM {
        return Err(Error::Corrupt);
    }
    let name_len = usize::from(stream[3]);
    let size = le64(stream, 24);
    let valid_length = le64(stream, 8);
    if name_len == 0 || valid_length > size {
        return Err(Error::Corrupt);
    }
    let mut units = Vec::with_capacity(name_len);
    let mut unknown_critical = false;
    for secondary in set[2 * ENTRY..].chunks(ENTRY) {
        match secondary[0] {
            TYPE_NAME => {
                for i in 0..15 {
                    if units.len() < name_len {
                        units.push(le16(secondary, 2 + 2 * i));
                    }
                }
            }
            kind if kind & (IN_USE | SECONDARY) == IN_USE | SECONDARY && kind & BENIGN == 0 => {
                unknown_critical = true
            }
            kind if kind & IN_USE == 0 => return Err(Error::Corrupt), // a deleted entry inside a set
            _ => {} // benign secondaries (vendor extensions)
        }
    }
    if units.len() < name_len {
        return Err(Error::Corrupt);
    }
    let (name, name_lossy) = match String::from_utf16(&units) {
        Ok(name) => (name, false),
        Err(_) => (String::from_utf16_lossy(&units), true),
    };
    let directory = le16(file, 4) & ATTR_DIRECTORY != 0;
    let first = le32(stream, 20);
    Ok(Node {
        name,
        name_lossy,
        directory,
        unknown_critical,
        alloc: Alloc {
            first,
            contiguous: stream[1] & NO_FAT_CHAIN != 0,
            size: Some(size),
        },
        valid_length,
        modified: timestamp(le32(file, 12), file[21], file[23]),
        at: 0,
        secondaries: set.len() / ENTRY - 1,
    })
}

/// Seconds since 1970 from an exFAT timestamp, its 10 ms increment and its
/// UTC offset (local time if the offset is not valid).
fn timestamp(stamp: u32, _ten_ms: u8, utc_offset: u8) -> Option<i64> {
    let local = civil_to_unix(
        1980 + i64::from(stamp >> 25),
        (stamp >> 21) & 0xF,
        (stamp >> 16) & 0x1F,
        (stamp >> 11) & 0x1F,
        (stamp >> 5) & 0x3F,
        (stamp & 0x1F) * 2,
    )?;
    if utc_offset & 0x80 == 0 {
        return Some(local);
    }
    // Seven-bit signed count of 15-minute steps.
    let steps = i64::from(((utc_offset << 1) as i8) >> 1);
    Some(local - steps * 15 * 60)
}

/// Case-insensitive name comparison. exFAT compares through the volume's
/// up-case table; Rust's Unicode upper-casing agrees with the standard table
/// for the names people use. Two names that differ only in case cannot both
/// exist in one exFAT directory, so a looser match cannot pick a wrong file
/// when an exact match is tried first (as `resolve` does).
fn fold_eq(a: &str, b: &str) -> bool {
    a.chars()
        .flat_map(char::to_uppercase)
        .eq(b.chars().flat_map(char::to_uppercase))
}

fn to_entry(node: &Node) -> Entry {
    Entry {
        name: node.name.clone(),
        name_lossy: node.name_lossy,
        kind: if node.directory {
            EntryKind::Directory
        } else {
            EntryKind::File
        },
        size: if node.directory {
            0
        } else {
            node.alloc.size.unwrap_or(0)
        },
        modified: node.modified,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn timestamps_with_and_without_offset() {
        // 2026-12-18 06:30:00 = (46 << 25) | (12 << 21) | (18 << 16) | (6 << 11) | (30 << 5).
        let stamp = (46 << 25) | (12 << 21) | (18 << 16) | (6 << 11) | (30 << 5);
        assert_eq!(timestamp(stamp, 0, 0), Some(1_797_575_400));
        // UTC+1 (4 steps of 15 minutes), valid bit set.
        assert_eq!(timestamp(stamp, 0, 0x80 | 4), Some(1_797_575_400 - 3600));
        // UTC-5 (-20 steps, seven-bit two's complement 0x6C).
        assert_eq!(
            timestamp(stamp, 0, 0x80 | 0x6C),
            Some(1_797_575_400 + 5 * 3600)
        );
        assert_eq!(timestamp(0, 0, 0), None); // month 0
    }

    #[test]
    fn folding() {
        assert!(fold_eq("Räksmörgås.TXT", "RÄKSMÖRGÅS.txt"));
        assert!(!fold_eq("a", "b"));
    }
}
