// SPDX-License-Identifier: MIT OR Apache-2.0
//! The request handling of `tfs-server`, free of system calls so that it runs in the host
//! tests. One TFS pool with one volume, `home`, served by path: on a disk when there is one
//! (see [`classify`] for which disks it may use), otherwise on a [`MemDevice`].

use crate::access::{self, Access};
use crate::protocol::{
    ENTRY_HEADER, ERR_EXISTS, ERR_INTERNAL, ERR_INVALID_NAME, ERR_INVALID_RENAME,
    ERR_IS_A_DIRECTORY, ERR_MALFORMED, ERR_NO_SPACE, ERR_NOT_A_DIRECTORY, ERR_NOT_EMPTY,
    ERR_NOT_FOUND, FAILURE, KIND_DIR, KIND_FILE, LIST, MKDIR, READ, REMOVE, RENAME, WRITE,
};
use alloc::vec;
use tfs::dev::{BlockDevice, IoError, MemDevice};
use tfs::format::LABEL_MAGIC;
use tfs::fs::{Fs, FsError, ObjKind, SALT_SIZE, VolId};

/// The RAM pool: 2048 blocks of 4 KiB (8 MiB). About 4 MiB of it holds file data; the rest is
/// TFS's fixed areas and reserve (measured 2026-12-15: 4 MiB pools hold only about 1 MiB).
pub const POOL_BLOCKS: u64 = 2048;

/// Chunk size of the files the service creates: 16 KiB. Every write rewrites its chunks whole
/// (copy-on-write) and freed blocks wait 32 commits, so with one commit per request small
/// appends fill an 8 MiB pool at 48% of it with 128 KiB chunks and at 76% with 16 KiB
/// (John's choice, 2026-12-15; reports/tfs-capacity-8mib.md in the project files).
const CHUNK_LOG2: u8 = 14;

/// The volume the service creates and serves.
pub const VOLUME: &[u8] = b"home";

/// Files the volume starts with.
const SEED: &[(&[u8], &[u8])] = &[(
    b"/readme.txt",
    b"Welcome to Toren OS!\n\
      \n\
      This is a kernel written from scratch in Rust.\n\
      No Linux under the hood, no DOS, just your code.\n\
      \n\
      Files live in TFS, the Toren File System: on a disk when Toren\n\
      finds one it may use, otherwise in RAM (gone after a restart).\n\
      Try 'ls', 'cat', 'write', 'mkdir' and 'rm'. 'lang sv' switches to Swedish.\n",
)];

pub struct Service<D: BlockDevice = MemDevice> {
    /// `None` only if a remount failed: every request then fails.
    fs: Option<Fs<D>>,
    vol: VolId,
}

/// The first bytes of block 0 of a disk that its owner has given to Toren to format (a test or
/// scratch disk). Any other disk is formatted only if it is [`DiskKind::Blank`].
pub const SCRATCH_MAGIC: &[u8] = b"TOREN-SCRATCH-DISK";

/// The blocks at each end of a disk that [`classify`] reads: 1 MiB. Partition tables (MBR,
/// GPT and its backup at the disk's end) and the signatures of common file systems (FAT,
/// NTFS, ext2/3/4, XFS, Btrfs, ISO 9660, ZFS labels, LVM, swap) all lie in the first or last
/// megabyte.
pub const PROBE_BLOCKS: u64 = 256;

/// What a disk holds, as far as the service needs to know.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum DiskKind {
    /// A TFS label at either end: mount it, never format it.
    Tfs,
    /// Block 0 starts with [`SCRATCH_MAGIC`]: may be formatted.
    Scratch,
    /// The first and last [`PROBE_BLOCKS`] are all zero: may be formatted.
    Blank,
    /// Anything else (a partition table, another file system, unknown data): left alone.
    Other,
}

/// Look at both ends of `dev` and say what it holds. Reads at most 2 × [`PROBE_BLOCKS`]
/// blocks, one at a time, and writes nothing.
pub fn classify<D: BlockDevice>(dev: &mut D) -> Result<DiskKind, IoError> {
    const BLOCK: usize = tfs::format::BLOCK_SIZE;
    let blocks = dev.block_count();
    let mut buf = vec![0u8; BLOCK];
    let mut zero = true;
    let mut scratch = false;
    let head = 0..PROBE_BLOCKS.min(blocks);
    let tail = blocks.saturating_sub(PROBE_BLOCKS).max(head.end)..blocks;
    for block in head.chain(tail) {
        dev.read(block, &mut buf)?;
        if (block == 0 || block == blocks - 1) && buf.starts_with(&LABEL_MAGIC) {
            return Ok(DiskKind::Tfs);
        }
        if block == 0 && buf.starts_with(SCRATCH_MAGIC) {
            scratch = true;
        }
        zero &= buf.iter().all(|&b| b == 0);
    }
    Ok(if scratch {
        DiskKind::Scratch
    } else if zero && blocks > 0 {
        DiskKind::Blank
    } else {
        DiskKind::Other
    })
}

/// An error code for the client (`protocol::ERR_*`).
type Code = u32;

