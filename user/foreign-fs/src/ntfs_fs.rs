// SPDX-License-Identifier: MIT OR Apache-2.0
//! NTFS through the `ntfs` crate (read-only by design).
//!
//! The crate reads data runs as stored: it does not decompress NTFS
//! compression, decrypt EFS or follow reparse points (which include Windows'
//! "compact" system-file compression). Returning those bytes would hand the
//! caller garbage as if it were the file, so such files are refused.

use alloc::string::String;

use binrw::io::SeekFrom;
use ntfs::indexes::NtfsFileNameIndex;
use ntfs::structured_values::{NtfsFileAttributeFlags, NtfsFileNamespace, NtfsVolumeFlags};
use ntfs::{Ntfs, NtfsAttributeFlags, NtfsError, NtfsFile, NtfsReadSeek, NtfsTime};

use crate::io::Cursor;
use crate::{Disk, Entry, EntryKind, Error, Info, Kind, expected_len};

/// Records below this number are NTFS metadata ($MFT, $Bitmap, $Extend and
/// reserved records). Windows hides them; so does Toren.
const FIRST_USER_RECORD: u64 = 24;

/// 100 ns intervals from 1601-01-01 (NTFS) to 1970-01-01 (Unix).
const EPOCH_DIFFERENCE: i128 = 116_444_736_000_000_000;

pub(crate) struct NtfsFs<D: Disk> {
    ntfs: Ntfs,
    io: Cursor<D>,
}

fn map(error: NtfsError) -> Error {
    match error {
        NtfsError::Io(_) => Error::Io,
        _ => Error::Corrupt,
    }
}

fn unix_time(time: NtfsTime) -> Option<i64> {
    let seconds = (i128::from(time.nt_timestamp()) - EPOCH_DIFFERENCE).div_euclid(10_000_000);
    i64::try_from(seconds).ok()
}

/// Find the file at `parts`, starting at the root directory.
fn resolve<'n, D: Disk>(
    ntfs: &'n Ntfs,
    io: &mut Cursor<D>,
    parts: &[&str],
) -> Result<NtfsFile<'n>, Error> {
    let mut file = ntfs.root_directory(io).map_err(map)?;
    for part in parts {
        if !file.is_directory() {
            return Err(Error::NotADirectory);
        }
        let next = {
            let index = file.directory_index(io).map_err(map)?;
            let mut finder = index.finder();
            let entry = NtfsFileNameIndex::find(&mut finder, ntfs, io, part)
                .ok_or(Error::NotFound)?
                .map_err(map)?;
            if entry.file_reference().file_record_number() < FIRST_USER_RECORD {
                return Err(Error::NotFound);
            }
            entry.to_file(ntfs, io).map_err(map)?
        };
        file = next;
    }
    Ok(file)
}

/// What the file is, its size and modification time, from its records (the
/// copies in the parent's index can be out of date).
fn describe<D: Disk>(
    file: &NtfsFile<'_>,
    io: &mut Cursor<D>,
    name: String,
    name_lossy: bool,
) -> Result<Entry, Error> {
    let info = file.info().map_err(map)?;
    let reparse = info
        .file_attributes()
        .contains(NtfsFileAttributeFlags::REPARSE_POINT);
    let directory = file.is_directory();
    let kind = match (directory, reparse) {
        (true, true) => EntryKind::Symlink,
        (true, false) => EntryKind::Directory,
        (false, true) => EntryKind::Other,
        (false, false) => EntryKind::File,
    };
    let size = if directory {
        0
    } else {
        match file.data(io, "") {
            None => 0,
            Some(item) => item
                .map_err(map)?
                .to_attribute()
                .map_err(map)?
                .value_length(),
        }
    };
    Ok(Entry {
        name,
        name_lossy,
        kind,
        size,
        modified: unix_time(info.modification_time()),
    })
}

impl<D: Disk> NtfsFs<D> {
    pub(crate) fn open(mut io: Cursor<D>) -> Result<(Self, Info), Error> {
        let mut ntfs = Ntfs::new(&mut io).map_err(map)?;
        ntfs.read_upcase_table(&mut io).map_err(map)?;
        let label = match ntfs.volume_name(&mut io) {
            Some(name) => name.map_err(map)?.name().to_string_lossy(),
            None => String::new(),
        };
        let flags = ntfs.volume_info(&mut io).map_err(map)?.flags();
        let mut fs = NtfsFs { ntfs, io };
        let dirty = flags.contains(NtfsVolumeFlags::IS_DIRTY) || fs.hibernated()?;
        Ok((
            fs,
            Info {
                kind: Kind::Ntfs,
                label,
                dirty,
            },
        ))
    }

