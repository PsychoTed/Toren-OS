// SPDX-License-Identifier: MIT OR Apache-2.0
//! The program's files: a folder of Toren's file service, through the tree ops of
//! `../../tfs-protocol.rs`.
//!
//! The service knows nothing of open files, positions and locks. They are kept here, as this is the
//! only program that uses them.

use crate::protocol::{
    APPEND, ERR_DENIED, ERR_EXISTS, ERR_GRANTS_FULL, ERR_INVALID_NAME, ERR_INVALID_RENAME,
    ERR_IS_A_DIRECTORY, ERR_NO_SPACE, ERR_NOT_A_DIRECTORY, ERR_NOT_EMPTY, ERR_NOT_FOUND, FAILURE,
    KIND_DIR, KIND_FILE, KIND_LINK, KIND_SOCKET, META_SIZE, NO_PERMISSIONS, RIGHT_READ,
    RIGHT_WRITE, SHARED_BYTES, TREE_ADD_NAME, TREE_CLOSE_DOOR, TREE_CREATE, TREE_CREATE_LINK,
    TREE_DOOR_FILE, TREE_HOLD, TREE_LIST, TREE_LOOKUP, TREE_MODIFIED, TREE_PERMISSIONS, TREE_READ,
    TREE_READ_LINK, TREE_RELEASE, TREE_REMOVE, TREE_RENAME, TREE_SIZE, TREE_SPACE, TREE_STAT,
    TREE_SYNC, TREE_WRITE,
};
use alloc::collections::BTreeMap;
use alloc::vec::Vec;
use libtoren::wire::{HEADER_SIZE, MAX_MESSAGE};
use toren_linux::ram::OpenFiles;
use toren_linux::shared::HasOpenFiles;
use toren_linux::{
    Entry, Files, HostError, Kind, Lock, LockOwner, Metadata, Node, OpenFile, OpenState, Opened,
};

/// The most that a request or a reply holds.
const PAYLOAD: usize = MAX_MESSAGE - HEADER_SIZE;
/// Reads from this size go through shared memory. Smaller ones cost less as messages.
const SHARED_FROM: usize = 4 * PAYLOAD;
/// File contents in one request, after the node and the offset.
const PIECE: usize = PAYLOAD - 16;
/// For files that came from somewhere without permissions, such as another program of Toren. They
/// may be run: that is up to the user, and a program can do nothing that this one cannot.
const NEVER_SET: u16 = 0o755;
/// This program, among the owners of locks.
const SELF: u32 = 1;

/// How requests reach the service.
pub trait Service {
    /// Send `op` with the payload in `message[..len]`, and get the reply's op and payload.
    fn call(
        &mut self,
        op: u32,
        message: &mut [u8; PAYLOAD],
        len: usize,
    ) -> Result<(u32, usize), HostError>;

    /// Read from `offset` to `buf`, at most [`SHARED_BYTES`], through shared memory. Fewer only at the
    /// end of the file. `None`: it did not work out, and messages have to do.
    fn read_shared(&mut self, _file: Node, _offset: u64, _buf: &mut [u8]) -> Option<usize> {
        None
    }
}

pub struct Disk<S> {
    service: S,
    message: [u8; PAYLOAD],
    root: Node,
    /// How often each node is held here. The service only knows that it is.
    held: BTreeMap<Node, u32>,
    opens: OpenFiles,
}

fn host_error(code: u32) -> HostError {
    match code {
        ERR_NOT_FOUND => HostError::NotFound,
        ERR_DENIED => HostError::Denied,
        ERR_EXISTS => HostError::Exists,
        ERR_NOT_A_DIRECTORY => HostError::NotFolder,
        ERR_IS_A_DIRECTORY => HostError::IsFolder,
        ERR_NOT_EMPTY => HostError::NotEmpty,
        ERR_NO_SPACE => HostError::NoSpace,
        ERR_INVALID_NAME | ERR_INVALID_RENAME => HostError::BadName,
        ERR_GRANTS_FULL => HostError::NoMemory,
        _ => HostError::Io,
    }
}

fn kind(byte: u8) -> Result<Kind, HostError> {
    match byte {
        KIND_FILE => Ok(Kind::File),
        KIND_DIR => Ok(Kind::Folder),
        KIND_LINK => Ok(Kind::Link),
        KIND_SOCKET => Ok(Kind::Socket),
        _ => Err(HostError::Io),
    }
}

/// Numbers and text from the front of a reply.
struct Fields<'a>(&'a [u8]);

