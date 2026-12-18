// SPDX-License-Identifier: MIT OR Apache-2.0
//! Writing exFAT, Toren's own code (the exFAT write path in `hadris-fat` is a preview).
//!
//! The same rules as FAT writing (`fat_write.rs`): refuse a volume marked dirty or as having
//! seen media failures, set `VolumeDirty` on the disk before the first change, clear it in
//! [`ExFatFs::close`] only when every change finished, never overwrite a name (compared
//! through the volume's own up-case table), refuse names Windows cannot use.
//!
//! Files and directories Toren creates use FAT chains (`NoFatChain` clear). A directory that
//! another system made contiguous is turned into a FAT chain when it must grow somewhere
//! that is not the next cluster. Volumes with two FATs (TexFAT) are not written.
//!
//! Order of a change: clusters (bitmap, FAT, data) first, the entry set last; a delete
//! removes the entry set first, then frees the clusters. A crash in between loses clusters
//! at worst, and the dirty mark makes Windows or Linux check the volume.

use alloc::boxed::Box;
use alloc::rc::Rc;
use alloc::vec;
use alloc::vec::Vec;

use super::{
    ACTIVE_FAT, Alloc, ENTRY, ExFatFs, IN_USE, MAX_DIR_BYTES, NO_FAT_CHAIN, Node, TYPE_END,
    TYPE_FILE, TYPE_NAME, TYPE_STREAM, VOLUME_DIRTY, Walk, fold_eq, le32, le64, set_checksum,
};
use crate::fat_write::{now, unix_to_civil, windows_name_ok};
use crate::io::{BLOCK, Cursor};
use crate::{DiskWrite, Error, Info};

const TYPE_BITMAP: u8 = 0x81;
const TYPE_UPCASE: u8 = 0x82;
/// VolumeFlags: MediaFailure.
const MEDIA_FAILURE: u16 = 0x04;
/// GeneralSecondaryFlags: AllocationPossible.
const ALLOCATION_POSSIBLE: u8 = 0x01;
const ATTR_DIRECTORY: u16 = 0x10;
const ATTR_ARCHIVE: u16 = 0x20;
const END_OF_CHAIN: u32 = 0xFFFF_FFFF;
/// The longest name exFAT stores, in UTF-16 units.
const MAX_NAME: usize = 255;

/// The write state of an [`ExFatFs`] opened with [`ExFatFs::open_writable`].
pub(crate) struct Writable {
    bitmap: Alloc,
    /// The up-case table, expanded (index = UTF-16 unit).
    upcase: Rc<[u16]>,
    used: u32,
    /// Where the search for a free cluster starts.
    hint: u32,
    damaged: bool,
}

impl<D: DiskWrite> ExFatFs<D> {
    /// Open for writing: refuse a dirty volume, find the bitmap and up-case table, then mark
    /// the volume dirty on the disk.
    pub(crate) fn open_writable(io: Cursor<D>) -> Result<(Self, Info), Error> {
        let (mut fs, info) = Self::open(io)?;
        if fs.flags & (VOLUME_DIRTY | MEDIA_FAILURE) != 0 {
            return Err(Error::Dirty);
        }
        if fs.fats != 1 || fs.flags & ACTIVE_FAT != 0 {
            return Err(Error::Unsupported("writing exFAT with two FATs (TexFAT)"));
        }
        let (bitmap, upcase) = fs.system_entries()?;
        let used = fs.count_used(bitmap)?;
        fs.w = Some(Box::new(Writable {
            bitmap,
            upcase,
            used,
            hint: 2,
            damaged: false,
        }));
        fs.set_flags(fs.flags | VOLUME_DIRTY)?;
        Ok((fs, info))
    }

    fn w(&mut self) -> Result<&mut Writable, Error> {
        self.w.as_deref_mut().ok_or(Error::ReadOnly)
    }

    /// VolumeFlags (outside the boot checksum) in the main boot sector, then on the disk.
    fn set_flags(&mut self, flags: u16) -> Result<(), Error> {
        self.io
            .write_at(106, &flags.to_le_bytes())
            .map_err(|_| Error::Io)?;
        self.flags = flags;
        self.io.sync().map_err(|_| Error::Io)
    }