fn code(e: FsError) -> Code {
    match e {
        FsError::NotFound { .. } | FsError::NoSuchName => ERR_NOT_FOUND,
        FsError::Exists => ERR_EXISTS,
        FsError::NotADirectory { .. } | FsError::WrongType { .. } => ERR_NOT_A_DIRECTORY,
        FsError::IsADirectory { .. } => ERR_IS_A_DIRECTORY,
        FsError::NotEmpty { .. } => ERR_NOT_EMPTY,
        FsError::PoolFull
        | FsError::QuotaExceeded { .. }
        | FsError::FileTooLarge
        | FsError::NoObjectNumbers
        | FsError::BucketFull => ERR_NO_SPACE,
        FsError::InvalidName => ERR_INVALID_NAME,
        FsError::InvalidRename => ERR_INVALID_RENAME,
        _ => ERR_INTERNAL,
    }
}

/// Split an absolute path into its parent directory and last name. `/a/b` gives (`/a`, `b`);
/// the root itself has no name and is refused, as are `.` and `..` as the last name.
fn split(path: &[u8]) -> Result<(&[u8], &[u8]), Code> {
    let path = path.strip_suffix(b"/").unwrap_or(path);
    let i = path.iter().rposition(|&b| b == b'/').ok_or(ERR_MALFORMED)?;
    let (parent, name) = (&path[..i.max(1)], &path[i + 1..]);
    if name.is_empty() || name == b"." || name == b".." {
        return Err(ERR_INVALID_NAME);
    }
    Ok((parent, name))
}

fn u32_at(b: &[u8], at: usize) -> Option<u32> {
    Some(u32::from_le_bytes(b.get(at..at + 4)?.try_into().ok()?))
}

fn u64_at(b: &[u8], at: usize) -> Option<u64> {
    Some(u64::from_le_bytes(b.get(at..at + 8)?.try_into().ok()?))
}

/// A path in a request: absolute.
fn path(b: &[u8]) -> Result<&[u8], Code> {
    if b.first() == Some(&b'/') {
        Ok(b)
    } else {
        Err(ERR_MALFORMED)
    }
}

/// A parsed request. Its paths are the ones checked and the ones used.
enum Request<'a> {
    List {
        start: usize,
        path: &'a [u8],
    },
    Read {
        offset: u64,
        path: &'a [u8],
    },
    Write {
        offset: u64,
        path: &'a [u8],
        data: &'a [u8],
    },
    Mkdir(&'a [u8]),
    Remove(&'a [u8]),
    Rename {
        from: &'a [u8],
        to: &'a [u8],
    },
}

impl<'a> Request<'a> {
    fn parse(op: u32, payload: &'a [u8]) -> Result<Self, Code> {
        // `u16 length` + that many bytes, then the rest.
        let counted = |payload: &'a [u8]| -> Result<(&'a [u8], &'a [u8]), Code> {
            let len = payload.get(..2).ok_or(ERR_MALFORMED)?;
            let end = 2 + u16::from_le_bytes([len[0], len[1]]) as usize;
            Ok((payload.get(2..end).ok_or(ERR_MALFORMED)?, &payload[end..]))
        };
        Ok(match op {
            LIST => Request::List {
                start: u32_at(payload, 0).ok_or(ERR_MALFORMED)? as usize,
                path: path(&payload[4..])?,
            },
            READ => Request::Read {
                offset: u64_at(payload, 0).ok_or(ERR_MALFORMED)?,
                path: path(&payload[8..])?,
            },
            WRITE => {
                let offset = u64_at(payload, 0).ok_or(ERR_MALFORMED)?;
                let (p, data) = counted(&payload[8..])?;
                Request::Write {
                    offset,
                    path: path(p)?,
                    data,
                }
            }
            MKDIR => Request::Mkdir(path(payload)?),
            REMOVE => Request::Remove(path(payload)?),
            RENAME => {
                let (from, to) = counted(payload)?;
                Request::Rename {
                    from: path(from)?,
                    to: path(to)?,
                }
            }
            _ => return Err(ERR_MALFORMED),
        })
    }

    fn paths(&self) -> (&'a [u8], Option<&'a [u8]>) {
        match *self {
            Request::List { path, .. }
            | Request::Read { path, .. }
            | Request::Write { path, .. }
            | Request::Mkdir(path)
            | Request::Remove(path) => (path, None),
            Request::Rename { from, to } => (from, Some(to)),
        }
    }
}

#[cfg(test)]
impl Service<MemDevice> {
    /// A new RAM pool of `blocks` 4 KiB blocks (see [`Service::create`]).
    pub fn new(blocks: u64, seed: [u8; 32], now_ns: u64) -> Result<Self, FsError> {
        Self::create(MemDevice::new(blocks), seed, now_ns)
    }
}