impl<'a> Fields<'a> {
    fn bytes(&mut self, len: usize) -> Result<&'a [u8], HostError> {
        let (first, rest) = self.0.split_at_checked(len).ok_or(HostError::Io)?;
        self.0 = rest;
        Ok(first)
    }

    fn take<const N: usize>(&mut self) -> Result<[u8; N], HostError> {
        let first = self.bytes(N)?.first_chunk().copied();
        first.ok_or(HostError::Io)
    }

    fn u64(&mut self) -> Result<u64, HostError> {
        self.take().map(u64::from_le_bytes)
    }
}

fn metadata(reply: &[u8]) -> Result<(Node, Metadata), HostError> {
    if reply.len() != META_SIZE {
        return Err(HostError::Io);
    }
    let mut fields = Fields(reply);
    let (node, size, modified) = (fields.u64()?, fields.u64()?, fields.u64()?);
    let links = u32::from_le_bytes(fields.take()?);
    let permissions = u16::from_le_bytes(fields.take()?);
    let [kind_byte, _] = fields.take()?;
    let kind = kind(kind_byte)?;
    Ok((
        node,
        Metadata {
            kind,
            size: if kind == Kind::Folder { 0 } else { size },
            permissions: match (kind, permissions) {
                (Kind::Link, _) => 0o777,
                (_, NO_PERMISSIONS) => NEVER_SET,
                (_, permissions) => permissions & 0o7777,
            },
            // A folder is also in itself, as `.`.
            links: match (kind, links) {
                (Kind::Folder, 1..) => 2,
                (_, links) => links,
            },
            modified,
        },
    ))
}

impl<S: Service> Disk<S> {
    /// `root` came with the capability.
    pub fn new(service: S, root: Node) -> Disk<S> {
        Disk {
            service,
            message: [0; PAYLOAD],
            root,
            held: BTreeMap::new(),
            opens: OpenFiles::default(),
        }
    }

    /// Go on with another capability for the same folder.
    pub fn set_service(&mut self, service: S) {
        self.service = service;
    }

    #[allow(dead_code)] // tfs-server's tests, which share this file, know their service
    pub fn service(&self) -> &S {
        &self.service
    }

    /// From now on `door` leads to `file`, which is held here, for no more than this. For neither: not any more.
    pub fn set_door_file(
        &mut self,
        door: u64,
        file: Node,
        read: bool,
        write: bool,
    ) -> Result<(), HostError> {
        let rights = if read { RIGHT_READ } else { 0 } | if write { RIGHT_WRITE } else { 0 };
        let parts: [&[u8]; 3] = [&door.to_le_bytes(), &file.to_le_bytes(), &[rights]];
        self.change(TREE_DOOR_FILE, &parts)
    }

    /// Whoever is behind it has no files from now on.
    pub fn close_door(&mut self, door: u64) -> Result<(), HostError> {
        self.change(TREE_CLOSE_DOOR, &[&door.to_le_bytes()])
    }

    /// Send the parts in one request, and get the reply's payload.
    fn call(&mut self, op: u32, parts: &[&[u8]]) -> Result<&[u8], HostError> {
        let mut len = 0;
        for part in parts {
            let end = len + part.len();
            // Only names and targets can be too long.
            let room = self.message.get_mut(len..end).ok_or(HostError::BadName)?;
            room.copy_from_slice(part);
            len = end;
        }
        let (answer, len) = self.service.call(op, &mut self.message, len)?;
        let reply = self.message.get(..len).ok_or(HostError::Io)?;
        if answer == op {
            return Ok(reply);
        }
        match (answer, reply.first_chunk()) {
            (FAILURE, Some(code)) => Err(host_error(u32::from_le_bytes(*code))),
            _ => Err(HostError::Io),
        }
    }

    fn change(&mut self, op: u32, parts: &[&[u8]]) -> Result<(), HostError> {
        self.call(op, parts).map(drop)
    }

    /// Write at `offset`, or with [`APPEND`] at the end. Returns how much, and where that ends.
    fn write_at(
        &mut self,
        file: Node,
        offset: u64,
        data: &[u8],
    ) -> Result<(usize, u64), HostError> {
        let mut done = 0;
        let mut end = offset;
        for piece in data.chunks(PIECE) {
            let at = if offset == APPEND { APPEND } else { end };
            let parts: [&[u8]; 3] = [&file.to_le_bytes(), &at.to_le_bytes(), piece];
            let reply = self.call(TREE_WRITE, &parts);
            end = match reply.and_then(|r| Fields(r).u64()) {
                Ok(end) => end,
                // The program tries again with the rest, and gets the error then.
                Err(_) if done > 0 => break,
                Err(e) => return Err(e),
            };
            done += piece.len();
        }
        Ok((done, end))
    }
}