    /// The allocation bitmap and the up-case table from the root directory.
    fn system_entries(&mut self) -> Result<(Alloc, Rc<[u16]>), Error> {
        let root = self.root_alloc();
        let mut walk = Walk::default();
        let mut record = [0u8; ENTRY];
        let (mut bitmap, mut upcase) = (None, None);
        let mut offset = 0;
        while offset < 256 * ENTRY as u64 && self.dir_has(root, &mut walk, offset)? {
            self.read_alloc(root, &mut walk, offset, &mut record)?;
            offset += ENTRY as u64;
            let alloc = Alloc {
                first: le32(&record, 20),
                contiguous: false,
                size: Some(le64(&record, 24)),
            };
            match record[0] {
                TYPE_END => break,
                TYPE_BITMAP if bitmap.is_none() => bitmap = Some(alloc),
                TYPE_UPCASE if upcase.is_none() => upcase = Some((alloc, le32(&record, 4))),
                _ => {}
            }
        }
        let (Some(bitmap), Some((table, checksum))) = (bitmap, upcase) else {
            return Err(Error::Corrupt);
        };
        if bitmap.size.unwrap_or(0) < u64::from(self.cluster_count).div_ceil(8)
            || !self.valid_cluster(bitmap.first)
            || !self.valid_cluster(table.first)
        {
            return Err(Error::Corrupt);
        }
        let len = table.size.unwrap_or(0);
        if len == 0 || len > 0x2_0000 || len % 2 != 0 {
            return Err(Error::Corrupt);
        }
        let mut raw = vec![0u8; len as usize];
        self.read_alloc(table, &mut Walk::default(), 0, &mut raw)?;
        let sum = raw.iter().fold(0u32, |sum, &b| {
            sum.rotate_right(1).wrapping_add(u32::from(b))
        });
        if sum != checksum {
            return Err(Error::Corrupt);
        }
        Ok((bitmap, expand_upcase(&raw)))
    }

    /// Clusters marked in use in the bitmap.
    fn count_used(&mut self, bitmap: Alloc) -> Result<u32, Error> {
        let total = u64::from(self.cluster_count);
        let mut chunk = [0u8; 512];
        let mut walk = Walk::default();
        let mut used = 0u32;
        let mut byte = 0u64;
        while byte * 8 < total {
            let n = (total.div_ceil(8) - byte).min(chunk.len() as u64) as usize;
            self.read_alloc(bitmap, &mut walk, byte, &mut chunk[..n])?;
            for (i, &b) in chunk[..n].iter().enumerate() {
                let first = (byte + i as u64) * 8;
                let bits = (total - first).min(8);
                used += (u32::from(b) & ((1u32 << bits) - 1)).count_ones();
            }
            byte += n as u64;
        }
        Ok(used)
    }

    fn bitmap_byte(&mut self, cluster: u32) -> Result<(u64, u8), Error> {
        let bitmap = self.w()?.bitmap;
        let at = u64::from(cluster - 2) / 8;
        let mut b = [0u8; 1];
        self.read_alloc(bitmap, &mut Walk::default(), at, &mut b)?;
        Ok((at, b[0]))
    }

    fn is_free(&mut self, cluster: u32) -> Result<bool, Error> {
        let (_, b) = self.bitmap_byte(cluster)?;
        Ok(b & (1 << ((cluster - 2) % 8)) == 0)
    }

    fn set_bit(&mut self, cluster: u32, in_use: bool) -> Result<(), Error> {
        let (at, b) = self.bitmap_byte(cluster)?;
        let mask = 1u8 << ((cluster - 2) % 8);
        if (b & mask != 0) == in_use {
            return Err(Error::Corrupt); // freeing a free cluster or taking a used one
        }
        let bitmap = self.w()?.bitmap;
        self.write_alloc(bitmap, &mut Walk::default(), at, &[b ^ mask])?;
        let w = self.w()?;
        if in_use {
            w.used += 1;
        } else {
            w.used -= 1;
        }
        Ok(())
    }

