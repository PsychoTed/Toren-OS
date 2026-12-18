// SPDX-License-Identifier: MIT OR Apache-2.0
//! The disk or image, opened read-only, and the TFS pool on it.
//!
//! Nothing here can write: the file is opened without write access, and the TFS block device
//! on top of it refuses every write, flush and discard. TFS repairs a damaged node copy from
//! the good one while it mounts; a recovery tool must never do that, so those writes are
//! refused and counted instead (see [`ReadOnlyPool::refused_writes`]).

use std::cell::Cell;
use std::fs::File;
use std::io::{self, Read, Seek, SeekFrom};
use std::path::Path;
use std::rc::Rc;

use tfs::dev::{BlockDevice, IoError, check_range};
use tfs::format::BLOCK_SIZE;

#[allow(dead_code, clippy::all)]
#[path = "../../user/gpt.rs"]
mod gpt;

/// A disk device or an image file, opened for reading only.
pub struct Disk {
    file: File,
    /// Size in bytes.
    size: u64,
}

impl Disk {
    /// Opens `path` for reading only. The size comes from the file, or for a raw device
    /// that reports none (Windows `\\.\PhysicalDriveN`, macOS `/dev/rdiskN`), from its GPT.
    pub fn open(path: &Path) -> io::Result<Disk> {
        let mut file = File::open(path)?;
        let mut size = file.seek(SeekFrom::End(0)).unwrap_or(0);
        if size == 0 {
            size = size_from_gpt(&mut file).unwrap_or(0);
        }
        if size == 0 {
            return Err(io::Error::other(
                "the size of the disk or image could not be read (empty file?)",
            ));
        }
        Ok(Disk { file, size })
    }

    /// Size in bytes.
    pub fn size(&self) -> u64 {
        self.size
    }

    /// Reads `buf.len()` bytes at byte offset `at`.
    pub fn read_at(&mut self, at: u64, buf: &mut [u8]) -> io::Result<()> {
        at.checked_add(buf.len() as u64)
            .filter(|&end| end <= self.size)
            .ok_or_else(|| io::Error::other("read past the end of the disk"))?;
        self.file.seek(SeekFrom::Start(at))?;
        self.file.read_exact(buf)
    }
}

/// A raw device whose file size is 0: the backup GPT header's position, read from the primary
/// header at LBA 1, gives the last sector. Sector sizes 512 and 4096 are tried.
fn size_from_gpt(file: &mut File) -> Option<u64> {
    let mut b = vec![0u8; 8192];
    file.seek(SeekFrom::Start(0)).ok()?;
    file.read_exact(&mut b).ok()?;
    for sector in [512usize, 4096] {
        let h = &b[sector..sector + 92];
        if &h[..8] == b"EFI PART" {
            let alternate = u64::from_le_bytes(h[32..40].try_into().ok()?);
            return alternate.checked_add(1)?.checked_mul(sector as u64);
        }
    }
    None
}

/// Where the pool lies on the disk.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Location {
    /// Byte offset of the pool's first block.
    pub offset: u64,
    /// Size in TFS blocks (4 KiB).
    pub blocks: u64,
    /// How it was found, for the user.
    pub how: String,
}