impl<D: BlockDevice> Service<D> {
    /// Format `device` as a new pool with the `home` volume and the seed files. `seed` gives
    /// the pool and volume UUIDs and the directory-hash salt. Callers check with [`classify`]
    /// that the device may be formatted.
    pub fn create(device: D, seed: [u8; 32], now_ns: u64) -> Result<Self, FsError> {
        let mut pool_uuid = [0; 16];
        let mut device_uuid = [0; 16];
        pool_uuid.copy_from_slice(&seed[..16]);
        device_uuid.copy_from_slice(&seed[16..]);
        let mut volume_uuid = pool_uuid;
        volume_uuid[15] ^= 1;
        // Derived from `seed` only (no fixed bytes): see `seed()` in main.rs for where it comes from.
        let salt: [u8; SALT_SIZE] =
            core::array::from_fn(|i| seed[i % seed.len()].rotate_left(i as u32 % 8) ^ i as u8);
        let mut fs = Fs::create(device, pool_uuid, device_uuid, false)?;
        fs.set_time(now_ns);
        let vol = fs.create_volume(VOLUME, volume_uuid, salt)?;
        fs.commit()?;
        let mut service = Service { fs: Some(fs), vol };
        for (path, data) in SEED {
            service.write(path, 0, data).map_err(|_| FsError::Aborted)?;
        }
        Ok(service)
    }

    /// Mount the pool on `device` and its `home` volume.
    pub fn mount(device: D, now_ns: u64) -> Result<Self, FsError> {
        let (mut fs, _) = Fs::open(device, false)?;
        fs.set_time(now_ns);
        let vol = fs.volume_by_name(VOLUME)?.ok_or(FsError::NoSuchName)?;
        Ok(Service { fs: Some(fs), vol })
    }

    /// Handle one request (`op`, `payload`) that came through an endpoint with `access` and
    /// write the reply payload into `out`. Returns the reply operation and its length; a failure
    /// is `FAILURE` with a 4-byte code. The request is parsed once, its paths are checked
    /// ([`access::check`]), and only then is it carried out on exactly those paths.
    pub fn handle(
        &mut self,
        access: Access,
        op: u32,
        payload: &[u8],
        out: &mut [u8],
        now_ns: u64,
    ) -> (u32, usize) {
        if let Some(fs) = &mut self.fs {
            fs.set_time(now_ns);
        }
        let result = Request::parse(op, payload)
            .and_then(|request| {
                let (first, second) = request.paths();
                match second {
                    Some(second) => access::check(access, op, &[first, second]),
                    None => access::check(access, op, &[first]),
                }?;
                Ok(request)
            })
            .and_then(|request| match request {
                Request::List { start, path } => self.list(start, path, out),
                Request::Read { offset, path } => self.read(offset, path, out),
                Request::Write { offset, path, data } => self.write(path, offset, data),
                Request::Mkdir(path) => self.mutate(path, |fs, vol, dir, name| {
                    fs.mkdir(vol, dir, name).map(drop)
                }),
                Request::Remove(path) => self.remove(path),
                Request::Rename { from, to } => self.rename(from, to),
            });
        match result {
            Ok(len) => (op, len),
            Err(code) => {
                if let Some(b) = out.get_mut(..4) {
                    b.copy_from_slice(&code.to_le_bytes());
                }
                (FAILURE, 4)
            }
        }
    }

    fn list(&mut self, start: usize, path: &[u8], out: &mut [u8]) -> Result<usize, Code> {
        let (fs, vol) = self.fs()?;
        let dir = fs.resolve(vol, path).map_err(code)?;
        if fs.stat(vol, dir).map_err(code)?.kind != ObjKind::Dir {
            return Err(ERR_NOT_A_DIRECTORY);
        }
        let mut entries = fs.read_dir(vol, dir).map_err(code)?;
        entries.sort_by(|a, b| a.name.cmp(&b.name));
        let total = u32::try_from(entries.len()).map_err(|_| ERR_INTERNAL)?;
        out.get_mut(..4)
            .ok_or(ERR_INTERNAL)?
            .copy_from_slice(&total.to_le_bytes());
        let mut at = 4;
        for e in entries.iter().skip(start) {
            let end = at + ENTRY_HEADER + e.name.len();
            if end > out.len() {
                break;
            }
            let (kind, size) = match e.kind {
                ObjKind::Dir => (KIND_DIR, 0),
                ObjKind::File => (KIND_FILE, fs.stat(vol, e.obj).map_err(code)?.size),
            };
            out[at] = kind;
            out[at + 1] = u8::try_from(e.name.len()).map_err(|_| ERR_INTERNAL)?;
            out[at + 2..at + ENTRY_HEADER].copy_from_slice(&size.to_le_bytes());
            out[at + ENTRY_HEADER..end].copy_from_slice(&e.name);
            at = end;
        }
        Ok(at)
    }

    fn read(&mut self, offset: u64, path: &[u8], out: &mut [u8]) -> Result<usize, Code> {
        let (fs, vol) = self.fs()?;
        let obj = fs.resolve(vol, path).map_err(code)?;
        let inode = fs.stat(vol, obj).map_err(code)?;
        if inode.kind != ObjKind::File {
            return Err(ERR_IS_A_DIRECTORY);
        }
        let room = out.len().checked_sub(8).ok_or(ERR_INTERNAL)?;
        let len = inode.size.saturating_sub(offset).min(room as u64) as usize;
        let data = if len == 0 {
            alloc::vec::Vec::new()
        } else {
            fs.read(vol, obj, offset, len).map_err(code)?
        };
        out[..8].copy_from_slice(&inode.size.to_le_bytes());
        out[8..8 + data.len()].copy_from_slice(&data);
        Ok(8 + data.len())
    }