    fn set_fat(&mut self, cluster: u32, value: u32) -> Result<(), Error> {
        self.io
            .write_at(
                self.fat_start + u64::from(cluster) * 4,
                &value.to_le_bytes(),
            )
            .map_err(|_| Error::Io)
    }

    /// A free cluster, from the bitmap, starting at the hint.
    fn find_free(&mut self) -> Result<u32, Error> {
        let (bitmap, used, hint) = {
            let w = self.w()?;
            (w.bitmap, w.used, w.hint)
        };
        if used >= self.cluster_count {
            return Err(Error::Full);
        }
        let bytes = u64::from(self.cluster_count).div_ceil(8);
        let mut at = (u64::from(hint.max(2)) - 2) / 8 % bytes;
        let mut walk = Walk::default();
        let mut chunk = [0u8; 512];
        let mut scanned = 0;
        while scanned <= bytes {
            let n = (bytes - at).min(chunk.len() as u64) as usize;
            self.read_alloc(bitmap, &mut walk, at, &mut chunk[..n])?;
            for (i, &b) in chunk[..n].iter().enumerate() {
                if b == 0xFF {
                    continue;
                }
                for bit in 0..8 {
                    let index = (at + i as u64) * 8 + bit;
                    if b & (1 << bit) == 0 && index < u64::from(self.cluster_count) {
                        return Ok(index as u32 + 2);
                    }
                }
            }
            scanned += n as u64;
            at = (at + n as u64) % bytes;
        }
        Err(Error::Full)
    }

    /// Take a free cluster as the end of a FAT chain, linked after `prev` if given.
    fn alloc_cluster(&mut self, prev: Option<u32>) -> Result<u32, Error> {
        let cluster = self.find_free()?;
        self.set_bit(cluster, true)?;
        self.w()?.hint = cluster + 1;
        self.set_fat(cluster, END_OF_CHAIN)?;
        if let Some(prev) = prev {
            self.set_fat(prev, cluster)?;
        }
        Ok(cluster)
    }

    fn zero_cluster(&mut self, cluster: u32) -> Result<(), Error> {
        let zeros = [0u8; BLOCK];
        let start = self.cluster_offset(cluster);
        let mut done = 0;
        while done < self.cluster_bytes() {
            let n = (self.cluster_bytes() - done).min(BLOCK as u64);
            self.io
                .write_at(start + done, &zeros[..n as usize])
                .map_err(|_| Error::Io)?;
            done += n;
        }
        Ok(())
    }

    fn write_alloc(
        &mut self,
        alloc: Alloc,
        walk: &mut Walk,
        offset: u64,
        buf: &[u8],
    ) -> Result<(), Error> {
        let mut done = 0;
        while done < buf.len() {
            let (disk_at, room) = self.locate(alloc, walk, offset + done as u64)?;
            let n = room.min(buf.len() - done);
            self.io
                .write_at(disk_at, &buf[done..done + n])
                .map_err(|_| Error::Io)?;
            done += n;
        }
        Ok(())
    }

    /// Change the entry set at `node.at` in `dir` and store it with a new checksum.
    fn rewrite_set(
        &mut self,
        dir: Alloc,
        node: &Node,
        f: impl FnOnce(&mut [u8]),
    ) -> Result<(), Error> {
        let mut set = vec![0u8; (node.secondaries + 1) * ENTRY];
        let mut walk = Walk::default();
        self.read_alloc(dir, &mut walk, node.at, &mut set)?;
        if set[0] != TYPE_FILE || set[ENTRY] != TYPE_STREAM {
            return Err(Error::Corrupt);
        }
        f(&mut set);
        let sum = set_checksum(&set);
        set[2..4].copy_from_slice(&sum.to_le_bytes());
        self.write_alloc(dir, &mut walk, node.at, &set)
    }

    /// The directory at `parts`, and where its own entry set is (none for the root).
    fn dir_for(&mut self, parts: &[&str]) -> Result<(Alloc, Option<(Alloc, Node)>), Error> {
        match self.resolve_in(parts)? {
            (None, _) => Ok((self.root_alloc(), None)),
            (Some(node), parent) if node.directory => Ok((node.alloc, Some((parent, node)))),
            _ => Err(Error::NotADirectory),
        }
    }

