// SPDX-License-Identifier: MIT OR Apache-2.0
//! Read-only access to file systems that Toren did not create: FAT12/16/32,
//! exFAT, ext2/3/4 and NTFS (docs/FOREIGN_FS.md).
//!
//! The parsers come from crates (`hadris-fat`, `ext4-view`, `ntfs`) and,
//! for exFAT, from this crate (`exfat.rs`); this
//! crate gives them one interface ([`Volume`]) over one kind of storage
//! ([`Disk`]) and adds what Toren needs around untrusted bytes:
//!
//! * **Read-only by construction.** [`Volume`] takes a [`Disk`], which has
//!   no write method, so nothing it does can change the disk, whatever the
//!   bytes on it say. Writing is a separate type, [`WritableVolume`], over a
//!   [`DiskWrite`], for FAT and exFAT.
//! * **Bounded work.** Every call has a budget of block reads
//!   ([`WORK_LIMIT`]); a damaged volume whose cluster chain or tree loops
//!   ends in [`Error::TooMuchWork`] instead of hanging the server.
//! * **No silent short reads.** A file whose data ends before its size
//!   (a broken cluster chain) is [`Error::Corrupt`], never a short file.
//! * **Refuse what would read wrong.** NTFS compressed, encrypted (EFS) and
//!   reparse-point files are [`Error::Unsupported`]: the crate would return
//!   their raw on-disk bytes as if they were the file.
//!
//! Paths are absolute, `/`-separated UTF-8, without `.` or `..` components.
#![no_std]
#![forbid(unsafe_code)]

extern crate alloc;

mod exfat;
mod ext;
mod fat;
mod fat_write;
mod io;
mod ntfs_fs;
mod path;
mod probe;

use alloc::string::String;
use core::fmt;

pub use io::{BLOCK, IoError, WORK_LIMIT};
pub use probe::{Kind, probe};

/// Entries one [`Volume::read_dir`] call delivers at most. NTFS and ext4
/// directories can be larger in theory; in practice a directory this big on
/// a disk Toren reads is more likely a loop in damaged structures.
pub const MAX_DIR_ENTRIES: usize = 1 << 20;

/// Read-only access to one partition.
pub trait Disk {
    /// The partition's size in bytes.
    fn size(&self) -> u64;
    /// Fill `buf` with the bytes at `offset`. Callers in this crate always pass
    /// an `offset` that is a multiple of [`BLOCK`] and a `buf` of at most
    /// [`BLOCK`] bytes that ends inside [`Disk::size`].
    fn read_block(&mut self, offset: u64, buf: &mut [u8]) -> Result<(), IoError>;
}

/// A [`Disk`] that can also be written: only [`WritableVolume`] uses it.
pub trait DiskWrite: Disk {
    /// Write `buf` at `offset`, under the same rules as [`Disk::read_block`].
    fn write_block(&mut self, offset: u64, buf: &[u8]) -> Result<(), IoError>;
    /// Put everything written so far on stable storage.
    fn flush(&mut self) -> Result<(), IoError>;
}

/// The clock for timestamps of what [`WritableVolume`] creates, in seconds since 1970
/// (stored as local time, like FAT timestamps are read). Until it is set they are 1980-01-01.
pub fn set_clock(unix_seconds: i64) {
    fat_write::set_clock(unix_seconds);
}

/// Why a call failed.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Error {
    /// The disk could not be read.
    Io,
    /// The file system's structures are damaged or inconsistent.
    Corrupt,
    /// The call needed more than [`WORK_LIMIT`] block reads: on a sane volume
    /// that does not happen, so the structures probably loop.
    TooMuchWork,
    /// No file system this crate reads (see [`Kind::readable`]).
    UnknownFormat,
    /// A file system this crate recognizes but cannot read, such as a
    /// BitLocker or LUKS volume.
    NotReadable(Kind),
    /// The volume or file uses a feature this crate does not read.
    Unsupported(&'static str),
    NotFound,
    NotADirectory,
    IsADirectory,
    /// Not absolute, a `.` or `..` component, a NUL, or too long.
    BadPath,
    /// Writing: the name already exists.
    Exists,
    /// Writing: a directory to delete is not empty.
    NotEmpty,
    /// Writing: no free space (or the FAT12/16 root directory is full).
    Full,
    /// Writing: a name FAT or Windows does not allow.
    BadName,
    /// Writing: the volume is marked as not cleanly unmounted, or as having seen I/O errors.
    /// Another system may still have it mounted (Windows Fast Startup or hibernation).
    Dirty,
    /// Writing: the volume was opened read-only.
    ReadOnly,
    /// Writing: the data to write could not be read from where it comes from.
    Source,
}