    /// Write `data` at `offset`; offset 0 creates the file or truncates it first.
    fn write(&mut self, path: &[u8], offset: u64, data: &[u8]) -> Result<usize, Code> {
        let (parent, name) = split(path)?;
        let (fs, vol) = self.fs()?;
        let dir = fs.resolve(vol, parent).map_err(code)?;
        let entry = fs.lookup(vol, dir, name).map_err(code)?;
        let result = (|| {
            let obj = match entry {
                Some(e) if e.kind == ObjKind::Dir => {
                    return Err(FsError::IsADirectory { obj: e.obj });
                }
                Some(e) => e.obj,
                None if offset == 0 => fs.create_at(vol, dir, name, Some(CHUNK_LOG2))?,
                None => return Err(FsError::NoSuchName),
            };
            if offset == 0 {
                fs.truncate(vol, obj, 0)?;
            }
            fs.write(vol, obj, offset, data)
        })();
        self.finish(result)
    }

    fn remove(&mut self, path: &[u8]) -> Result<usize, Code> {
        let (parent, name) = split(path)?;
        let (fs, vol) = self.fs()?;
        let dir = fs.resolve(vol, parent).map_err(code)?;
        let entry = fs
            .lookup(vol, dir, name)
            .map_err(code)?
            .ok_or(ERR_NOT_FOUND)?;
        let result = match entry.kind {
            ObjKind::Dir => fs.rmdir(vol, dir, name),
            ObjKind::File => fs.unlink(vol, dir, name),
        };
        self.finish(result)
    }

    /// Move `from` to `to` in one transaction, replacing a file at `to` (see `protocol::RENAME`).
    fn rename(&mut self, from: &[u8], to: &[u8]) -> Result<usize, Code> {
        let (from_parent, from_name) = split(from)?;
        let (to_parent, to_name) = split(to)?;
        let (fs, vol) = self.fs()?;
        let from_dir = fs.resolve(vol, from_parent).map_err(code)?;
        let to_dir = fs.resolve(vol, to_parent).map_err(code)?;
        let result = fs.rename(vol, from_dir, from_name, to_dir, to_name);
        self.finish(result)
    }

    /// Run `f` on the parent directory and last name of `path`, then commit.
    fn mutate(
        &mut self,
        path: &[u8],
        f: impl FnOnce(&mut Fs<D>, VolId, u64, &[u8]) -> Result<(), FsError>,
    ) -> Result<usize, Code> {
        let (parent, name) = split(path)?;
        let (fs, vol) = self.fs()?;
        let dir = fs.resolve(vol, parent).map_err(code)?;
        let result = f(fs, vol, dir, name);
        self.finish(result)
    }

    /// Every changing request is one transaction: commit it, or on any error drop what it
    /// changed in memory ([`Fs::discard`]), so the service keeps working after, say, a full
    /// pool. Only a failed superblock write (which a `MemDevice` never gives, a disk can)
    /// leaves the durable state unknown; then the device is mounted again. A disk whose driver
    /// has failed refuses the remount too, and every later request fails (fail closed).
    fn finish(&mut self, result: Result<(), FsError>) -> Result<usize, Code> {
        let (fs, _) = self.fs()?;
        match result.and_then(|()| fs.commit().map(drop)) {
            Ok(()) => Ok(0),
            Err(e) => {
                if fs.discard().is_err() {
                    self.remount();
                }
                Err(code(e))
            }
        }
    }

    fn remount(&mut self) {
        let Some(fs) = self.fs.take() else { return };
        if let Ok((mut fs, _)) = Fs::open(fs.into_device(), false)
            && let Ok(Some(vol)) = fs.volume_by_name(VOLUME)
        {
            self.fs = Some(fs);
            self.vol = vol;
        }
    }

    fn fs(&mut self) -> Result<(&mut Fs<D>, VolId), Code> {
        Ok((self.fs.as_mut().ok_or(ERR_INTERNAL)?, self.vol))
    }
}

/// The largest reply payload a request can get.
#[cfg(test)]
pub const MAX_REPLY: usize = libtoren::wire::MAX_MESSAGE - libtoren::wire::HEADER_SIZE;

#[cfg(test)]
mod tests {
    use super::*;
    use alloc::vec::Vec;

    fn service() -> Service {
        Service::new(1024, [7; 32], 1).unwrap()
    }

    fn call<D: BlockDevice>(s: &mut Service<D>, op: u32, payload: &[u8]) -> (u32, Vec<u8>) {
        let mut out = [0; MAX_REPLY];
        let (op, len) = s.handle(Access::General, op, payload, &mut out, 2);
        (op, out[..len].to_vec())
    }

    fn with_u64(n: u64, path: &[u8]) -> Vec<u8> {
        let mut p = n.to_le_bytes().to_vec();
        p.extend_from_slice(path);
        p
    }

    fn write<D: BlockDevice>(
        s: &mut Service<D>,
        offset: u64,
        path: &[u8],
        data: &[u8],
    ) -> (u32, Vec<u8>) {
        let mut p = offset.to_le_bytes().to_vec();
        p.extend_from_slice(&(path.len() as u16).to_le_bytes());
        p.extend_from_slice(path);
        p.extend_from_slice(data);
        call(s, WRITE, &p)
    }