    /// Whether `dir` holds a name equal to `units` for exFAT (through the up-case table).
    fn name_taken(&mut self, dir: Alloc, name: &str, units: &[u16]) -> Result<bool, Error> {
        let upcase = self.w()?.upcase.clone();
        let mut taken = false;
        self.walk_dir(dir, &mut |node| {
            taken = node.name == name
                || fold_eq(&node.name, name)
                || node
                    .name
                    .encode_utf16()
                    .map(|u| up(&upcase, u))
                    .eq(units.iter().map(|&u| up(&upcase, u)));
            !taken
        })?;
        Ok(taken)
    }

    /// Store `set` in the first run of free entries of `dir` that is long enough, growing
    /// the directory by clusters if there is none.
    fn place_set(
        &mut self,
        mut dir: Alloc,
        mut loc: Option<(Alloc, Node)>,
        set: &[u8],
    ) -> Result<(), Error> {
        let need = (set.len() / ENTRY) as u64;
        let limit = dir.size.unwrap_or(MAX_DIR_BYTES);
        let mut walk = Walk::default();
        let mut record = [0u8; ENTRY];
        let (mut start, mut run, mut offset) = (0u64, 0u64, 0u64);
        loop {
            if offset + ENTRY as u64 > limit || !self.dir_has(dir, &mut walk, offset)? {
                break;
            }
            self.read_alloc(dir, &mut walk, offset, &mut record)?;
            if record[0] & IN_USE == 0 {
                if run == 0 {
                    start = offset;
                }
                run += 1;
                if run == need {
                    return self.write_alloc(dir, &mut Walk::default(), start, set);
                }
            } else {
                run = 0;
            }
            offset += ENTRY as u64;
        }
        if run == 0 {
            start = offset;
        }
        let missing = (need - run) * ENTRY as u64;
        for _ in 0..missing.div_ceil(self.cluster_bytes()) {
            dir = self.grow_dir(dir, &mut loc)?;
        }
        self.write_alloc(dir, &mut Walk::default(), start, set)
    }

    /// Add one zeroed cluster to the end of `dir`; returns its new allocation.
    fn grow_dir(&mut self, dir: Alloc, loc: &mut Option<(Alloc, Node)>) -> Result<Alloc, Error> {
        let cb = self.cluster_bytes();
        // The last cluster: walk the root's chain; a subdirectory's size says where it is.
        let last = match dir.size {
            None => {
                let mut c = dir.first;
                while let Some(next) = self.next(c)? {
                    c = next;
                }
                c
            }
            Some(size) if size >= cb && size % cb == 0 => {
                let mut walk = Walk::default();
                let (at, _) = self.locate(dir, &mut walk, size - cb)?;
                ((at - self.heap_start) / cb) as u32 + 2
            }
            Some(_) => return Err(Error::Corrupt),
        };
        let new_size = dir.size.map(|s| s + cb);
        if new_size.is_some_and(|s| s > MAX_DIR_BYTES) {
            return Err(Error::Full);
        }
        let mut grown = Alloc {
            size: new_size,
            ..dir
        };
        let next = last + 1;
        if dir.contiguous && self.valid_cluster(next) && self.is_free(next)? {
            self.zero_cluster(next)?;
            self.set_bit(next, true)?;
        } else {
            if dir.contiguous {
                // Write the FAT chain the contiguous run had implicitly.
                for c in dir.first..last {
                    self.set_fat(c, c + 1)?;
                }
                self.set_fat(last, END_OF_CHAIN)?;
                grown.contiguous = false;
            }
            let c = self.find_free()?;
            self.zero_cluster(c)?;
            self.set_bit(c, true)?;
            self.set_fat(c, END_OF_CHAIN)?;
            self.set_fat(last, c)?;
        }
        if let Some((parent, node)) = loc {
            let (size, chain) = (grown.size.unwrap_or(0), !grown.contiguous);
            self.rewrite_set(*parent, node, |set| {
                let s = &mut set[ENTRY..2 * ENTRY];
                s[8..16].copy_from_slice(&size.to_le_bytes());
                s[24..32].copy_from_slice(&size.to_le_bytes());
                if chain {
                    s[1] &= !NO_FAT_CHAIN;
                }
            })?;
            node.alloc = grown;
        }
        Ok(grown)
    }

