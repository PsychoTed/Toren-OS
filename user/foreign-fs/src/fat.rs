// SPDX-License-Identifier: MIT OR Apache-2.0
//! FAT12/16/32 through `hadris-fat`: reading (writing is in `fat_write.rs`).

use alloc::boxed::Box;
use alloc::string::{String, ToString};

use hadris_fat::error::Error as FatError;
use hadris_fat::sync::{DirectoryEntry, FatDir, FatVolume, FatVolumeReadExt, FileEntry, SeekFrom};

use crate::io::Cursor;
use crate::{Disk, Entry, EntryKind, Error, Info, Kind, civil_to_unix, expected_len};

/// A FAT directory holds at most 65 536 32-byte records (the cluster-chain
/// limit of the specification); more entries than that means a loop.
const MAX_DIR_ENTRIES: usize = 65_536;

/// Attribute bit of the volume label record.
const ATTR_VOLUME_ID: u8 = 0x08;

pub(crate) struct FatFs<D: Disk> {
    pub(crate) volume: FatVolume<Cursor<D>>,
    /// `Some` when opened for writing (`fat_write.rs`).
    pub(crate) writable: Option<crate::fat_write::Writable>,
}

/// A resolved path: the root has no directory entry of its own.
pub(crate) enum Node {
    Root,
    Entry(Box<FileEntry>),
}

pub(crate) fn map(error: FatError) -> Error {
    match error {
        FatError::EntryNotFound => Error::NotFound,
        FatError::NotADirectory => Error::NotADirectory,
        FatError::NotAFile => Error::IsADirectory,
        FatError::InvalidPath => Error::BadPath,
        FatError::Io(_) | FatError::IoContext { .. } => Error::Io,
        _ => Error::Corrupt,
    }
}

impl<D: Disk> FatFs<D> {
    pub(crate) fn open(cursor: Cursor<D>) -> Result<(Self, Info), Error> {
        let volume = FatVolume::open(cursor).map_err(map)?;
        let label = volume.volume_info().volume_label().trim_end().to_string();
        let label = if label == "NO NAME" {
            String::new()
        } else {
            label
        };
        let dirty = volume.read_status_flags().map_err(map)?.dirty;
        Ok((
            FatFs {
                volume,
                writable: None,
            },
            Info {
                kind: Kind::Fat,
                label,
                dirty,
            },
        ))
    }

    pub(crate) fn dir(&self, node: &Node) -> Result<FatDir<'_, Cursor<D>>, Error> {
        match node {
            Node::Root => Ok(self.volume.root_dir()),
            Node::Entry(entry) => self.volume.open_dir_entry(entry).map_err(map),
        }
    }

    pub(crate) fn resolve(&self, parts: &[&str]) -> Result<Node, Error> {
        let mut node = Node::Root;
        for part in parts {
            let dir = self.dir(&node)?;
            let found = dir.find(part).map_err(map)?.ok_or(Error::NotFound)?;
            if is_dot_or_label(&found) {
                return Err(Error::NotFound);
            }
            node = Node::Entry(Box::new(found));
        }
        Ok(node)
    }

    pub(crate) fn read_dir(
        &mut self,
        parts: &[&str],
        each: &mut dyn FnMut(Entry) -> bool,
    ) -> Result<(), Error> {
        let node = self.resolve(parts)?;
        let dir = self.dir(&node)?;
        for (count, item) in dir.entries().enumerate() {
            if count >= MAX_DIR_ENTRIES {
                return Err(Error::Corrupt);
            }
            let DirectoryEntry::Entry(entry) = item.map_err(map)?;
            if is_dot_or_label(&entry) {
                continue;
            }
            if !each(to_entry(&entry)) {
                break;
            }
        }
        Ok(())
    }

    pub(crate) fn metadata(&mut self, parts: &[&str]) -> Result<Entry, Error> {
        match self.resolve(parts)? {
            Node::Root => Ok(root_entry()),
            Node::Entry(entry) => Ok(to_entry(&entry)),
        }
    }

    pub(crate) fn read(
        &mut self,
        parts: &[&str],
        offset: u64,
        buf: &mut [u8],
    ) -> Result<usize, Error> {
        let entry = match self.resolve(parts)? {
            Node::Root => return Err(Error::IsADirectory),
            Node::Entry(entry) if entry.is_directory() => return Err(Error::IsADirectory),
            Node::Entry(entry) => *entry,
        };
        let want = expected_len(entry.len(), offset, buf.len());
        if want == 0 {
            return Ok(0);
        }
        let mut reader = self.volume.read_file(&entry).map_err(map)?;
        reader
            .seek(SeekFrom::Start(offset))
            .map_err(|_| Error::Corrupt)?;
        let mut done = 0;
        while done < want {
            match reader.read(&mut buf[done..want]) {
                Ok(0) => return Err(Error::Corrupt), // the cluster chain ends before the size
                Ok(n) => done += n,
                Err(_) => return Err(Error::Corrupt),
            }
        }
        Ok(done)
    }
}

fn is_dot_or_label(entry: &FileEntry) -> bool {
    let name = entry.name();
    name == "." || name == ".." || entry.attributes().bits() & ATTR_VOLUME_ID != 0
}

pub(crate) fn root_entry() -> Entry {
    Entry {
        name: String::new(),
        name_lossy: false,
        kind: EntryKind::Directory,
        size: 0,
        modified: None,
    }
}

fn to_entry(entry: &FileEntry) -> Entry {
    let name = entry.name();
    let directory = entry.is_directory();
    let stamp = entry.modified();
    let (date, time) = (stamp.date, stamp.time);
    let modified = civil_to_unix(
        1980 + i64::from(date >> 9),
        u32::from((date >> 5) & 0xF),
        u32::from(date & 0x1F),
        u32::from(time >> 11),
        u32::from((time >> 5) & 0x3F),
        u32::from(time & 0x1F) * 2,
    );
    Entry {
        name_lossy: name.contains('\u{FFFD}'),
        name: name.into_owned(),
        kind: if directory {
            EntryKind::Directory
        } else {
            EntryKind::File
        },
        size: if directory { 0 } else { entry.len() },
        modified,
    }
}