impl fmt::Display for Error {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Error::Io => f.write_str("the disk could not be read"),
            Error::Corrupt => f.write_str("the file system is damaged"),
            Error::TooMuchWork => f.write_str("the file system's structures loop (damaged?)"),
            Error::UnknownFormat => f.write_str("no file system Toren can read"),
            Error::NotReadable(kind) => write!(f, "{} cannot be read", kind.name()),
            Error::Unsupported(what) => write!(f, "not supported: {what}"),
            Error::NotFound => f.write_str("not found"),
            Error::NotADirectory => f.write_str("not a directory"),
            Error::IsADirectory => f.write_str("is a directory"),
            Error::BadPath => f.write_str("bad path"),
            Error::Exists => f.write_str("already exists"),
            Error::NotEmpty => f.write_str("the directory is not empty"),
            Error::Full => f.write_str("no room left on the volume"),
            Error::BadName => f.write_str("a name FAT or Windows does not allow"),
            Error::Dirty => f.write_str(
                "the volume was not cleanly unmounted (or is in use by Windows: Fast Startup or hibernation); check it in Windows or Linux first",
            ),
            Error::ReadOnly => f.write_str("opened read-only"),
            Error::Source => f.write_str("the data to write could not be read"),
        }
    }
}

/// What a directory entry is.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum EntryKind {
    File,
    Directory,
    /// A symbolic link (ext4), or an NTFS junction or mount point. Not followed.
    Symlink,
    /// Anything else: a device, FIFO or socket (ext4), an NTFS reparse point.
    Other,
}

/// One directory entry, or the result of [`Volume::metadata`].
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct Entry {
    /// The name, without a path. Empty for the root directory.
    pub name: String,
    /// The name on disk was not valid UTF-8 or UTF-16; `name` shows it with
    /// U+FFFD and cannot be used to open the entry.
    pub name_lossy: bool,
    pub kind: EntryKind,
    /// Size in bytes (0 for directories).
    pub size: u64,
    /// Last modification as seconds since 1970-01-01. FAT stores local time
    /// without a time zone; it is returned as if it were UTC.
    pub modified: Option<i64>,
}

/// What [`Volume::info`] reports.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct Info {
    pub kind: Kind,
    /// The volume label, empty if there is none.
    pub label: String,
    /// The volume was not cleanly unmounted (FAT dirty bit, NTFS dirty flag,
    /// for example Windows Fast Startup): what it shows may be out of date.
    pub dirty: bool,
}

/// An opened, read-only volume.
pub struct Volume<D: Disk + 'static> {
    inner: Inner<D>,
    shared: io::SharedHandle,
    info: Info,
}

enum Inner<D: Disk + 'static> {
    Fat(alloc::boxed::Box<fat::FatFs<D>>),
    ExFat(exfat::ExFatFs<D>),
    Ext(ext::ExtFs),
    Ntfs(ntfs_fs::NtfsFs<D>),
}