/// A name with its length in front.
fn counted(name: &[u8]) -> Result<[u8; 1], HostError> {
    let len = u8::try_from(name.len()).map_err(|_| HostError::BadName)?;
    Ok([len])
}

impl<S: Service> HasOpenFiles for Disk<S> {
    fn open_files(&mut self) -> &mut OpenFiles {
        &mut self.opens
    }
}

impl<S: Service> Files for Disk<S> {
    fn root(&mut self) -> Node {
        self.root
    }

    fn lookup(&mut self, folder: Node, name: &[u8]) -> Result<(Node, Metadata), HostError> {
        let reply = self.call(TREE_LOOKUP, &[&folder.to_le_bytes(), name])?;
        metadata(reply)
    }

    fn metadata(&mut self, node: Node) -> Result<Metadata, HostError> {
        let reply = self.call(TREE_STAT, &[&node.to_le_bytes()])?;
        Ok(metadata(reply)?.1)
    }

    fn list(&mut self, folder: Node) -> Result<Vec<Entry>, HostError> {
        let mut entries = Vec::new();
        loop {
            let start = u32::try_from(entries.len()).map_err(|_| HostError::NoMemory)?;
            let reply = self.call(TREE_LIST, &[&folder.to_le_bytes(), &start.to_le_bytes()])?;
            let mut fields = Fields(reply);
            let total = u32::from_le_bytes(fields.take()?);
            let before = entries.len();
            while !fields.0.is_empty() {
                let node = fields.u64()?;
                let [kind_byte, len] = fields.take()?;
                entries.push(Entry {
                    node,
                    kind: kind(kind_byte)?,
                    name: fields.bytes(len.into())?.into(),
                });
            }
            if entries.len() >= total as usize || entries.len() == before {
                return Ok(entries);
            }
        }
    }

    fn read_file(&mut self, file: Node, offset: u64, buf: &mut [u8]) -> Result<usize, HostError> {
        let mut done = 0;
        while done < buf.len() {
            let Some(at) = offset.checked_add(done as u64) else {
                break;
            };
            let rest = &mut buf[done..];
            if rest.len() >= SHARED_FROM {
                let len = rest.len().min(SHARED_BYTES);
                if let Some(n) = self.service.read_shared(file, at, &mut rest[..len]) {
                    done += n;
                    if n < len {
                        break;
                    }
                    continue;
                }
            }
            let len = rest.len().min(PAYLOAD);
            let piece = &mut rest[..len];
            let len = len as u32;
            let parts: [&[u8]; 3] = [&file.to_le_bytes(), &at.to_le_bytes(), &len.to_le_bytes()];
            let reply = match self.call(TREE_READ, &parts) {
                Ok(reply) => reply,
                Err(_) if done > 0 => break,
                Err(e) => return Err(e),
            };
            let room = piece.get_mut(..reply.len()).ok_or(HostError::Io)?;
            room.copy_from_slice(reply);
            done += reply.len();
            if reply.len() < len as usize {
                break;
            }
        }
        Ok(done)
    }

    fn write_file(&mut self, file: Node, offset: u64, data: &[u8]) -> Result<usize, HostError> {
        if offset == APPEND {
            return Err(HostError::TooLarge);
        }
        Ok(self.write_at(file, offset, data)?.0)
    }

    fn set_size(&mut self, file: Node, size: u64) -> Result<(), HostError> {
        self.change(TREE_SIZE, &[&file.to_le_bytes(), &size.to_le_bytes()])
    }

    fn read_link(&mut self, link: Node) -> Result<Vec<u8>, HostError> {
        Ok(self.call(TREE_READ_LINK, &[&link.to_le_bytes()])?.into())
    }

    fn create(
        &mut self,
        folder: Node,
        name: &[u8],
        kind: Kind,
        permissions: u16,
    ) -> Result<Node, HostError> {
        let kind = match kind {
            Kind::File => KIND_FILE,
            Kind::Folder => KIND_DIR,
            Kind::Socket => KIND_SOCKET,
            Kind::Link => return Err(HostError::NotSupported),
        };
        let folder = folder.to_le_bytes();
        let permissions = permissions.to_le_bytes();
        let reply = self.call(TREE_CREATE, &[&folder, &[kind], &permissions, name])?;
        Ok(metadata(reply)?.0)
    }

