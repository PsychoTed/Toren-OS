// SPDX-License-Identifier: MIT OR Apache-2.0
//! The one reader every file system crate reads through: a small block cache
//! over a [`Disk`], with a per-call work budget, exposed as each crate's own
//! I/O trait (`hadris-io`, `binrw::io`, `ext4_view::Ext4Read`).

use alloc::boxed::Box;
use alloc::rc::Rc;
use alloc::vec;
use alloc::vec::Vec;
use core::cell::Cell;
use core::fmt;

use crate::{Disk, Error};

/// The unit the crate reads the disk in: the block protocol's block size.
pub const BLOCK: usize = 4096;

/// Block reads (cache hits included) one call to [`crate::Volume`] may make
/// before it shows progress: [`crate::Volume::read_dir`] gets a fresh budget
/// for every entry it delivers. A sane volume needs a few dozen per entry and
/// one per 4 KiB of data, so reading a 64 KiB window of a fragmented file
/// stays far below it. Hits count too, so a loop over cached blocks ends.
pub const WORK_LIMIT: u32 = 1 << 18;

/// Slots in the block cache (`CACHE_SLOTS * BLOCK` bytes).
const CACHE_SLOTS: usize = 32;

/// The disk could not be read.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct IoError;

impl fmt::Display for IoError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("disk read failed")
    }
}

impl core::error::Error for IoError {}

impl embedded_io::Error for IoError {
    fn kind(&self) -> embedded_io::ErrorKind {
        embedded_io::ErrorKind::Other
    }
}

/// Why the cursor refused a read, kept so the caller can tell a device error
/// from an exhausted budget after a crate has wrapped either in its own error.
pub(crate) struct Shared {
    /// [`WORK_LIMIT`], lowered only by tests.
    limit: Cell<u32>,
    budget: Cell<u32>,
    exhausted: Cell<bool>,
    io_failed: Cell<bool>,
}

pub(crate) type SharedHandle = Rc<Shared>;

impl Default for Shared {
    fn default() -> Self {
        Shared {
            limit: Cell::new(WORK_LIMIT),
            budget: Cell::new(0),
            exhausted: Cell::new(false),
            io_failed: Cell::new(false),
        }
    }
}

impl Shared {
    pub(crate) fn set_limit(&self, limit: u32) {
        self.limit.set(limit);
    }

    /// Reset the budget and the flags before a call.
    pub(crate) fn start_call(&self) {
        self.budget.set(self.limit.get());
        self.exhausted.set(false);
        self.io_failed.set(false);
    }

    /// A fresh budget after progress (an entry delivered).
    pub(crate) fn refill(&self) {
        self.budget.set(self.limit.get());
    }

    /// The call's result, with a crate's error replaced by what really
    /// happened if the cursor refused a read during the call.
    pub(crate) fn finish<T>(&self, result: Result<T, Error>) -> Result<T, Error> {
        match result {
            Err(_) if self.exhausted.get() => Err(Error::TooMuchWork),
            Err(_) if self.io_failed.get() => Err(Error::Io),
            other => other,
        }
    }
}

struct Slot {
    offset: u64,
    len: usize,
    used: u64,
    data: Box<[u8]>,
}

/// Positioned reader over a [`Disk`].
pub(crate) struct Cursor<D: Disk> {
    disk: D,
    size: u64,
    pos: u64,
    shared: SharedHandle,
    slots: Vec<Slot>,
    clock: u64,
}

impl<D: Disk> Cursor<D> {
    pub(crate) fn new(disk: D) -> (Self, SharedHandle) {
        let shared = Rc::new(Shared::default());
        let size = disk.size();
        let cursor = Cursor {
            disk,
            size,
            pos: 0,
            shared: shared.clone(),
            slots: Vec::new(),
            clock: 0,
        };
        (cursor, shared)
    }

    pub(crate) fn disk_size(&self) -> u64 {
        self.size
    }