    /// Windows hibernated (or shut down with Fast Startup) with this volume
    /// mounted: `hiberfil.sys` starts with "hibr". Its cached changes are not
    /// on the disk yet. The same check as ntfs-3g's.
    fn hibernated(&mut self) -> Result<bool, Error> {
        let mut magic = [0u8; 4];
        match self.read(&["hiberfil.sys"], 0, &mut magic) {
            Ok(4) => Ok(magic.eq_ignore_ascii_case(b"hibr")),
            Ok(_) | Err(Error::NotFound | Error::Unsupported(_)) => Ok(false),
            Err(error) => Err(error),
        }
    }

    pub(crate) fn read_dir(
        &mut self,
        parts: &[&str],
        each: &mut dyn FnMut(Entry) -> bool,
    ) -> Result<(), Error> {
        let ntfs = &self.ntfs;
        let io = &mut self.io;
        let dir = resolve(ntfs, io, parts)?;
        if !dir.is_directory() {
            return Err(Error::NotADirectory);
        }
        let index = dir.directory_index(io).map_err(map)?;
        let mut entries = index.entries();
        while let Some(item) = entries.next(io) {
            let item = item.map_err(map)?;
            let Some(key) = item.key() else { continue };
            let key = key.map_err(map)?;
            // A file with a long name also has an 8.3 alias entry: list it once.
            if key.namespace() == NtfsFileNamespace::Dos {
                continue;
            }
            if item.file_reference().file_record_number() < FIRST_USER_RECORD {
                continue;
            }
            let (name, lossy) = match key.name().to_string() {
                Ok(name) => (name, false),
                Err(_) => (key.name().to_string_lossy(), true),
            };
            let file = item.to_file(ntfs, io).map_err(map)?;
            if !each(describe(&file, io, name, lossy)?) {
                break;
            }
        }
        Ok(())
    }

    pub(crate) fn metadata(&mut self, parts: &[&str]) -> Result<Entry, Error> {
        let file = resolve(&self.ntfs, &mut self.io, parts)?;
        let name = parts
            .last()
            .map(|name| String::from(*name))
            .unwrap_or_default();
        describe(&file, &mut self.io, name, false)
    }

    pub(crate) fn read(
        &mut self,
        parts: &[&str],
        offset: u64,
        buf: &mut [u8],
    ) -> Result<usize, Error> {
        let io = &mut self.io;
        let file = resolve(&self.ntfs, io, parts)?;
        if file.is_directory() {
            return Err(Error::IsADirectory);
        }
        let attributes = file.info().map_err(map)?.file_attributes();
        if attributes.contains(NtfsFileAttributeFlags::ENCRYPTED) {
            return Err(Error::Unsupported("EFS-encrypted file"));
        }
        if attributes.contains(NtfsFileAttributeFlags::REPARSE_POINT) {
            return Err(Error::Unsupported(
                "reparse point (link or Windows-compressed file)",
            ));
        }
        let Some(item) = file.data(io, "") else {
            return Ok(0);
        };
        let item = item.map_err(map)?;
        let attribute = item.to_attribute().map_err(map)?;
        let flags = attribute.flags();
        if flags.contains(NtfsAttributeFlags::COMPRESSED) {
            return Err(Error::Unsupported("NTFS-compressed file"));
        }
        if flags.contains(NtfsAttributeFlags::ENCRYPTED) {
            return Err(Error::Unsupported("EFS-encrypted file"));
        }
        let want = expected_len(attribute.value_length(), offset, buf.len());
        if want == 0 {
            return Ok(0);
        }
        let mut value = attribute.value(io).map_err(map)?;
        value.seek(io, SeekFrom::Start(offset)).map_err(map)?;
        let mut done = 0;
        while done < want {
            match value.read(io, &mut buf[done..want]).map_err(map)? {
                0 => return Err(Error::Corrupt),
                n => done += n,
            }
        }
        Ok(done)
    }
}