    /// Run a change; a failure after it may have written leaves the volume marked dirty.
    fn change<T>(&mut self, f: impl FnOnce(&mut Self) -> Result<T, Error>) -> Result<T, Error> {
        self.w()?;
        let result = f(self);
        if let (Err(e), Some(w)) = (&result, self.w.as_deref_mut())
            && !matches!(
                e,
                Error::NotFound
                    | Error::Exists
                    | Error::BadName
                    | Error::BadPath
                    | Error::NotADirectory
                    | Error::IsADirectory
                    | Error::NotEmpty
                    | Error::Unsupported(_)
            )
        {
            w.damaged = true;
        }
        result
    }

    pub(crate) fn create_file(
        &mut self,
        parts: &[&str],
        source: &mut dyn FnMut(&mut [u8]) -> Result<usize, Error>,
        progress: &dyn Fn(),
    ) -> Result<u64, Error> {
        let (parent, name, units) = split_last(parts)?;
        self.change(|fs| {
            let (dir, loc) = fs.dir_for(parent)?;
            if fs.name_taken(dir, name, &units)? {
                return Err(Error::Exists);
            }
            let cb = fs.cluster_bytes();
            let mut buf = vec![0u8; 64 * 1024];
            let (mut first, mut last, mut total) = (0u32, None, 0u64);
            loop {
                let n = source(&mut buf)?;
                if n == 0 {
                    break;
                }
                let mut done = 0;
                while done < n {
                    if total % cb == 0 {
                        let c = fs.alloc_cluster(last)?;
                        if last.is_none() {
                            first = c;
                        }
                        last = Some(c);
                    }
                    let within = total % cb;
                    let k = ((cb - within) as usize).min(n - done);
                    let at = fs.cluster_offset(last.unwrap_or(first)) + within;
                    fs.io
                        .write_at(at, &buf[done..done + k])
                        .map_err(|_| Error::Io)?;
                    done += k;
                    total += k as u64;
                }
                progress();
            }
            let set = entry_set(&fs.w()?.upcase.clone(), &units, false, first, total);
            fs.place_set(dir, loc, &set)?;
            Ok(total)
        })
    }

    pub(crate) fn create_dir(&mut self, parts: &[&str]) -> Result<(), Error> {
        let (parent, name, units) = split_last(parts)?;
        self.change(|fs| {
            let (dir, loc) = fs.dir_for(parent)?;
            if fs.name_taken(dir, name, &units)? {
                return Err(Error::Exists);
            }
            let c = fs.find_free()?;
            fs.zero_cluster(c)?;
            fs.set_bit(c, true)?;
            fs.set_fat(c, END_OF_CHAIN)?;
            let size = fs.cluster_bytes();
            let set = entry_set(&fs.w()?.upcase.clone(), &units, true, c, size);
            fs.place_set(dir, loc, &set)
        })
    }

    /// Delete a file or an empty directory.
    pub(crate) fn remove(&mut self, parts: &[&str]) -> Result<(), Error> {
        self.change(|fs| {
            let (node, dir) = fs.resolve_in(parts)?;
            let node = node.ok_or(Error::BadPath)?;
            if node.unknown_critical {
                return Err(Error::Unsupported(
                    "an exFAT entry type Toren does not know",
                ));
            }
            if node.directory && !fs.dir_empty(node.alloc)? {
                return Err(Error::NotEmpty);
            }
            // Collect the clusters before the entry set goes (a broken chain refuses here).
            let clusters = fs.clusters_of(node.alloc)?;
            fs.rewrite_set(dir, &node, |set| {
                for entry in set.chunks_mut(ENTRY) {
                    entry[0] &= !IN_USE;
                }
            })?;
            for c in clusters {
                fs.set_bit(c, false)?;
            }
            Ok(())
        })
    }