impl<D: Disk + 'static> Volume<D> {
    /// Probe `disk` and open the file system on it.
    pub fn open(mut disk: D) -> Result<Self, Error> {
        let kind = probe(&mut disk)?;
        let (cursor, shared) = io::Cursor::new(disk);
        shared.start_call();
        let result = match kind {
            Kind::Fat => fat::FatFs::open(cursor)
                .map(|(fs, info)| (Inner::Fat(alloc::boxed::Box::new(fs)), info)),
            Kind::ExFat => exfat::ExFatFs::open(cursor).map(|(fs, info)| (Inner::ExFat(fs), info)),
            Kind::Ext => ext::ExtFs::open(cursor).map(|(fs, info)| (Inner::Ext(fs), info)),
            Kind::Ntfs => ntfs_fs::NtfsFs::open(cursor).map(|(fs, info)| (Inner::Ntfs(fs), info)),
            other => Err(Error::NotReadable(other)),
        };
        let (inner, info) = shared.finish(result)?;
        Ok(Volume {
            inner,
            shared,
            info,
        })
    }

    pub fn info(&self) -> &Info {
        &self.info
    }

    /// Lower the per-call budget (for tests of the budget itself).
    #[doc(hidden)]
    pub fn set_work_limit(&mut self, limit: u32) {
        self.shared.set_limit(limit.min(WORK_LIMIT));
    }

    /// Call `each` for every entry of the directory at `path`, in on-disk
    /// order, without `.` and `..`. Stops early when `each` returns `false`.
    /// More than [`MAX_DIR_ENTRIES`] entries is [`Error::TooMuchWork`].
    pub fn read_dir(
        &mut self,
        path: &str,
        each: &mut dyn FnMut(Entry) -> bool,
    ) -> Result<(), Error> {
        let parts = path::split(path)?;
        self.shared.start_call();
        let shared = self.shared.clone();
        let mut delivered = 0usize;
        let mut too_many = false;
        let each = &mut |entry: Entry| {
            delivered += 1;
            if delivered > MAX_DIR_ENTRIES {
                too_many = true;
                return false;
            }
            shared.refill();
            each(entry)
        };
        let result = match &mut self.inner {
            Inner::Fat(fs) => fs.read_dir(&parts, each),
            Inner::ExFat(fs) => fs.read_dir(&parts, each),
            Inner::Ext(fs) => fs.read_dir(path, each),
            Inner::Ntfs(fs) => fs.read_dir(&parts, each),
        };
        if too_many {
            return Err(Error::TooMuchWork);
        }
        self.shared.finish(result)
    }

    /// The entry at `path`, without following a final symbolic link.
    pub fn metadata(&mut self, path: &str) -> Result<Entry, Error> {
        let parts = path::split(path)?;
        self.shared.start_call();
        let result = match &mut self.inner {
            Inner::Fat(fs) => fs.metadata(&parts),
            Inner::ExFat(fs) => fs.metadata(&parts),
            Inner::Ext(fs) => fs.metadata(path),
            Inner::Ntfs(fs) => fs.metadata(&parts),
        };
        self.shared.finish(result)
    }

    /// Read the file at `path` from `offset` into `buf`. Returns the number
    /// of bytes read: `buf.len()`, or fewer only at the end of the file.
    pub fn read(&mut self, path: &str, offset: u64, buf: &mut [u8]) -> Result<usize, Error> {
        let parts = path::split(path)?;
        self.shared.start_call();
        let result = match &mut self.inner {
            Inner::Fat(fs) => fs.read(&parts, offset, buf),
            Inner::ExFat(fs) => fs.read(&parts, offset, buf),
            Inner::Ext(fs) => fs.read(path, offset, buf),
            Inner::Ntfs(fs) => fs.read(&parts, offset, buf),
        };
        self.shared.finish(result)
    }
}

/// A FAT or exFAT volume opened for writing (other file systems are read-only).
///
/// Opening refuses a volume marked dirty and then marks it dirty on the disk;
/// [`WritableVolume::close`] clears the mark once everything is on the disk. If the process
/// ends without `close`, or a change failed half-way, the mark stays, so Windows or Linux
/// offers a check of the volume at its next mount.
pub struct WritableVolume<D: DiskWrite + 'static> {
    fs: WInner<D>,
    shared: io::SharedHandle,
    info: Info,
}

enum WInner<D: DiskWrite + 'static> {
    Fat(alloc::boxed::Box<fat::FatFs<D>>),
    ExFat(exfat::ExFatFs<D>),
}

/// Call the same method on whichever file system a [`WritableVolume`] holds.
macro_rules! both {
    ($fs:expr, $f:ident($($arg:expr),*)) => {
        match $fs {
            WInner::Fat(fs) => fs.$f($($arg),*),
            WInner::ExFat(fs) => fs.$f($($arg),*),
        }
    };
}

