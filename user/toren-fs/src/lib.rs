// SPDX-License-Identifier: MIT OR Apache-2.0
//! `toren-fs`: the L3 client of the TFS file service's per-object access (ADR-0029 layer 3,
//! ADR-0037). An app never names a path: it holds a [`FileHandle`], a capability for one file
//! or folder that the powerbox handed it, and every call reaches only that object (or, for a
//! folder, what lies below it). [`Grantor`] is the powerbox's side: it turns a path the user
//! picked into a handle.
//!
//! Wire format: `user/tfs-protocol.rs` (protocol 3, version 3, ops 10-13 and 20-32). Needs no
//! heap unless the `alloc` feature is on ([`FileHandle::read_to_end`]).
#![no_std]
#![forbid(unsafe_code)]

#[cfg(feature = "alloc")]
extern crate alloc;

#[path = "../../tfs-protocol.rs"]
#[allow(dead_code)] // shared with the server
mod protocol;

use libtoren::wire::{HEADER_SIZE, MAX_MESSAGE};
use libtoren::{Deadline, Endpoint, Error, Handle, Message, OwnedHandle, clock_get};
use protocol::{
    COPY_BELOW, CREATE, FAILURE, GRANT, GRANT_OBJECT, KIND_DIR, KIND_FILE, KIND_LINK, LIST,
    LIST_AT, LIST_BELOW, MKDIR, MKDIR_BELOW, OPEN, READ_AT, REMOVE, REMOVE_BELOW, RENAME,
    RENAME_BELOW, REPLACE_BEGIN, REPLACE_CHUNK, REPLACE_COMMIT, REVOKE, REVOKE_APP, RIGHT_READ,
    RIGHT_WRITE, STAT, SYSTEM_ASK, SYSTEM_CHANGE, SYSTEM_CHANGES, SYSTEM_LOCK, SYSTEM_RESTORE,
    SYSTEM_SAVED, SYSTEM_UNDO, SYSTEM_USE, TRASH_BELOW, TRASH_LIST, TRASH_PURGE, TRASH_RESTORE,
    WRITE,
};

pub use protocol::MAX_REPLACE;

/// The longest a single call may take.
const CALL_TIMEOUT_NS: u64 = 10_000_000_000;
/// Fixed bytes of a `STAT` reply before the name.
const STAT_HEADER: usize = 18;
/// The longest name TFS stores.
pub const MAX_NAME: usize = 255;

/// Why a file operation failed (ADR-0037 section 7).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum FileError {
    /// The file or folder is gone, or a name below a folder does not exist.
    NotFound,
    /// A file or folder with that name exists already (`create`).
    Exists,
    /// The disk or the app's quota is full.
    NoSpace,
    /// The user removed this app's access.
    Revoked,
    /// This handle may not do that (read-only, or a protected place).
    Denied,
    /// The disk is encrypted and not unlocked yet.
    Locked,
    /// The user has not unlocked the system for changes ([`FileHandle::system`]).
    SystemLocked,
    /// Larger than [`MAX_REPLACE`] (`replace`).
    TooLarge,
    /// The service is busy with other saves; try again.
    Busy,
    /// A file where a folder is needed, or the other way round.
    WrongKind,
    /// A name that TFS does not allow.
    InvalidName,
    /// The folder has something in it (`remove`).
    NotEmpty,
    /// A folder cannot be moved into itself (`rename`).
    IntoItself,
    /// The file service did not answer, or answered something unexpected.
    Transport,
    /// Any other error code of the file service.
    Other(u32),
}

impl FileError {
    fn from_code(code: u32) -> Self {
        match code {
            protocol::ERR_NOT_FOUND => Self::NotFound,
            protocol::ERR_EXISTS => Self::Exists,
            protocol::ERR_NO_SPACE => Self::NoSpace,
            protocol::ERR_REVOKED => Self::Revoked,
            protocol::ERR_DENIED => Self::Denied,
            protocol::ERR_LOCKED => Self::Locked,
            protocol::ERR_SYSTEM_LOCKED => Self::SystemLocked,
            protocol::ERR_TOO_LARGE => Self::TooLarge,
            protocol::ERR_BUSY | protocol::ERR_GRANTS_FULL => Self::Busy,
            protocol::ERR_NOT_A_DIRECTORY
            | protocol::ERR_IS_A_DIRECTORY
            | protocol::ERR_IS_A_LINK => Self::WrongKind,
            protocol::ERR_INVALID_NAME => Self::InvalidName,
            protocol::ERR_NOT_EMPTY => Self::NotEmpty,
            protocol::ERR_INVALID_RENAME => Self::IntoItself,
            c => Self::Other(c),
        }
    }