    fn dir_empty(&mut self, dir: Alloc) -> Result<bool, Error> {
        let limit = dir.size.unwrap_or(MAX_DIR_BYTES);
        let mut walk = Walk::default();
        let mut record = [0u8; ENTRY];
        let mut offset = 0;
        while offset + ENTRY as u64 <= limit {
            self.read_alloc(dir, &mut walk, offset, &mut record)?;
            match record[0] {
                TYPE_END => break,
                t if t & IN_USE != 0 => return Ok(false),
                _ => {}
            }
            offset += ENTRY as u64;
        }
        Ok(true)
    }

    fn clusters_of(&mut self, alloc: Alloc) -> Result<Vec<u32>, Error> {
        let size = alloc.size.unwrap_or(0);
        if alloc.first == 0 || size == 0 {
            return Ok(Vec::new());
        }
        let count = size.div_ceil(self.cluster_bytes());
        if count > u64::from(self.cluster_count) {
            return Err(Error::Corrupt);
        }
        let mut out = Vec::with_capacity(count as usize);
        let mut c = alloc.first;
        for i in 0..count {
            if !self.valid_cluster(c) {
                return Err(Error::Corrupt);
            }
            out.push(c);
            if i + 1 < count {
                c = if alloc.contiguous {
                    c + 1
                } else {
                    self.next(c)?.ok_or(Error::Corrupt)?
                };
            }
        }
        Ok(out)
    }

    /// Write everything, set PercentInUse and, if no change failed half-way, clear the dirty
    /// mark. Returns the disk, and whether the volume was left marked dirty.
    pub(crate) fn close(mut self) -> Result<(Cursor<D>, bool), Error> {
        let Some(w) = self.w.take() else {
            self.io.sync().map_err(|_| Error::Io)?;
            return Ok((self.io, false));
        };
        let percent = u64::from(w.used) * 100 / u64::from(self.cluster_count);
        self.io
            .write_at(112, &[percent as u8])
            .map_err(|_| Error::Io)?;
        self.io.sync().map_err(|_| Error::Io)?;
        if w.damaged {
            return Ok((self.io, true));
        }
        self.set_flags(self.flags & !VOLUME_DIRTY)?;
        Ok((self.io, false))
    }
}

fn up(table: &[u16], unit: u16) -> u16 {
    table.get(usize::from(unit)).copied().unwrap_or(unit)
}

/// The up-case table from its compressed form: `0xFFFF, n` skips `n` identity mappings.
fn expand_upcase(raw: &[u8]) -> Rc<[u16]> {
    let mut table: Vec<u16> = (0..=0xFFFFu16).collect();
    let units: Vec<u16> = raw
        .chunks(2)
        .map(|c| u16::from_le_bytes([c[0], c[1]]))
        .collect();
    let (mut i, mut index) = (0, 0usize);
    while i < units.len() && index < table.len() {
        if units[i] == 0xFFFF && i + 1 < units.len() {
            index += usize::from(units[i + 1]);
            i += 2;
        } else {
            table[index] = units[i];
            index += 1;
            i += 1;
        }
    }
    table.into()
}

/// The parent's components, the last name of `parts` and its UTF-16 units, checked: 1 to
/// 255 units, none of exFAT's forbidden characters, a name Windows can use.
fn split_last<'a, 'p>(parts: &'p [&'a str]) -> Result<(&'p [&'a str], &'a str, Vec<u16>), Error> {
    let (name, parent) = parts.split_last().ok_or(Error::BadPath)?;
    let units: Vec<u16> = name.encode_utf16().collect();
    if units.is_empty()
        || units.len() > MAX_NAME
        || !windows_name_ok(name)
        || name.chars().any(|c| c < ' ' || "\"*/:<>?\\|".contains(c))
    {
        return Err(Error::BadName);
    }
    Ok((parent, name, units))
}