    fn names(reply: &[u8]) -> Vec<(u8, u64, Vec<u8>)> {
        let mut v = Vec::new();
        let mut at = 4;
        while at < reply.len() {
            let len = reply[at + 1] as usize;
            let size = u64::from_le_bytes(reply[at + 2..at + 10].try_into().unwrap());
            v.push((reply[at], size, reply[at + 10..at + 10 + len].to_vec()));
            at += 10 + len;
        }
        v
    }

    fn failure(code: u32) -> (u32, Vec<u8>) {
        (FAILURE, code.to_le_bytes().to_vec())
    }

    #[test]
    fn seed_file_is_listed_and_readable() {
        let mut s = service();
        let (op, r) = call(&mut s, LIST, &[0, 0, 0, 0, b'/']);
        assert_eq!(op, LIST);
        let seed = SEED[0].1;
        assert_eq!(
            names(&r),
            [(KIND_FILE, seed.len() as u64, b"readme.txt".to_vec())]
        );
        let (op, r) = call(&mut s, READ, &with_u64(0, b"/readme.txt"));
        assert_eq!(op, READ);
        assert_eq!(&r[8..], seed);
    }

    fn call_as(s: &mut Service, access: Access, op: u32, payload: &[u8]) -> (u32, Vec<u8>) {
        let mut out = [0; MAX_REPLY];
        let (op, len) = s.handle(access, op, payload, &mut out, 2);
        (op, out[..len].to_vec())
    }

    fn rename_payload(from: &[u8], to: &[u8]) -> Vec<u8> {
        let mut p = (from.len() as u16).to_le_bytes().to_vec();
        p.extend_from_slice(from);
        p.extend_from_slice(to);
        p
    }

    fn read_all(s: &mut Service, access: Access, path: &[u8]) -> (u32, Vec<u8>) {
        let (op, r) = call_as(s, access, READ, &with_u64(0, path));
        if op == READ {
            (op, r[8..].to_vec())
        } else {
            (op, r)
        }
    }

    #[test]
    fn rename_replaces_a_file_atomically() {
        let mut s = service();
        assert_eq!(write(&mut s, 0, b"/a.conf", b"old"), (WRITE, Vec::new()));
        assert_eq!(write(&mut s, 0, b"/a.tmp", b"new"), (WRITE, Vec::new()));
        assert_eq!(
            call(&mut s, RENAME, &rename_payload(b"/a.tmp", b"/a.conf")),
            (RENAME, Vec::new())
        );
        assert_eq!(
            read_all(&mut s, Access::General, b"/a.conf"),
            (READ, b"new".to_vec())
        );
        assert_eq!(
            call(&mut s, READ, &with_u64(0, b"/a.tmp")),
            failure(ERR_NOT_FOUND)
        );
        // Into another directory, and a directory with what it holds.
        assert_eq!(call(&mut s, MKDIR, b"/d"), (MKDIR, Vec::new()));
        assert_eq!(
            call(&mut s, RENAME, &rename_payload(b"/a.conf", b"/d/b.conf")),
            (RENAME, Vec::new())
        );
        assert_eq!(
            call(&mut s, RENAME, &rename_payload(b"/d", b"/e")),
            (RENAME, Vec::new())
        );
        assert_eq!(
            read_all(&mut s, Access::General, b"/e/b.conf"),
            (READ, b"new".to_vec())
        );
        // Errors leave everything as it was and the service working.
        assert_eq!(
            call(&mut s, RENAME, &rename_payload(b"/e", b"/e/inner")),
            failure(ERR_INVALID_RENAME)
        );
        assert_eq!(
            call(&mut s, RENAME, &rename_payload(b"/missing", b"/x")),
            failure(ERR_NOT_FOUND)
        );
        assert_eq!(
            call(&mut s, RENAME, &rename_payload(b"/readme.txt", b"/e")),
            failure(ERR_IS_A_DIRECTORY)
        );
        assert_eq!(call(&mut s, RENAME, &[5, 0, b'/']), failure(ERR_MALFORMED));
        assert_eq!(
            call(&mut s, RENAME, &rename_payload(b"/e/b.conf", b"e")),
            failure(ERR_MALFORMED)
        );
        assert_eq!(
            read_all(&mut s, Access::General, b"/e/b.conf"),
            (READ, b"new".to_vec())
        );
    }