    fn create_link(&mut self, folder: Node, name: &[u8], target: &[u8]) -> Result<(), HostError> {
        let parts: [&[u8]; 4] = [&folder.to_le_bytes(), &counted(name)?, name, target];
        self.change(TREE_CREATE_LINK, &parts)
    }

    fn add_name(&mut self, file: Node, folder: Node, name: &[u8]) -> Result<(), HostError> {
        let parts: [&[u8]; 3] = [&file.to_le_bytes(), &folder.to_le_bytes(), name];
        self.change(TREE_ADD_NAME, &parts)
    }

    fn remove(&mut self, folder: Node, name: &[u8]) -> Result<(), HostError> {
        self.change(TREE_REMOVE, &[&folder.to_le_bytes(), name])
    }

    fn rename(&mut self, folder: Node, name: &[u8], to: Node, new: &[u8]) -> Result<(), HostError> {
        let (from, to) = (folder.to_le_bytes(), to.to_le_bytes());
        self.change(TREE_RENAME, &[&from, &to, &counted(name)?, name, new])
    }

    fn set_permissions(&mut self, node: Node, permissions: u16) -> Result<(), HostError> {
        let parts: [&[u8]; 2] = [&node.to_le_bytes(), &permissions.to_le_bytes()];
        self.change(TREE_PERMISSIONS, &parts)
    }

    fn set_modified(&mut self, node: Node, time: u64) -> Result<(), HostError> {
        self.change(TREE_MODIFIED, &[&node.to_le_bytes(), &time.to_le_bytes()])
    }

    /// If the service cannot hold it, or it is gone, the program finds out when it uses the node.
    fn hold(&mut self, node: Node) {
        let count = self.held.entry(node).or_default();
        *count += 1;
        if *count == 1 {
            let _ = self.change(TREE_HOLD, &[&node.to_le_bytes()]);
        }
    }

    fn release(&mut self, node: Node) {
        let count = self.held.get_mut(&node).expect("a node that is held");
        *count -= 1;
        if *count == 0 {
            self.held.remove(&node);
            let _ = self.change(TREE_RELEASE, &[&node.to_le_bytes()]);
        }
    }

    fn open(&mut self, flags: u32, file: Option<Opened>) -> OpenFile {
        self.opens.open(flags, file)
    }

    fn open_state(&mut self, open: OpenFile) -> OpenState {
        *self.opens.state(open)
    }

    fn set_open_state(&mut self, open: OpenFile, state: OpenState) {
        *self.opens.state(open) = state;
    }

    fn hold_open(&mut self, open: OpenFile) {
        self.opens.hold(open);
    }

    fn release_open(&mut self, open: OpenFile) {
        self.opens.release(open);
    }

    fn read_next(
        &mut self,
        open: OpenFile,
        file: Node,
        buf: &mut [u8],
    ) -> Result<usize, HostError> {
        let position = self.open_state(open).position;
        let n = self.read_file(file, position, buf)?;
        self.opens.state(open).position += n as u64;
        Ok(n)
    }

    fn write_next(&mut self, open: OpenFile, file: Node, data: &[u8]) -> Result<usize, HostError> {
        let position = self.open_state(open).position;
        let n = self.write_file(file, position, data)?;
        self.opens.state(open).position += n as u64;
        Ok(n)
    }

    fn append(&mut self, file: Node, data: &[u8]) -> Result<(usize, u64), HostError> {
        self.write_at(file, APPEND, data)
    }

    fn lock(&mut self, file: Node, lock: Lock) -> Result<bool, HostError> {
        Ok(self.opens.locks.lock(SELF, file, lock))
    }

    fn unlock(
        &mut self,
        file: Node,
        owner: LockOwner,
        start: u64,
        end: u64,
    ) -> Result<(), HostError> {
        self.opens.locks.unlock(SELF, file, owner, start, end);
        Ok(())
    }

    fn find_lock(&mut self, file: Node, lock: Lock) -> Option<(Lock, u32)> {
        self.opens.locks.find(SELF, file, lock)
    }

    fn sync(&mut self) -> Result<(), HostError> {
        self.change(TREE_SYNC, &[])
    }

    fn space(&mut self) -> (u64, u64) {
        let both = |reply| {
            let mut fields = Fields(reply);
            Ok((fields.u64()?, fields.u64()?))
        };
        self.call(TREE_SPACE, &[])
            .and_then(both)
            .unwrap_or_default()
    }
}