    /// A short English description (the toolkit shows its own translated text).
    pub fn text(self) -> &'static str {
        match self {
            Self::Transport => "the file service does not answer",
            Self::Other(c) => protocol::error_text(c),
            Self::NotFound => protocol::error_text(protocol::ERR_NOT_FOUND),
            Self::Exists => protocol::error_text(protocol::ERR_EXISTS),
            Self::NoSpace => protocol::error_text(protocol::ERR_NO_SPACE),
            Self::Revoked => protocol::error_text(protocol::ERR_REVOKED),
            Self::Denied => protocol::error_text(protocol::ERR_DENIED),
            Self::Locked => protocol::error_text(protocol::ERR_LOCKED),
            Self::SystemLocked => protocol::error_text(protocol::ERR_SYSTEM_LOCKED),
            Self::TooLarge => protocol::error_text(protocol::ERR_TOO_LARGE),
            Self::Busy => protocol::error_text(protocol::ERR_BUSY),
            Self::WrongKind => "wrong kind of object",
            Self::InvalidName => protocol::error_text(protocol::ERR_INVALID_NAME),
            Self::NotEmpty => protocol::error_text(protocol::ERR_NOT_EMPTY),
            Self::IntoItself => protocol::error_text(protocol::ERR_INVALID_RENAME),
        }
    }
}

impl From<Error> for FileError {
    fn from(_: Error) -> Self {
        Self::Transport
    }
}

/// Whether the user lets system files be changed, and for how many seconds more.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum SystemLock {
    Locked,
    /// Asked for; the user has not answered.
    Waits(u32),
    Unlocked(u32),
}

/// What a name stands for.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Kind {
    File,
    Folder,
    /// A symbolic link, which Linux programs make. Only lists give one: it cannot be opened.
    Link,
}

impl Kind {
    fn from_byte(b: u8) -> Result<Self, FileError> {
        match b {
            KIND_FILE => Ok(Self::File),
            KIND_DIR => Ok(Self::Folder),
            KIND_LINK => Ok(Self::Link),
            _ => Err(FileError::Transport),
        }
    }

    fn byte(self) -> u8 {
        match self {
            Self::File => KIND_FILE,
            Self::Folder => KIND_DIR,
            Self::Link => KIND_LINK,
        }
    }
}

/// What a handle may do.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Access {
    Read,
    ReadWrite,
}

impl Access {
    fn byte(self) -> u8 {
        match self {
            Self::Read => RIGHT_READ,
            Self::ReadWrite => RIGHT_READ | RIGHT_WRITE,
        }
    }
}

/// [`FileHandle::stat`]'s answer.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Stat {
    pub kind: Kind,
    pub writable: bool,
    /// Bytes; 0 for a folder.
    pub size: u64,
    /// Last change of the contents, ns (TFS's clock).
    pub modified_ns: u64,
    name: [u8; MAX_NAME],
    name_len: u8,
}

impl Stat {
    /// The display name: the name it was picked, opened or created under. Data, never
    /// translated; may not be UTF-8.
    pub fn name(&self) -> &[u8] {
        &self.name[..self.name_len as usize]
    }
}

/// One entry of a folder ([`FileHandle::list`]).
#[derive(Clone, Copy, Debug)]
pub struct Entry<'a> {
    pub kind: Kind,
    pub size: u64,
    /// Last change, ns (TFS's clock). Only [`FileHandle::list_below`] gives it; else 0.
    pub modified_ns: u64,
    pub name: &'a [u8],
}

/// One entry of the user's trash can ([`FileHandle::list_trash`]).
#[derive(Clone, Copy, Debug)]
pub struct Trashed<'a> {
    /// Its number, used once.
    pub id: u64,
    pub kind: Kind,
    pub size: u64,
    /// When it was removed, ns (TFS's clock).
    pub removed_ns: u64,
    /// The path it had below the home; empty if that is lost.
    pub from: &'a [u8],
}

/// A capability for one file or folder. Dropping it closes the capability.
pub struct FileHandle(OwnedHandle);

impl FileHandle {
    /// Take a capability received by IPC (from the powerbox, through the compositor).
    pub fn from_received(handle: Handle) -> Self {
        Self(OwnedHandle::from_received(handle))
    }

    /// Take a capability that already has an owner.
    pub fn from_owned(handle: OwnedHandle) -> Self {
        Self(handle)
    }

    /// The capability, to pass it on.
    pub fn handle(&self) -> Handle {
        self.0.handle()
    }

    fn endpoint(&self) -> Endpoint {
        Endpoint(self.0.handle())
    }