    /// The two endpoints of ADR-0028: ordinary clients never reach the settings directories,
    /// the settings service reaches nothing else. Denied requests change nothing.
    #[test]
    fn settings_directories_are_private_to_the_settings_endpoint() {
        let mut s = service();
        let denied = failure(crate::protocol::ERR_DENIED);
        let general = Access::General;
        let settings = Access::Settings;
        // Ordinary clients may create the directories above, not the settings directory.
        assert_eq!(
            call_as(&mut s, general, MKDIR, b"/system"),
            (MKDIR, Vec::new())
        );
        assert_eq!(call_as(&mut s, general, MKDIR, b"/system/settings"), denied);
        assert_eq!(
            call_as(&mut s, general, MKDIR, b"/system/x/../settings"),
            denied
        );
        assert_eq!(
            call_as(&mut s, settings, MKDIR, b"/system/settings"),
            (MKDIR, Vec::new())
        );
        assert_eq!(
            call_as(&mut s, settings, MKDIR, b"/user"),
            (MKDIR, Vec::new())
        );
        assert_eq!(
            call_as(&mut s, settings, MKDIR, b"/user/settings"),
            (MKDIR, Vec::new())
        );
        // The service's atomic save: temporary file, then rename over the old one.
        let save = |s: &mut Service, text: &[u8]| {
            let mut p = 0u64.to_le_bytes().to_vec();
            let tmp = b"/system/settings/desktop.conf.tmp";
            p.extend_from_slice(&(tmp.len() as u16).to_le_bytes());
            p.extend_from_slice(tmp);
            p.extend_from_slice(text);
            assert_eq!(call_as(s, settings, WRITE, &p), (WRITE, Vec::new()));
            let rename = rename_payload(tmp, b"/system/settings/desktop.conf");
            assert_eq!(call_as(s, settings, RENAME, &rename), (RENAME, Vec::new()));
        };
        save(&mut s, b"a = 1\n");
        save(&mut s, b"a = 2\n");
        let conf = b"/system/settings/desktop.conf";
        assert_eq!(
            read_all(&mut s, settings, conf),
            (READ, b"a = 2\n".to_vec())
        );
        // Nothing of it through the ordinary endpoint, however the path is spelled.
        for path in [
            &conf[..],
            b"//system/./settings/desktop.conf",
            b"/user/../system/settings/desktop.conf",
        ] {
            assert_eq!(read_all(&mut s, general, path), denied);
            assert_eq!(call_as(&mut s, general, REMOVE, path), denied);
            assert_eq!(
                call_as(&mut s, general, RENAME, &rename_payload(path, b"/stolen")),
                denied
            );
        }
        assert_eq!(
            call_as(
                &mut s,
                general,
                LIST,
                &[
                    0, 0, 0, 0, b'/', b'u', b's', b'e', b'r', b'/', b's', b'e', b't', b't', b'i',
                    b'n', b'g', b's'
                ]
            ),
            denied
        );
        assert_eq!(
            write(&mut s, 0, b"/system/settings/desktop.conf", b"evil"),
            denied
        );
        assert_eq!(write(&mut s, 0, b"/a.conf", b"evil"), (WRITE, Vec::new()));
        assert_eq!(
            call_as(&mut s, general, RENAME, &rename_payload(b"/a.conf", conf)),
            denied
        );
        assert_eq!(
            call_as(
                &mut s,
                general,
                RENAME,
                &rename_payload(b"/system", b"/old")
            ),
            denied
        );
        // Not empty, so not removable; a file in its place is refused.
        assert_eq!(
            call_as(&mut s, general, REMOVE, b"/user"),
            failure(ERR_NOT_EMPTY)
        );
        assert_eq!(write(&mut s, 0, b"/user", b"x"), denied);
        // The directory above stays listable and usable for other files.
        let (op, r) = call_as(
            &mut s,
            general,
            LIST,
            &[0, 0, 0, 0, b'/', b's', b'y', b's', b't', b'e', b'm'],
        );
        assert_eq!(
            (op, names(&r)),
            (LIST, vec![(KIND_DIR, 0, b"settings".to_vec())])
        );
        // The settings service reaches nothing outside its directories.
        assert_eq!(read_all(&mut s, settings, b"/readme.txt"), denied);
        assert_eq!(
            read_all(&mut s, settings, b"/system/settings/../../readme.txt"),
            denied
        );
        assert_eq!(
            call_as(
                &mut s,
                settings,
                RENAME,
                &rename_payload(conf, b"/out.conf")
            ),
            denied
        );
        assert_eq!(call_as(&mut s, settings, REMOVE, b"/a.conf"), denied);
        // And the file is unchanged after all of it.
        assert_eq!(
            read_all(&mut s, settings, conf),
            (READ, b"a = 2\n".to_vec())
        );
        assert_eq!(
            read_all(&mut s, general, b"/a.conf"),
            (READ, b"evil".to_vec())
        );
    }

    #[test]
    fn mkdir_write_read_remove() {
        let mut s = service();
        assert_eq!(call(&mut s, MKDIR, b"/docs"), (MKDIR, Vec::new()));
        assert_eq!(call(&mut s, MKDIR, b"/docs"), failure(ERR_EXISTS));
        assert_eq!(
            write(&mut s, 0, b"/docs/a.txt", b"hello"),
            (WRITE, Vec::new())
        );
        assert_eq!(
            write(&mut s, 5, b"/docs/a.txt", b" world"),
            (WRITE, Vec::new())
        );
        let (_, r) = call(&mut s, READ, &with_u64(0, b"/docs/a.txt"));
        assert_eq!(&r[8..], b"hello world");
        // Offset 0 truncates.
        write(&mut s, 0, b"/docs/a.txt", b"x");
        let (_, r) = call(&mut s, READ, &with_u64(0, b"/docs/a.txt"));
        assert_eq!((&r[..8], &r[8..]), (&1u64.to_le_bytes()[..], &b"x"[..]));
        assert_eq!(call(&mut s, REMOVE, b"/docs"), failure(ERR_NOT_EMPTY));
        assert_eq!(call(&mut s, REMOVE, b"/docs/a.txt"), (REMOVE, Vec::new()));
        assert_eq!(call(&mut s, REMOVE, b"/docs/"), (REMOVE, Vec::new()));
        assert_eq!(
            call(&mut s, READ, &with_u64(0, b"/docs/a.txt")),
            failure(ERR_NOT_FOUND)
        );
    }