    /// The cached block at `offset` (a multiple of [`BLOCK`] below `size`).
    fn block(&mut self, offset: u64) -> Result<&[u8], IoError> {
        let left = self.shared.budget.get();
        if left == 0 {
            self.shared.exhausted.set(true);
            return Err(IoError);
        }
        self.shared.budget.set(left - 1);
        self.clock += 1;
        let index = match self.slots.iter().position(|slot| slot.offset == offset) {
            Some(index) => index,
            None => {
                let len = usize::try_from(self.size - offset).map_or(BLOCK, |left| left.min(BLOCK));
                let index = if self.slots.len() < CACHE_SLOTS {
                    self.slots.push(Slot {
                        offset: u64::MAX,
                        len: 0,
                        used: 0,
                        data: vec![0; BLOCK].into_boxed_slice(),
                    });
                    self.slots.len() - 1
                } else {
                    let mut oldest = 0;
                    for (i, slot) in self.slots.iter().enumerate() {
                        if slot.used < self.slots[oldest].used {
                            oldest = i;
                        }
                    }
                    oldest
                };
                let slot = &mut self.slots[index];
                slot.offset = u64::MAX; // invalid until the read succeeds
                if self.disk.read_block(offset, &mut slot.data[..len]).is_err() {
                    self.shared.io_failed.set(true);
                    return Err(IoError);
                }
                slot.offset = offset;
                slot.len = len;
                index
            }
        };
        let slot = &mut self.slots[index];
        slot.used = self.clock;
        Ok(&slot.data[..slot.len])
    }

    /// Fill all of `buf` from `offset`; an error if it does not fit the disk.
    pub(crate) fn read_at(&mut self, offset: u64, buf: &mut [u8]) -> Result<(), IoError> {
        let end = offset.checked_add(buf.len() as u64).ok_or(IoError)?;
        if end > self.size {
            return Err(IoError);
        }
        let mut done = 0;
        while done < buf.len() {
            let at = offset + done as u64;
            let start = at - at % BLOCK as u64;
            let skip = (at - start) as usize;
            let block = self.block(start)?;
            let n = (block.len() - skip).min(buf.len() - done);
            buf[done..done + n].copy_from_slice(&block[skip..skip + n]);
            done += n;
        }
        Ok(())
    }

    /// Stream read at the position: short only at the end of the disk.
    fn read_stream(&mut self, buf: &mut [u8]) -> Result<usize, IoError> {
        let left = self.size.saturating_sub(self.pos);
        let n = usize::try_from(left).map_or(buf.len(), |left| left.min(buf.len()));
        self.read_at(self.pos, &mut buf[..n])?;
        self.pos += n as u64;
        Ok(n)
    }

    /// The new position for a seek, or `None` if it would be negative or overflow.
    fn seek_to(&mut self, base: u64, delta: i64) -> Option<u64> {
        let pos = base.checked_add_signed(delta)?;
        self.pos = pos;
        Some(pos)
    }
}

// `hadris-fat` (FAT12/16/32).
impl<D: Disk> hadris_fat::sync::Read for Cursor<D> {
    type Error = IoError;

    fn read(&mut self, buf: &mut [u8]) -> Result<usize, hadris_fat::sync::Error<IoError>> {
        self.read_stream(buf)
            .map_err(hadris_fat::sync::Error::from_source)
    }
}

impl<D: Disk> hadris_fat::sync::Seek for Cursor<D> {
    type Error = IoError;

    fn seek(
        &mut self,
        pos: hadris_fat::sync::SeekFrom,
    ) -> Result<u64, hadris_fat::sync::Error<IoError>> {
        use hadris_fat::sync::SeekFrom;
        let (base, delta) = match pos {
            SeekFrom::Start(at) => (at, 0),
            SeekFrom::End(delta) => (self.size, delta),
            SeekFrom::Current(delta) => (self.pos, delta),
        };
        self.seek_to(base, delta)
            .ok_or(hadris_fat::sync::Error::from_source(IoError))
    }
}

// `ntfs` (through `binrw::io`).
impl<D: Disk> binrw::io::Read for Cursor<D> {
    fn read(&mut self, buf: &mut [u8]) -> binrw::io::Result<usize> {
        self.read_stream(buf)
            .map_err(|_| binrw::io::Error::new(binrw::io::ErrorKind::Other, "disk read failed"))
    }
}

impl<D: Disk> binrw::io::Seek for Cursor<D> {
    fn seek(&mut self, pos: binrw::io::SeekFrom) -> binrw::io::Result<u64> {
        use binrw::io::SeekFrom;
        let (base, delta) = match pos {
            SeekFrom::Start(at) => (at, 0),
            SeekFrom::End(delta) => (self.size, delta),
            SeekFrom::Current(delta) => (self.pos, delta),
        };
        self.seek_to(base, delta).ok_or_else(|| {
            binrw::io::Error::new(binrw::io::ErrorKind::InvalidInput, "seek out of range")
        })
    }
}

