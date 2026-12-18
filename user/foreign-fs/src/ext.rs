// SPDX-License-Identifier: MIT OR Apache-2.0
//! ext2/3/4 through `ext4-view` (read-only by design; it replays the journal
//! in memory, never on disk).

use alloc::boxed::Box;
use alloc::string::{String, ToString};

use ext4_view::{Ext4, Ext4Error, FileType, Metadata};

use crate::io::Cursor;
use crate::{Disk, Entry, EntryKind, Error, Info, Kind, expected_len};

pub(crate) struct ExtFs {
    fs: Ext4,
}

fn map(error: Ext4Error) -> Error {
    match error {
        Ext4Error::NotFound => Error::NotFound,
        Ext4Error::NotADirectory => Error::NotADirectory,
        Ext4Error::IsADirectory => Error::IsADirectory,
        Ext4Error::NotAbsolute
        | Ext4Error::MalformedPath
        | Ext4Error::PathTooLong
        | Ext4Error::NotUtf8 => Error::BadPath,
        Ext4Error::Encrypted => Error::Unsupported("encrypted directory (fscrypt)"),
        Ext4Error::IsASpecialFile => Error::Unsupported("device, FIFO or socket"),
        Ext4Error::Incompatible(_) => Error::Unsupported("an ext4 feature ext4-view does not read"),
        Ext4Error::Io(_) => Error::Io,
        _ => Error::Corrupt,
    }
}

fn kind_of(file_type: FileType) -> EntryKind {
    match file_type {
        FileType::Regular => EntryKind::File,
        FileType::Directory => EntryKind::Directory,
        FileType::Symlink => EntryKind::Symlink,
        _ => EntryKind::Other,
    }
}

fn to_entry(name: String, name_lossy: bool, metadata: &Metadata) -> Entry {
    let kind = kind_of(metadata.file_type());
    Entry {
        name,
        name_lossy,
        kind,
        size: if kind == EntryKind::Directory {
            0
        } else {
            metadata.len()
        },
        modified: Some(metadata.modified().seconds()),
    }
}

impl ExtFs {
    pub(crate) fn open<D: Disk + 'static>(cursor: Cursor<D>) -> Result<(Self, Info), Error> {
        let fs = Ext4::load(Box::new(cursor)).map_err(map)?;
        let label = fs
            .label()
            .to_str()
            .map(|label| label.to_string())
            .unwrap_or_default();
        // The library replays a dirty journal in memory, so what it shows is
        // current; `dirty` is for file systems that cannot do that.
        Ok((
            ExtFs { fs },
            Info {
                kind: Kind::Ext,
                label,
                dirty: false,
            },
        ))
    }

    pub(crate) fn read_dir(
        &mut self,
        path: &str,
        each: &mut dyn FnMut(Entry) -> bool,
    ) -> Result<(), Error> {
        for item in self.fs.read_dir(path).map_err(map)? {
            let entry = item.map_err(map)?;
            let raw = entry.file_name();
            let bytes: &[u8] = raw.as_ref();
            if bytes == b"." || bytes == b".." {
                continue;
            }
            let (name, lossy) = match raw.as_str() {
                Ok(name) => (name.to_string(), false),
                Err(_) => (String::from_utf8_lossy(bytes).into_owned(), true),
            };
            let metadata = entry.metadata().map_err(map)?;
            if !each(to_entry(name, lossy, &metadata)) {
                break;
            }
        }
        Ok(())
    }

    pub(crate) fn metadata(&mut self, path: &str) -> Result<Entry, Error> {
        let metadata = self.fs.symlink_metadata(path).map_err(map)?;
        let name = path
            .rsplit('/')
            .find(|part| !part.is_empty())
            .unwrap_or("")
            .to_string();
        Ok(to_entry(name, false, &metadata))
    }

    pub(crate) fn read(&mut self, path: &str, offset: u64, buf: &mut [u8]) -> Result<usize, Error> {
        let metadata = self.fs.symlink_metadata(path).map_err(map)?;
        match kind_of(metadata.file_type()) {
            EntryKind::File => {}
            EntryKind::Directory => return Err(Error::IsADirectory),
            EntryKind::Symlink => {
                return Err(Error::Unsupported("reading through a symbolic link"));
            }
            EntryKind::Other => return Err(Error::Unsupported("device, FIFO or socket")),
        }
        let want = expected_len(metadata.len(), offset, buf.len());
        if want == 0 {
            return Ok(0);
        }
        let mut file = self.fs.open(path).map_err(map)?;
        file.seek_to(offset).map_err(map)?;
        let mut done = 0;
        while done < want {
            match file.read_bytes(&mut buf[done..want]).map_err(map)? {
                0 => return Err(Error::Corrupt),
                n => done += n,
            }
        }
        Ok(done)
    }
}