    #[test]
    fn large_file_reads_in_parts() {
        let mut s = service();
        let data: Vec<u8> = (0..20_000u32).map(|i| i as u8).collect();
        for (i, part) in data.chunks(3000).enumerate() {
            assert_eq!(write(&mut s, (i * 3000) as u64, b"/big", part).0, WRITE);
        }
        let mut got = Vec::new();
        loop {
            let (op, r) = call(&mut s, READ, &with_u64(got.len() as u64, b"/big"));
            assert_eq!(op, READ);
            assert_eq!(
                u64::from_le_bytes(r[..8].try_into().unwrap()),
                data.len() as u64
            );
            if r.len() == 8 {
                break;
            }
            got.extend_from_slice(&r[8..]);
        }
        assert_eq!(got, data);
    }

    #[test]
    fn list_pages_by_start() {
        let mut s = service();
        for i in 0..200u32 {
            let name = alloc::format!("/file-with-a-longish-name-{i:03}");
            assert_eq!(write(&mut s, 0, name.as_bytes(), b"").0, WRITE);
        }
        let mut all = Vec::new();
        loop {
            let mut p = (all.len() as u32).to_le_bytes().to_vec();
            p.push(b'/');
            let (op, r) = call(&mut s, LIST, &p);
            assert_eq!(op, LIST);
            assert_eq!(u32::from_le_bytes(r[..4].try_into().unwrap()), 201);
            let page = names(&r);
            if page.is_empty() {
                break;
            }
            all.extend(page);
        }
        assert_eq!(all.len(), 201);
        assert!(all.windows(2).all(|w| w[0].2 < w[1].2));
    }

    #[test]
    fn bad_requests_fail_cleanly() {
        let mut s = service();
        assert_eq!(call(&mut s, LIST, b"/"), failure(ERR_MALFORMED));
        assert_eq!(call(&mut s, MKDIR, b"docs"), failure(ERR_MALFORMED));
        assert_eq!(call(&mut s, MKDIR, b"/"), failure(ERR_MALFORMED));
        assert_eq!(call(&mut s, MKDIR, b"/.."), failure(ERR_INVALID_NAME));
        assert_eq!(
            call(&mut s, READ, &with_u64(0, b"/")),
            failure(ERR_IS_A_DIRECTORY)
        );
        assert_eq!(write(&mut s, 0, b"/", b"x"), failure(ERR_MALFORMED));
        assert_eq!(write(&mut s, 3, b"/new", b"x"), failure(ERR_NOT_FOUND));
        assert_eq!(
            write(&mut s, 0, b"/readme.txt/x", b"x"),
            failure(ERR_NOT_A_DIRECTORY)
        );
        let mut short = 0u64.to_le_bytes().to_vec();
        short.extend_from_slice(&100u16.to_le_bytes());
        short.push(b'/');
        assert_eq!(call(&mut s, WRITE, &short), failure(ERR_MALFORMED));
        assert_eq!(call(&mut s, 99, b"/"), failure(ERR_MALFORMED));
    }

    /// With 16 KiB chunks, small appends (one commit each) fill most of the real 8 MiB pool:
    /// 128 KiB chunks stopped at about 3.7 MiB.
    #[test]
    fn small_appends_use_most_of_the_pool() {
        let mut s = Service::new(POOL_BLOCKS, [7; 32], 1).unwrap();
        let chunk = [0xaa; 3000];
        let mut n = 0u64;
        while write(&mut s, n * 3000, b"/fill", &chunk).0 == WRITE {
            n += 1;
        }
        assert!(n * 3000 > 5 << 20, "{n}");
    }

    #[test]
    fn full_pool_reports_no_space_and_keeps_working() {
        let mut s = service();
        let chunk = [0xaa; 3000];
        let mut code = 0;
        for i in 0..10_000u64 {
            let (op, r) = write(&mut s, i * 3000, b"/fill", &chunk);
            if op == FAILURE {
                code = u32::from_le_bytes(r[..4].try_into().unwrap());
                break;
            }
        }
        assert_eq!(code, ERR_NO_SPACE);
        // The failed request was dropped in memory: earlier files are intact.
        let (op, r) = call(&mut s, READ, &with_u64(0, b"/fill"));
        assert_eq!(op, READ);
        assert_eq!(&r[8..3008], &chunk[..]);
        assert_eq!(call(&mut s, REMOVE, b"/fill"), (REMOVE, Vec::new()));
        assert_eq!(write(&mut s, 0, b"/after", b"ok").0, WRITE);
    }