// `ext4-view`.
impl<D: Disk> ext4_view::Ext4Read for Cursor<D> {
    fn read(
        &mut self,
        start_byte: u64,
        dst: &mut [u8],
    ) -> Result<(), Box<dyn core::error::Error + Send + Sync + 'static>> {
        self.read_at(start_byte, dst).map_err(|e| Box::new(e) as _)
    }
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;

    /// A disk in memory that counts reads and can fail.
    pub(crate) struct MemDisk {
        pub data: Vec<u8>,
        pub reads: Rc<Cell<u32>>,
        pub fail: bool,
    }

    impl MemDisk {
        pub(crate) fn new(data: Vec<u8>) -> Self {
            MemDisk {
                data,
                reads: Rc::new(Cell::new(0)),
                fail: false,
            }
        }
    }

    impl Disk for MemDisk {
        fn size(&self) -> u64 {
            self.data.len() as u64
        }

        fn read_block(&mut self, offset: u64, buf: &mut [u8]) -> Result<(), IoError> {
            assert_eq!(offset % BLOCK as u64, 0, "unaligned block read");
            assert!(buf.len() <= BLOCK);
            self.reads.set(self.reads.get() + 1);
            if self.fail {
                return Err(IoError);
            }
            let start = offset as usize;
            buf.copy_from_slice(&self.data[start..start + buf.len()]);
            Ok(())
        }
    }

    fn pattern(len: usize) -> Vec<u8> {
        (0..len).map(|i| (i % 251) as u8).collect()
    }

    #[test]
    fn reads_across_blocks_and_the_short_last_block() {
        let data = pattern(3 * BLOCK + 100);
        let (mut cursor, shared) = Cursor::new(MemDisk::new(data.clone()));
        shared.start_call();
        let mut buf = vec![0; BLOCK + 200];
        cursor.read_at(BLOCK as u64 - 100, &mut buf).unwrap();
        assert_eq!(buf, data[BLOCK - 100..2 * BLOCK + 100]);
        let mut tail = vec![0; 100];
        cursor.read_at(3 * BLOCK as u64, &mut tail).unwrap();
        assert_eq!(tail, data[3 * BLOCK..]);
        // Past the end, and overflowing offsets, fail without touching the disk.
        assert!(cursor.read_at(3 * BLOCK as u64 + 1, &mut tail).is_err());
        assert!(cursor.read_at(u64::MAX - 10, &mut tail).is_err());
    }

    #[test]
    fn cache_serves_repeated_reads() {
        let disk = MemDisk::new(pattern(4 * BLOCK));
        let reads = disk.reads.clone();
        let (mut cursor, shared) = Cursor::new(disk);
        shared.start_call();
        let mut buf = [0; 16];
        for _ in 0..10 {
            cursor.read_at(5, &mut buf).unwrap();
        }
        assert_eq!(reads.get(), 1);
    }

    #[test]
    fn budget_ends_a_loop_over_cached_blocks() {
        let (mut cursor, shared) = Cursor::new(MemDisk::new(pattern(BLOCK)));
        shared.start_call();
        let mut buf = [0; 1];
        let mut n = 0u32;
        while cursor.read_at(0, &mut buf).is_ok() {
            n += 1;
        }
        assert_eq!(n, WORK_LIMIT);
        assert_eq!(
            shared.finish::<()>(Err(Error::Corrupt)),
            Err(Error::TooMuchWork)
        );
        shared.start_call();
        assert!(cursor.read_at(0, &mut buf).is_ok());
    }

    #[test]
    fn device_errors_are_reported_as_io() {
        let mut disk = MemDisk::new(pattern(BLOCK));
        disk.fail = true;
        let (mut cursor, shared) = Cursor::new(disk);
        shared.start_call();
        assert!(cursor.read_at(0, &mut [0; 4]).is_err());
        assert_eq!(shared.finish::<()>(Err(Error::Corrupt)), Err(Error::Io));
        // A failed read is not cached as if it had succeeded.
        cursor.disk.fail = false;
        shared.start_call();
        let mut buf = [0; 4];
        cursor.read_at(0, &mut buf).unwrap();
        assert_eq!(buf, [0, 1, 2, 3]);
    }
}