/// Finds the TFS pool: the first Toren TFS partition of a GPT (sector size 512, then 4096),
/// or else a pool that starts at byte 0 (an image of the partition alone).
pub fn locate(disk: &mut Disk) -> Result<Location, String> {
    let mut notes = Vec::new();
    for sector in [512u64, 4096] {
        if disk.size < 3 * sector {
            continue;
        }
        let mut view = SectorView { disk, sector };
        let mut buf = [0u8; gpt::MAX_SECTOR];
        let table = gpt::read_with(&mut view, &mut buf)
            .map_err(|e| format!("reading the partition table: {e}"))?;
        match table.kind {
            gpt::Kind::Gpt => {
                let Some((slot, first, last)) = table.toren else {
                    notes.push(format!(
                        "GPT ({sector}-byte sectors) has no Toren TFS partition"
                    ));
                    continue;
                };
                let offset = first * sector;
                let bytes = (last - first + 1) * sector;
                if offset % 512 != 0 {
                    return Err("the Toren partition does not start on a sector".into());
                }
                let mut how = format!(
                    "GPT partition {} (Toren TFS), {sector}-byte sectors, LBA {first}..{last}",
                    slot + 1
                );
                if table.toren_count > 1 {
                    how.push_str(&format!(
                        "; note: the disk has {} Toren partitions, using the first",
                        table.toren_count
                    ));
                }
                if table.status != 0 {
                    how.push_str("; note: the partition table is damaged or inconsistent");
                }
                return Ok(Location {
                    offset,
                    blocks: bytes / BLOCK_SIZE as u64,
                    how,
                });
            }
            gpt::Kind::Damaged(why) => notes.push(format!("damaged GPT: {why}")),
            gpt::Kind::Mbr => notes.push("MBR partition table (TFS uses GPT)".into()),
            gpt::Kind::None => {}
        }
    }
    // A whole sector: raw devices on Windows and macOS only read whole sectors.
    let mut first = [0u8; 512];
    disk.read_at(0, &mut first)
        .map_err(|e| format!("reading the disk: {e}"))?;
    if first[..8] == tfs::format::LABEL_MAGIC {
        return Ok(Location {
            offset: 0,
            blocks: disk.size / BLOCK_SIZE as u64,
            how: "TFS pool at the start of the image (no partition table)".into(),
        });
    }
    notes.dedup();
    let mut msg = String::from("no TFS pool found");
    if !notes.is_empty() {
        msg.push_str(" (");
        msg.push_str(&notes.join("; "));
        msg.push(')');
    }
    Err(msg)
}

/// The disk in sectors of one size, for the GPT parser. Writing is refused.
struct SectorView<'a> {
    disk: &'a mut Disk,
    sector: u64,
}

impl gpt::Sectors for SectorView<'_> {
    fn sector_size(&self) -> u64 {
        self.sector
    }
    fn sectors(&self) -> u64 {
        self.disk.size / self.sector
    }
    fn read(&mut self, lba: u64, buf: &mut [u8]) -> Result<(), &'static str> {
        let at = lba.checked_mul(self.sector).ok_or("sector out of range")?;
        self.disk.read_at(at, buf).map_err(|_| "read error")
    }
    fn write(&mut self, _lba: u64, _buf: &[u8]) -> Result<(), &'static str> {
        Err("tfs-recovery never writes")
    }
}

/// The pool's blocks as a TFS block device that only reads.
pub struct ReadOnlyPool {
    disk: Disk,
    offset: u64,
    blocks: u64,
    refused: Rc<Cell<u64>>,
}

impl ReadOnlyPool {
    /// The pool at `at` on `disk`.
    pub fn new(disk: Disk, at: &Location) -> ReadOnlyPool {
        ReadOnlyPool {
            disk,
            offset: at.offset,
            blocks: at.blocks,
            refused: Rc::new(Cell::new(0)),
        }
    }

    /// Counts writes, flushes and discards that TFS asked for and this device refused: repairs
    /// that a normal mount would have made.
    pub fn refused_writes(&self) -> Rc<Cell<u64>> {
        self.refused.clone()
    }

    fn refuse(&mut self, block: u64) -> IoError {
        self.refused.set(self.refused.get().saturating_add(1));
        IoError::Medium { block }
    }
}

impl BlockDevice for ReadOnlyPool {
    fn block_count(&self) -> u64 {
        self.blocks
    }

    fn read(&mut self, block: u64, buf: &mut [u8]) -> Result<(), IoError> {
        check_range(self.blocks, block, buf.len())?;
        let at = block
            .checked_mul(BLOCK_SIZE as u64)
            .and_then(|b| b.checked_add(self.offset))
            .ok_or(IoError::OutOfRange { block, count: 1 })?;
        self.disk
            .read_at(at, buf)
            .map_err(|_| IoError::Medium { block })
    }

    fn write(&mut self, block: u64, _buf: &[u8]) -> Result<(), IoError> {
        Err(self.refuse(block))
    }

    fn flush(&mut self) -> Result<(), IoError> {
        Err(self.refuse(0))
    }

    fn discard(&mut self, block: u64, _count: u64) -> Result<(), IoError> {
        Err(self.refuse(block))
    }
}