    fn disk(blocks: u64, at: &[(u64, usize, &[u8])]) -> MemDevice {
        let mut d = MemDevice::new(blocks);
        for &(block, offset, bytes) in at {
            let mut buf = vec![0u8; tfs::format::BLOCK_SIZE];
            buf[offset..offset + bytes.len()].copy_from_slice(bytes);
            d.write(block, &buf).unwrap();
        }
        d
    }

    #[test]
    fn classify_formats_only_blank_or_marked_disks() {
        assert_eq!(classify(&mut disk(1024, &[])), Ok(DiskKind::Blank));
        // Data between the probed ends is not looked at.
        assert_eq!(
            classify(&mut disk(1024, &[(512, 0, b"x")])),
            Ok(DiskKind::Blank)
        );
        assert_eq!(
            classify(&mut disk(1024, &[(0, 0, SCRATCH_MAGIC), (9, 0, b"old")])),
            Ok(DiskKind::Scratch)
        );
        // The marker counts only at the start of block 0.
        assert_eq!(
            classify(&mut disk(1024, &[(0, 1, SCRATCH_MAGIC)])),
            Ok(DiskKind::Other)
        );
        assert_eq!(
            classify(&mut disk(1024, &[(1, 0, SCRATCH_MAGIC)])),
            Ok(DiskKind::Other)
        );
        // MBR boot signature, GPT header (LBA 1 = block 0 byte 512), backup GPT at the end, an
        // ext4 superblock magic (byte 1080), an ISO 9660 descriptor at 32 KiB.
        for at in [
            (0, 510, &[0x55, 0xaa][..]),
            (0, 512, b"EFI PART"),
            (1023, 3584, b"EFI PART"),
            (0, 1080, &[0x53, 0xef]),
            (8, 1, b"CD001"),
            (255, 4095, b"z"),
            (768, 0, b"z"),
        ] {
            assert_eq!(
                classify(&mut disk(1024, &[at])),
                Ok(DiskKind::Other),
                "{at:?}"
            );
        }
        // Smaller than both probe ranges together.
        assert_eq!(classify(&mut disk(100, &[])), Ok(DiskKind::Blank));
        assert_eq!(
            classify(&mut disk(100, &[(99, 7, b"q")])),
            Ok(DiskKind::Other)
        );
    }

    #[test]
    fn pool_on_a_disk_persists_and_is_never_reformatted() {
        let mut d = disk(1024, &[]);
        {
            let mut s = Service::create(&mut d, [3; 32], 1).unwrap();
            assert_eq!(write(&mut s, 0, b"/a.txt", b"persist").0, WRITE);
        }
        assert_eq!(classify(&mut d), Ok(DiskKind::Tfs));
        let mut s = Service::mount(&mut d, 2).unwrap();
        let (op, r) = call(&mut s, READ, &with_u64(0, b"/a.txt"));
        assert_eq!((op, &r[8..]), (READ, &b"persist"[..]));
        drop(s);
        // A pool whose first label is gone is still recognised by the second.
        let mut wiped = disk(1024, &[]);
        let mut block = vec![0u8; tfs::format::BLOCK_SIZE];
        for b in 0..1024 {
            d.read(b, &mut block).unwrap();
            wiped.write(b, &block).unwrap();
        }
        wiped.write(0, &vec![0u8; tfs::format::BLOCK_SIZE]).unwrap();
        assert_eq!(classify(&mut wiped), Ok(DiskKind::Tfs));
        // Damaged beyond mounting: refused, not replaced.
        let mut broken = disk(1024, &[(0, 0, &LABEL_MAGIC)]);
        assert_eq!(classify(&mut broken), Ok(DiskKind::Tfs));
        assert!(Service::mount(&mut broken, 3).is_err());
    }

    #[test]
    fn block_requests_stay_on_the_disk_and_in_the_window() {
        use crate::blockproto::{ERR_MALFORMED, ERR_RANGE, WINDOW_BYTES, check};
        let window = (WINDOW_BYTES / 4096) as u32;
        assert_eq!(check(100, 0, 1, 0), Ok(()));
        assert_eq!(check(100, 99, 1, 0), Ok(()));
        assert_eq!(check(100, 100 - u64::from(window), window, 0), Ok(()));
        assert_eq!(check(100, 0, 1, (WINDOW_BYTES - 4096) as u32), Ok(()));
        assert_eq!(check(100, 100, 1, 0), Err(ERR_RANGE));
        assert_eq!(check(100, 99, 2, 0), Err(ERR_RANGE));
        assert_eq!(check(100, u64::MAX, 2, 0), Err(ERR_RANGE));
        assert_eq!(check(100, 0, window + 1, 0), Err(ERR_RANGE));
        assert_eq!(check(100, 0, 1, WINDOW_BYTES as u32), Err(ERR_RANGE));
        assert_eq!(
            check(100, 0, 2, (WINDOW_BYTES - 4096) as u32),
            Err(ERR_RANGE)
        );
        assert_eq!(check(u64::MAX, 0, u32::MAX, 0), Err(ERR_RANGE));
        assert_eq!(check(100, 0, 1, u32::MAX - 4095), Err(ERR_RANGE));
        assert_eq!(check(100, 0, 0, 0), Err(ERR_MALFORMED));
        assert_eq!(check(100, 0, 1, 512), Err(ERR_MALFORMED));
    }
}