impl<D: DiskWrite + 'static> WritableVolume<D> {
    pub fn open(mut disk: D) -> Result<Self, Error> {
        let kind = probe(&mut disk)?;
        let (cursor, shared) = io::Cursor::new(disk);
        shared.start_call();
        let result = match kind {
            Kind::Fat => fat::FatFs::open_writable(cursor)
                .map(|(fs, info)| (WInner::Fat(alloc::boxed::Box::new(fs)), info)),
            Kind::ExFat => {
                exfat::ExFatFs::open_writable(cursor).map(|(fs, info)| (WInner::ExFat(fs), info))
            }
            Kind::Ext | Kind::Ntfs => Err(Error::Unsupported("writing this file system")),
            other => Err(Error::NotReadable(other)),
        };
        let (fs, info) = shared.finish(result)?;
        Ok(WritableVolume { fs, shared, info })
    }

    pub fn info(&self) -> &Info {
        &self.info
    }

    pub fn metadata(&mut self, path: &str) -> Result<Entry, Error> {
        let parts = path::split(path)?;
        self.shared.start_call();
        let result = both!(&mut self.fs, metadata(&parts));
        self.shared.finish(result)
    }

    /// Create file `path`, which must not exist, from what `source` puts in the buffer it is
    /// given (returning how many bytes; 0 ends the file). Returns the file's size. A
    /// `source` error is passed on as is.
    pub fn create_file(
        &mut self,
        path: &str,
        source: &mut dyn FnMut(&mut [u8]) -> Result<usize, Error>,
    ) -> Result<u64, Error> {
        let parts = path::split(path)?;
        self.shared.start_call();
        let shared = self.shared.clone();
        // Each piece written is progress: a fresh budget, so the size of a file is no limit.
        let result = both!(
            &mut self.fs,
            create_file(&parts, source, &|| shared.refill())
        );
        self.shared.finish(result)
    }

    /// Create directory `path`; its parent must exist.
    pub fn create_dir(&mut self, path: &str) -> Result<(), Error> {
        let parts = path::split(path)?;
        self.shared.start_call();
        let result = both!(&mut self.fs, create_dir(&parts));
        self.shared.finish(result)
    }

    /// Delete a file or an empty directory.
    pub fn remove(&mut self, path: &str) -> Result<(), Error> {
        let parts = path::split(path)?;
        self.shared.start_call();
        let result = both!(&mut self.fs, remove(&parts));
        self.shared.finish(result)
    }

    /// Write everything out and clear the dirty mark (unless a change failed half-way).
    /// Returns the disk, for a read-back through a fresh [`Volume`], and whether the volume
    /// stays marked dirty.
    pub fn close(self) -> Result<(D, bool), Error> {
        self.shared.start_call();
        let (cursor, dirty) = self.shared.finish(both!(self.fs, close()))?;
        Ok((cursor.into_disk(), dirty))
    }
}

/// How many bytes a read of `len` at `offset` must return from a file of
/// `size` bytes. The backends compare what they got with this.
pub(crate) fn expected_len(size: u64, offset: u64, len: usize) -> usize {
    let left = size.saturating_sub(offset);
    usize::try_from(left).map_or(len, |left| left.min(len))
}

/// Seconds since 1970 from a FAT-style local date and time, treated as UTC.
pub(crate) fn civil_to_unix(
    year: i64,
    month: u32,
    day: u32,
    hour: u32,
    minute: u32,
    second: u32,
) -> Option<i64> {
    if !(1..=12).contains(&month)
        || !(1..=31).contains(&day)
        || hour > 23
        || minute > 59
        || second > 59
    {
        return None;
    }
    // Days from civil (Howard Hinnant's algorithm).
    let y = if month <= 2 { year - 1 } else { year };
    let era = y.div_euclid(400);
    let yoe = y - era * 400;
    let m = i64::from(month);
    let doy = (153 * (if m > 2 { m - 3 } else { m + 9 }) + 2) / 5 + i64::from(day) - 1;
    let doe = yoe * 365 + yoe / 4 - yoe / 100 + doy;
    let days = era * 146_097 + doe - 719_468;
    Some(days * 86_400 + i64::from(hour) * 3600 + i64::from(minute) * 60 + i64::from(second))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn civil_dates() {
        assert_eq!(civil_to_unix(1970, 1, 1, 0, 0, 0), Some(0));
        assert_eq!(civil_to_unix(1980, 1, 1, 0, 0, 0), Some(315_532_800));
        assert_eq!(civil_to_unix(2026, 12, 18, 6, 30, 0), Some(1_797_575_400));
        assert_eq!(civil_to_unix(2000, 2, 29, 23, 59, 59), Some(951_868_799));
        assert_eq!(civil_to_unix(2026, 13, 1, 0, 0, 0), None);
        assert_eq!(civil_to_unix(2026, 0, 1, 0, 0, 0), None);
    }

    #[test]
    fn expected_lengths() {
        assert_eq!(expected_len(10, 0, 4), 4);
        assert_eq!(expected_len(10, 8, 4), 2);
        assert_eq!(expected_len(10, 10, 4), 0);
        assert_eq!(expected_len(10, 20, 4), 0);
        assert_eq!(expected_len(u64::MAX, 0, 4), 4);
    }
}