/// An exFAT timestamp for now (UTC, so the UTC offset field says +0), its 10 ms part, and
/// the offset byte.
fn now_stamp() -> (u32, u8, u8) {
    let (y, mo, d, h, mi, s) = unix_to_civil(now());
    if !(1980..=2107).contains(&y) {
        return ((1 << 21) | (1 << 16), 0, 0x80);
    }
    let stamp = ((y - 1980) as u32) << 25 | mo << 21 | d << 16 | h << 11 | mi << 5 | (s / 2);
    (stamp, ((s % 2) * 100) as u8, 0x80)
}

/// A File entry, a Stream Extension and File Name entries, with the set checksum.
fn entry_set(upcase: &[u16], units: &[u16], directory: bool, first: u32, size: u64) -> Vec<u8> {
    let names = units.len().div_ceil(15);
    let mut set = vec![0u8; (2 + names) * ENTRY];
    let (stamp, ten_ms, offset) = now_stamp();
    set[0] = TYPE_FILE;
    set[1] = (1 + names) as u8;
    let attrs = if directory {
        ATTR_DIRECTORY
    } else {
        ATTR_ARCHIVE
    };
    set[4..6].copy_from_slice(&attrs.to_le_bytes());
    for at in [8, 12, 16] {
        set[at..at + 4].copy_from_slice(&stamp.to_le_bytes());
    }
    set[20] = ten_ms;
    set[21] = ten_ms;
    set[22..25].fill(offset);
    let hash = units.iter().fold(0u16, |hash, &u| {
        let u = up(upcase, u);
        let hash = hash.rotate_right(1).wrapping_add(u & 0xFF);
        hash.rotate_right(1).wrapping_add(u >> 8)
    });
    let s = &mut set[ENTRY..2 * ENTRY];
    s[0] = TYPE_STREAM;
    s[1] = ALLOCATION_POSSIBLE;
    s[3] = units.len() as u8;
    s[4..6].copy_from_slice(&hash.to_le_bytes());
    s[8..16].copy_from_slice(&size.to_le_bytes());
    s[20..24].copy_from_slice(&(if size == 0 { 0 } else { first }).to_le_bytes());
    s[24..32].copy_from_slice(&size.to_le_bytes());
    for (i, chunk) in units.chunks(15).enumerate() {
        let e = &mut set[(2 + i) * ENTRY..(3 + i) * ENTRY];
        e[0] = TYPE_NAME;
        for (j, &u) in chunk.iter().enumerate() {
            e[2 + 2 * j..4 + 2 * j].copy_from_slice(&u.to_le_bytes());
        }
    }
    let sum = set_checksum(&set);
    set[2..4].copy_from_slice(&sum.to_le_bytes());
    set
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::exfat::le16;

    #[test]
    fn name_hash_matches_the_specification() {
        // The NameHash rotation is the 16-bit form of `((h & 1) << 15) + (h >> 1) + byte`.
        // An identity table (one run of 0xFFFF identity mappings): "a" hashes 0x61, then 0x00.
        let table = expand_upcase(&[0xFF, 0xFF, 0xFF, 0xFF]);
        let set = entry_set(&table, &[u16::from(b'a')], false, 0, 0);
        assert_eq!(le16(&set[ENTRY..], 4), 0x8030);
        // Through a table that maps 'a' to 'A', "a" hashes like "A".
        let mut raw = vec![0xFF, 0xFF, 0x61, 0x00, 0x41, 0x00];
        raw.extend_from_slice(&[]);
        let table = expand_upcase(&raw);
        assert_eq!(up(&table, 0x61), 0x41);
        let lower = entry_set(&table, &[u16::from(b'a')], false, 0, 0);
        let upper = entry_set(&table, &[u16::from(b'A')], false, 0, 0);
        assert_eq!(le16(&lower[ENTRY..], 4), le16(&upper[ENTRY..], 4));
    }

    #[test]
    fn names() {
        for bad in [&["a:b"][..], &["a?"], &["CON"], &["a."], &[""]] {
            assert_eq!(split_last(bad).err(), Some(Error::BadName), "{bad:?}");
        }
        let long = "x".repeat(256);
        assert_eq!(split_last(&[&long]).err(), Some(Error::BadName));
        assert!(split_last(&["Räksmörgås 😀.txt"]).is_ok());
    }
}