    pub fn stat(&self) -> Result<Stat, FileError> {
        let mut buf = [0; MAX_MESSAGE];
        let reply = call(self.endpoint(), &mut buf, STAT, &[])?;
        let p = reply.payload(&buf);
        if p.len() < STAT_HEADER || p.len() > STAT_HEADER + MAX_NAME {
            return Err(FileError::Transport);
        }
        let mut name = [0; MAX_NAME];
        let name_len = p.len() - STAT_HEADER;
        name[..name_len].copy_from_slice(&p[STAT_HEADER..]);
        Ok(Stat {
            kind: Kind::from_byte(p[0])?,
            writable: p[1] & RIGHT_WRITE != 0,
            size: u64_at(p, 2)?,
            modified_ns: u64_at(p, 10)?,
            name,
            name_len: name_len as u8,
        })
    }

    /// Read from `offset` into `buf`. Returns the bytes read (0 at or after the end) and the
    /// file's size.
    pub fn read_at(&self, offset: u64, buf: &mut [u8]) -> Result<(usize, u64), FileError> {
        let mut done = 0;
        let mut size = 0;
        while done < buf.len() {
            let mut msg = [0; MAX_MESSAGE];
            let at = offset
                .checked_add(done as u64)
                .ok_or(FileError::Transport)?;
            let reply = call(self.endpoint(), &mut msg, READ_AT, &[&at.to_le_bytes()])?;
            let p = reply.payload(&msg);
            size = u64_at(p, 0)?;
            let data = &p[8..];
            let n = data.len().min(buf.len() - done);
            buf[done..done + n].copy_from_slice(&data[..n]);
            done += n;
            if data.is_empty() || at + data.len() as u64 >= size {
                break;
            }
        }
        Ok((done, size))
    }

    /// The whole file into `buf`, for a reader that does not trust whoever gave it the handle:
    /// everything ends at `until` (monotonic ns), however slowly the other side answers. Only a
    /// file, only through a read-only handle. [`FileError::TooLarge`] if it does not fit, and
    /// [`FileError::Transport`] if its size changes on the way.
    pub fn read_all(&self, buf: &mut [u8], until: u64) -> Result<usize, FileError> {
        let mut msg = [0; MAX_MESSAGE];
        let reply = call_until(self.endpoint(), &mut msg, STAT, &[], until)?;
        let p = reply.payload(&msg);
        let (kind, writable, size) = (
            *p.first().ok_or(FileError::Transport)?,
            p.get(1),
            u64_at(p, 2)?,
        );
        if Kind::from_byte(kind)? != Kind::File {
            return Err(FileError::WrongKind);
        }
        if writable.is_none_or(|rights| *rights != RIGHT_READ) {
            return Err(FileError::Denied);
        }
        let len = usize::try_from(size)
            .ok()
            .filter(|len| *len <= buf.len())
            .ok_or(FileError::TooLarge)?;
        let mut done = 0;
        while done < len {
            let at = (done as u64).to_le_bytes();
            let reply = call_until(self.endpoint(), &mut msg, READ_AT, &[&at], until)?;
            let p = reply.payload(&msg);
            let data = p.get(8..).ok_or(FileError::Transport)?;
            if u64_at(p, 0)? != size || data.is_empty() || data.len() > len - done {
                return Err(FileError::Transport);
            }
            buf[done..done + data.len()].copy_from_slice(data);
            done += data.len();
        }
        Ok(len)
    }

    /// The whole file.
    #[cfg(feature = "alloc")]
    pub fn read_to_end(&self) -> Result<alloc::vec::Vec<u8>, FileError> {
        let mut out = alloc::vec::Vec::new();
        let mut chunk = [0u8; 4096];
        loop {
            let (n, size) = self.read_at(out.len() as u64, &mut chunk)?;
            out.extend_from_slice(&chunk[..n]);
            if n == 0 || out.len() as u64 >= size {
                return Ok(out);
            }
        }
    }

    /// Replace the file's contents with `bytes` in one transaction (the save path): a crash
    /// leaves the old or the new contents. At most [`MAX_REPLACE`] bytes.
    pub fn replace(&self, bytes: &[u8]) -> Result<(), FileError> {
        if bytes.len() as u64 > MAX_REPLACE {
            return Err(FileError::TooLarge);
        }
        let mut buf = [0; MAX_MESSAGE];
        let ep = self.endpoint();
        call(
            ep,
            &mut buf,
            REPLACE_BEGIN,
            &[&(bytes.len() as u64).to_le_bytes()],
        )?;
        for chunk in bytes.chunks(MAX_MESSAGE - HEADER_SIZE) {
            call(ep, &mut buf, REPLACE_CHUNK, &[chunk])?;
        }
        call(ep, &mut buf, REPLACE_COMMIT, &[]).map(drop)
    }

    /// The folder's entries from `start`, sorted by name, to `f`; as many as fit in one reply.
    /// Returns the total number of entries and how many were given.
    pub fn list(&self, start: u32, f: impl FnMut(Entry<'_>)) -> Result<(u32, u32), FileError> {
        let mut buf = [0; MAX_MESSAGE];
        let reply = call(self.endpoint(), &mut buf, LIST_AT, &[&start.to_le_bytes()])?;
        entries(reply.payload(&buf), false, f)
    }

    /// A handle for `relative` (names separated by `/`, no `.` or `..`) below this folder,
    /// with at most this folder's access.
    pub fn open(&self, relative: &[u8], access: Access) -> Result<(FileHandle, Kind), FileError> {
        let mut buf = [0; MAX_MESSAGE];
        let reply = call(
            self.endpoint(),
            &mut buf,
            OPEN,
            &[&[access.byte()], relative],
        )?;
        let kind = Kind::from_byte(*reply.payload(&buf).first().ok_or(FileError::Transport)?)?;
        Ok((reply.handle.ok_or(FileError::Transport)?, kind))
    }

    /// Create an empty file or folder `name` in this folder and return a handle for it.
    pub fn create(&self, name: &[u8], kind: Kind, access: Access) -> Result<FileHandle, FileError> {
        let mut buf = [0; MAX_MESSAGE];
        let reply = call(
            self.endpoint(),
            &mut buf,
            CREATE,
            &[&[kind.byte(), access.byte()], name],
        )?;
        reply.handle.ok_or(FileError::Transport)
    }

    /// As [`FileHandle::list`], of the folder `relative` below this one (empty: this one), with
    /// each entry's time and without the folders that no grant reaches. This and the calls below
    /// are for a file manager's folder (ADR-0045): they open nothing, so they use up no handles
    /// and no grants, however much they are used.
    pub fn list_below(
        &self,
        relative: &[u8],
        start: u32,
        f: impl FnMut(Entry<'_>),
    ) -> Result<(u32, u32), FileError> {
        let mut buf = [0; MAX_MESSAGE];
        let reply = self.below(&mut buf, LIST_BELOW, &[&start.to_le_bytes(), relative])?;
        entries(reply.payload(&buf), true, f)
    }

    /// Make the folder `relative`.
    pub fn make_folder(&self, relative: &[u8]) -> Result<(), FileError> {
        self.below(&mut [0; MAX_MESSAGE], MKDIR_BELOW, &[relative])
            .map(drop)
    }

    /// Remove the file, link or empty folder `relative`.
    pub fn remove(&self, relative: &[u8]) -> Result<(), FileError> {
        self.below(&mut [0; MAX_MESSAGE], REMOVE_BELOW, &[relative])
            .map(drop)
    }

    /// Move or rename `from` to `to`, both below this folder, in one transaction. Never replaces
    /// anything: [`FileError::Exists`].
    pub fn rename(&self, from: &[u8], to: &[u8]) -> Result<(), FileError> {
        let len = u16::try_from(from.len()).map_err(|_| FileError::InvalidName)?;
        self.below(
            &mut [0; MAX_MESSAGE],
            RENAME_BELOW,
            &[&len.to_le_bytes(), from, to],
        )
        .map(drop)
    }

    /// Copy the next part of the file `from` to `to`, both below this folder. Start at `offset` 0,
    /// which makes `to`; go on with the offset it returns until that reaches the size, returned
    /// second. A copy that is given up leaves the part that was made: remove it.
    pub fn copy(&self, from: &[u8], to: &[u8], offset: u64) -> Result<(u64, u64), FileError> {
        let len = u16::try_from(from.len()).map_err(|_| FileError::InvalidName)?;
        let mut buf = [0; MAX_MESSAGE];
        let parts: [&[u8]; 4] = [&offset.to_le_bytes(), &len.to_le_bytes(), from, to];
        let reply = self.below(&mut buf, COPY_BELOW, &parts)?;
        let p = reply.payload(&buf);
        Ok((u64_at(p, 0)?, u64_at(p, 8)?))
    }

    /// Move the file, link or folder `relative`, with everything in it, to the user's trash can.
    /// This and the calls below work on the home folder alone (ADR-0045 section 9).
    pub fn trash(&self, relative: &[u8]) -> Result<(), FileError> {
        self.below(&mut [0; MAX_MESSAGE], TRASH_BELOW, &[relative])
            .map(drop)
    }

    /// The entries of the trash can from number `start` in the list, as [`FileHandle::list`]: how
    /// many there are in all, and how many this call gave.
    pub fn list_trash(
        &self,
        start: u32,
        f: impl FnMut(Trashed<'_>),
    ) -> Result<(u32, u32), FileError> {
        let mut buf = [0; MAX_MESSAGE];
        let reply = self.below(&mut buf, TRASH_LIST, &[&start.to_le_bytes()])?;
        trashed(reply.payload(&buf), f)
    }

    /// Take the entry `id` out of the trash can, to the path `to`. Never replaces anything.
    pub fn restore(&self, id: u64, to: &[u8]) -> Result<(), FileError> {
        let parts: [&[u8]; 2] = [&id.to_le_bytes(), to];
        self.below(&mut [0; MAX_MESSAGE], TRASH_RESTORE, &parts)
            .map(drop)
    }

    /// Remove some of the entry `id` for good. True when all of it is gone; else call again.
    pub fn purge(&self, id: u64) -> Result<bool, FileError> {
        let mut buf = [0; MAX_MESSAGE];
        let reply = self.below(&mut buf, TRASH_PURGE, &[&id.to_le_bytes()])?;
        match reply.payload(&buf) {
            [done] => Ok(*done != 0),
            _ => Err(FileError::Transport),
        }
    }

    /// Whether the user has unlocked the system for changes through this handle (ADR-0064). With
    /// `ask`, ask for it first: the user answers behind Ctrl+Alt+Del. This and the calls below work
    /// on the home folder alone.
    pub fn system(&self, ask: bool) -> Result<SystemLock, FileError> {
        let mut buf = [0; MAX_MESSAGE];
        let reply = self.below(&mut buf, SYSTEM_ASK, &[&[u8::from(ask)]])?;
        let (&[state], rest) = reply
            .payload(&buf)
            .split_first_chunk()
            .ok_or(FileError::Transport)?;
        let seconds = u32::from_le_bytes(rest.try_into().map_err(|_| FileError::Transport)?);
        match state {
            protocol::SYSTEM_LOCKED => Ok(SystemLock::Locked),
            protocol::SYSTEM_WAITS => Ok(SystemLock::Waits(seconds)),
            protocol::SYSTEM_UNLOCKED => Ok(SystemLock::Unlocked(seconds)),
            _ => Err(FileError::Transport),
        }
    }

    /// Lock the system again, or take the question back.
    pub fn lock_system(&self) -> Result<(), FileError> {
        self.below(&mut [0; MAX_MESSAGE], SYSTEM_LOCK, &[])
            .map(drop)
    }

    /// Give `f` the name of each file in `/system/assets` that the user has changed, and whether
    /// the user's file is used. The original is when an update brought another one.
    pub fn system_changes(&self, mut f: impl FnMut(&[u8], bool)) -> Result<(), FileError> {
        let mut buf = [0; MAX_MESSAGE];
        let reply = self.below(&mut buf, SYSTEM_CHANGES, &[])?;
        let mut rest = reply.payload(&buf);
        while let Some((&[state, len], after)) = rest.split_first_chunk() {
            let (name, after) = after
                .split_at_checked(len.into())
                .ok_or(FileError::Transport)?;
            f(name, state == protocol::CHANGE_USED);
            rest = after;
        }
        Ok(())
    }

    /// Use a copy of the file `from` below this folder instead of `name` in `/system/assets`. The
    /// original stays.
    pub fn change_system(&self, name: &[u8], from: &[u8]) -> Result<(), FileError> {
        let len = u8::try_from(name.len()).map_err(|_| FileError::InvalidName)?;
        self.below(&mut [0; MAX_MESSAGE], SYSTEM_CHANGE, &[&[len], name, from])
            .map(drop)
    }

    /// The original of `name` in `/system/assets` again.
    pub fn restore_system(&self, name: &[u8]) -> Result<(), FileError> {
        self.below(&mut [0; MAX_MESSAGE], SYSTEM_RESTORE, &[name])
            .map(drop)
    }

    /// Give `f` the number and time (ns) of each saved state of the changes, the oldest first. True if
    /// no change is used now, because the desktop did not start with them.
    pub fn system_saved(&self, mut f: impl FnMut(u64, u64)) -> Result<bool, FileError> {
        let mut buf = [0; MAX_MESSAGE];
        let reply = self.below(&mut buf, SYSTEM_SAVED, &[])?;
        let (&[skipped], rest) = reply
            .payload(&buf)
            .split_first_chunk()
            .ok_or(FileError::Transport)?;
        for state in rest.as_chunks::<16>().0 {
            let state = u128::from_le_bytes(*state);
            f(state as u64, (state >> 64) as u64);
        }
        Ok(skipped != 0)
    }

    /// Go back to the saved state `id`, or with 0 to the original of every file.
    pub fn undo_system(&self, id: u64) -> Result<(), FileError> {
        self.below(&mut [0; MAX_MESSAGE], SYSTEM_UNDO, &[&id.to_le_bytes()])
            .map(drop)
    }

    /// Use changes again that the system had left out.
    pub fn use_system(&self) -> Result<(), FileError> {
        self.below(&mut [0; MAX_MESSAGE], SYSTEM_USE, &[]).map(drop)
    }

    /// [`call`] with paths, which may be longer than a message.
    fn below(
        &self,
        buf: &mut [u8; MAX_MESSAGE],
        op: u32,
        parts: &[&[u8]],
    ) -> Result<Reply, FileError> {
        if parts.iter().map(|p| p.len()).sum::<usize>() > MAX_MESSAGE - HEADER_SIZE {
            return Err(FileError::InvalidName);
        }
        call(self.endpoint(), buf, op, parts)
    }
}

/// Read the file at `path` (absolute) through the path endpoint `tfs` into `buf`, whole: the
/// number of bytes, or [`FileError::TooLarge`] if the file holds more than `buf`. For a
/// program the user started on a file by name, such as the script runner (ADR-0040), never
/// for an app. Needs no heap.
pub fn read_path(tfs: Endpoint, path: &[u8], buf: &mut [u8]) -> Result<usize, FileError> {
    let mut len = 0;
    loop {
        let mut message = [0; MAX_MESSAGE];
        let offset = len as u64;
        let reply = call(
            tfs,
            &mut message,
            protocol::READ,
            &[&offset.to_le_bytes(), path],
        )?;
        let p = reply.payload(&message);
        let size = u64_at(p, 0)?;
        if size > buf.len() as u64 {
            return Err(FileError::TooLarge);
        }
        let bytes = &p[8..];
        let end = len + bytes.len();
        buf.get_mut(len..end)
            .ok_or(FileError::TooLarge)?
            .copy_from_slice(bytes);
        len = end;
        if len as u64 >= size || bytes.is_empty() {
            return Ok(len);
        }
    }
}

/// The powerbox's side: the unbadged `tfs-powerbox` capability.
pub struct Grantor(pub Endpoint);

/// A new grant ([`Grantor::grant`], [`Grantor::grant_object`]).
pub struct Granted {
    pub handle: FileHandle,
    pub kind: Kind,
    /// The server's name for the grant, for [`Grantor::revoke`].
    pub id: u64,
    /// The object's TFS number (never reused) and the folder it is in: what
    /// [`Grantor::grant_object`] takes to grant it again in a later session.
    pub object: u64,
    pub parent: u64,
    name: [u8; MAX_NAME],
    name_len: u8,
}

impl Granted {
    /// The object's name now (`/` for the root). Data, never translated; may not be UTF-8.
    pub fn name(&self) -> &[u8] {
        &self.name[..self.name_len as usize]
    }
}

impl Grantor {
    /// Grant `app` access to the file or folder at `path` (absolute), as the user picked it.
    pub fn grant(&self, path: &[u8], access: Access, app: u64) -> Result<Granted, FileError> {
        let mut buf = [0; MAX_MESSAGE];
        let reply = call(
            self.0,
            &mut buf,
            GRANT,
            &[&[access.byte()], &app.to_le_bytes(), path],
        )?;
        granted(reply, &buf)
    }

    /// Grant `app` the object an earlier grant named (`object` in `parent`) again, under the
    /// name it has now. [`FileError::NotFound`] once it was removed or moved to another folder.
    pub fn grant_object(
        &self,
        object: u64,
        parent: u64,
        access: Access,
        app: u64,
    ) -> Result<Granted, FileError> {
        let mut buf = [0; MAX_MESSAGE];
        let reply = call(
            self.0,
            &mut buf,
            GRANT_OBJECT,
            &[
                &[access.byte()],
                &app.to_le_bytes(),
                &object.to_le_bytes(),
                &parent.to_le_bytes(),
            ],
        )?;
        granted(reply, &buf)
    }

    /// The file at `path` (absolute), whole: for the powerbox's own records in its private
    /// directory, never for an app.
    #[cfg(feature = "alloc")]
    pub fn read_file(&self, path: &[u8]) -> Result<alloc::vec::Vec<u8>, FileError> {
        let mut data = alloc::vec::Vec::new();
        loop {
            let mut buf = [0; MAX_MESSAGE];
            let offset = data.len() as u64;
            let reply = call(
                self.0,
                &mut buf,
                protocol::READ,
                &[&offset.to_le_bytes(), path],
            )?;
            let p = reply.payload(&buf);
            let size = u64_at(p, 0)?;
            let bytes = &p[8..];
            data.try_reserve(bytes.len())
                .map_err(|_| FileError::TooLarge)?;
            data.extend_from_slice(bytes);
            if data.len() as u64 >= size || bytes.is_empty() {
                return Ok(data);
            }
        }
    }

    /// Replace the file at `path` with `data` atomically: write `temporary` (created or
    /// truncated), then rename it over `path` in one transaction.
    pub fn write_file(&self, path: &[u8], temporary: &[u8], data: &[u8]) -> Result<(), FileError> {
        let room = MAX_MESSAGE - HEADER_SIZE - 10 - temporary.len();
        let len = u16::try_from(temporary.len()).map_err(|_| FileError::InvalidName)?;
        let mut offset = 0;
        loop {
            let end = (offset + room).min(data.len());
            let mut buf = [0; MAX_MESSAGE];
            call(
                self.0,
                &mut buf,
                WRITE,
                &[
                    &(offset as u64).to_le_bytes(),
                    &len.to_le_bytes(),
                    temporary,
                    &data[offset..end],
                ],
            )?;
            offset = end;
            if offset == data.len() {
                break;
            }
        }
        let from = u16::try_from(temporary.len()).map_err(|_| FileError::InvalidName)?;
        let mut buf = [0; MAX_MESSAGE];
        call(
            self.0,
            &mut buf,
            RENAME,
            &[&from.to_le_bytes(), temporary, path],
        )
        .map(drop)
    }

    /// Make the folder at `path`; one that exists already is fine.
    pub fn make_folder(&self, path: &[u8]) -> Result<(), FileError> {
        let mut buf = [0; MAX_MESSAGE];
        match call(self.0, &mut buf, MKDIR, &[path]) {
            Ok(_) | Err(FileError::Exists) => Ok(()),
            Err(e) => Err(e),
        }
    }

    /// Remove the file (or empty folder) at `path`.
    pub fn remove(&self, path: &[u8]) -> Result<(), FileError> {
        let mut buf = [0; MAX_MESSAGE];
        call(self.0, &mut buf, REMOVE, &[path]).map(drop)
    }

    /// The entries of the folder at `path` (absolute) from `start`, as [`FileHandle::list`]:
    /// for the powerbox's own dialog, never for an app.
    pub fn list(
        &self,
        path: &[u8],
        start: u32,
        f: impl FnMut(Entry<'_>),
    ) -> Result<(u32, u32), FileError> {
        let mut buf = [0; MAX_MESSAGE];
        let reply = call(self.0, &mut buf, LIST, &[&start.to_le_bytes(), path])?;
        entries(reply.payload(&buf), false, f)
    }

    /// Remove one grant, and every grant opened or created through it (a
    /// folder's files): their handles fail with [`FileError::Revoked`] from
    /// now on.
    pub fn revoke(&self, id: u64) -> Result<(), FileError> {
        let mut buf = [0; MAX_MESSAGE];
        call(self.0, &mut buf, REVOKE, &[&id.to_le_bytes()]).map(drop)
    }

    /// Remove every grant of `app` (it exited, or the user chose "Remove all"). Returns how
    /// many there were.
    pub fn revoke_app(&self, app: u64) -> Result<u32, FileError> {
        let mut buf = [0; MAX_MESSAGE];
        let reply = call(self.0, &mut buf, REVOKE_APP, &[&app.to_le_bytes()])?;
        let p = reply.payload(&buf);
        p.get(..4)
            .map(|b| u32::from_le_bytes([b[0], b[1], b[2], b[3]]))
            .ok_or(FileError::Transport)
    }
}

/// A `GRANT` or `GRANT_OBJECT` reply: badge, kind, object, parent, name, and the capability.
fn granted(reply: Reply, buf: &[u8; MAX_MESSAGE]) -> Result<Granted, FileError> {
    let p = reply.payload(buf);
    let id = u64_at(p, 0)?;
    let kind = Kind::from_byte(*p.get(8).ok_or(FileError::Transport)?)?;
    let object = u64_at(p, 9)?;
    let parent = u64_at(p, 17)?;
    let given = p.get(25..).ok_or(FileError::Transport)?;
    if given.is_empty() || given.len() > MAX_NAME {
        return Err(FileError::Transport);
    }
    let mut name = [0; MAX_NAME];
    name[..given.len()].copy_from_slice(given);
    Ok(Granted {
        handle: reply.handle.ok_or(FileError::Transport)?,
        kind,
        id,
        object,
        parent,
        name,
        name_len: given.len() as u8,
    })
}

/// A `LIST`, `LIST_AT` or (with the time of each entry) `LIST_BELOW` reply: `u32 total`, then
/// entries.
fn entries(p: &[u8], timed: bool, mut f: impl FnMut(Entry<'_>)) -> Result<(u32, u32), FileError> {
    let total = p
        .get(..4)
        .map(|b| u32::from_le_bytes([b[0], b[1], b[2], b[3]]))
        .ok_or(FileError::Transport)?;
    let header = if timed {
        protocol::TIMED_ENTRY_HEADER
    } else {
        protocol::ENTRY_HEADER
    };
    let mut at = 4;
    let mut given = 0;
    while at < p.len() {
        let len = *p.get(at + 1).ok_or(FileError::Transport)? as usize;
        let end = at + header + len;
        let name = p.get(at + header..end).ok_or(FileError::Transport)?;
        f(Entry {
            kind: Kind::from_byte(p[at])?,
            size: u64_at(p, at + 2)?,
            modified_ns: if timed { u64_at(p, at + 10)? } else { 0 },
            name,
        });
        given += 1;
        at = end;
    }
    Ok((total, given))
}

/// The payload of a `TRASH_LIST` reply.
fn trashed(p: &[u8], mut f: impl FnMut(Trashed<'_>)) -> Result<(u32, u32), FileError> {
    let (total, mut rest) = p.split_first_chunk().ok_or(FileError::Transport)?;
    let mut given = 0;
    while !rest.is_empty() {
        let (head, after) = rest
            .split_at_checked(protocol::TRASH_ENTRY_HEADER)
            .ok_or(FileError::Transport)?;
        let len = u16::from_le_bytes([head[25], head[26]]) as usize;
        let (from, after) = after.split_at_checked(len).ok_or(FileError::Transport)?;
        f(Trashed {
            id: u64_at(head, 0)?,
            kind: Kind::from_byte(head[8])?,
            size: u64_at(head, 9)?,
            removed_ns: u64_at(head, 17)?,
            from,
        });
        given += 1;
        rest = after;
    }
    Ok((u32::from_le_bytes(*total), given))
}

fn u64_at(b: &[u8], at: usize) -> Result<u64, FileError> {
    b.get(at..at + 8)
        .and_then(|b| b.try_into().ok())
        .map(u64::from_le_bytes)
        .ok_or(FileError::Transport)
}

/// A successful reply: where its payload is in the buffer, and the capability it carried.
struct Reply {
    len: usize,
    handle: Option<FileHandle>,
}

impl Reply {
    fn payload<'b>(&self, buf: &'b [u8; MAX_MESSAGE]) -> &'b [u8] {
        &buf[HEADER_SIZE..HEADER_SIZE + self.len]
    }
}

/// Send `op` with `parts` as its payload. At most one capability may come back.
fn call(
    ep: Endpoint,
    buf: &mut [u8; MAX_MESSAGE],
    op: u32,
    parts: &[&[u8]],
) -> Result<Reply, FileError> {
    call_until(
        ep,
        buf,
        op,
        parts,
        clock_get()?.saturating_add(CALL_TIMEOUT_NS),
    )
}

fn call_until(
    ep: Endpoint,
    buf: &mut [u8; MAX_MESSAGE],
    op: u32,
    parts: &[&[u8]],
    until: u64,
) -> Result<Reply, FileError> {
    let len: usize = parts.iter().map(|p| p.len()).sum();
    let size = protocol::encode(buf, op, len).map_err(|_| FileError::InvalidName)?;
    let mut at = HEADER_SIZE;
    for p in parts {
        buf[at..at + p.len()].copy_from_slice(p);
        at += p.len();
    }
    let deadline = until.min(u64::MAX - 1);
    let (handle, reply_len) = {
        let mut message = Message::new(buf)?;
        message.set_len(size)?;
        ep.call(&mut message, Deadline::At(deadline))?;
        // Owned at once, so an unexpected extra capability is closed too.
        let mut handles = message.caps().map(OwnedHandle::from_received);
        let handle = handles.next();
        if handles.next().is_some() {
            return Err(FileError::Transport);
        }
        (handle, message.bytes().len())
    };
    let packet = protocol::decode(&buf[..reply_len]).map_err(|_| FileError::Transport)?;
    let payload_len = packet.payload.len();
    match packet.op {
        FAILURE => {
            let p = packet.payload.get(..4).ok_or(FileError::Transport)?;
            Err(FileError::from_code(u32::from_le_bytes([
                p[0], p[1], p[2], p[3],
            ])))
        }
        o if o == op => Ok(Reply {
            len: payload_len,
            handle: handle.map(FileHandle),
        }),
        _ => Err(FileError::Transport),
    }
}
