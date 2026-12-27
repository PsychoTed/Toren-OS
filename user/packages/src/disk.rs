// SPDX-License-Identifier: MIT OR Apache-2.0
//! The folder `/apps`, through the tree ops of the file service.

extern crate alloc;

#[path = "../../tfs-protocol.rs"]
#[allow(dead_code)] // Only the tree ops and how to get there are needed.
mod protocol;

use alloc::string::String;
use alloc::vec::Vec;
use libtoren::wire::{HEADER_SIZE, MAX_MESSAGE};
use libtoren::{Deadline, Endpoint, Message, OwnedHandle, clock_get};
use protocol::{
    ERR_INTERNAL, ERR_NOT_FOUND, ERR_TOO_LARGE, FAILURE, KIND_DIR, KIND_FILE, META_SIZE,
    TREE_ADD_NAME, TREE_CREATE, TREE_CREATE_LINK, TREE_IN_USE, TREE_LIST, TREE_LOOKUP,
    TREE_PERMISSIONS, TREE_READ, TREE_REMOVE, TREE_RENAME, TREE_SPACE, TREE_SYNC, TREE_WRITE,
};
use toren_packages::{Disk, Error, Kind, Node, Result};

/// Saving can take a while on a slow disk.
const PATIENCE: u64 = 120_000_000_000;
/// What fits in a request after the file and the offset.
const PIECE: usize = MAX_MESSAGE - HEADER_SIZE - 16;
const PROGRAM: u16 = 0o755;
const FILE: u16 = 0o644;

const BROKEN: Error = Error::Disk(ERR_INTERNAL);

pub struct Folder {
    service: Endpoint,
    root: Node,
    /// The service's own, for as long as it does something. The next one can have the folder afterwards.
    _own: Option<OwnedHandle>,
}

impl Folder {
    /// `root` came with the capability.
    pub fn new(service: Endpoint, root: Node) -> Self {
        Folder {
            service,
            root,
            _own: None,
        }
    }

    /// The same from the file service, as the package service has it.
    pub fn open(files: Endpoint) -> Result<Self> {
        const APPS: &[u8] = b"/apps";
        let empty = |_: &[u8]| Ok(());
        match ask(files, protocol::MKDIR, &[APPS], empty) {
            Ok(_) | Err(Error::Disk(protocol::ERR_EXISTS)) => {}
            Err(error) => return Err(error),
        }
        let (root, own) = ask(files, protocol::TREE, &[APPS], |answer| {
            let root = answer.first_chunk().ok_or(BROKEN)?;
            Ok(u64::from_le_bytes(*root))
        })?;
        let own = own.ok_or(BROKEN)?;
        Ok(Folder {
            service: Endpoint(own.handle()),
            root,
            _own: Some(own),
        })
    }

    fn ask<R>(&self, op: u32, parts: &[&[u8]], read: impl FnOnce(&[u8]) -> Result<R>) -> Result<R> {
        ask(self.service, op, parts, read).map(|(answer, _)| answer)
    }

    fn change(&self, op: u32, parts: &[&[u8]]) -> Result<()> {
        self.ask(op, parts, |_| Ok(()))
    }
}

/// Sends the parts in one request, and hands the answer to `read`. With what it says comes the capability of the answer.
fn ask<R>(
    service: Endpoint,
    op: u32,
    parts: &[&[u8]],
    read: impl FnOnce(&[u8]) -> Result<R>,
) -> Result<(R, Option<OwnedHandle>)> {
    let mut buffer = [0; MAX_MESSAGE];
    let mut end = HEADER_SIZE;
    for part in parts {
        let start = end;
        end = start.saturating_add(part.len());
        let room = buffer.get_mut(start..end);
        // Only a name or a link's target can be too long.
        let room = room.ok_or(Error::Disk(protocol::ERR_INVALID_NAME))?;
        room.copy_from_slice(part);
    }
    let size = protocol::encode(&mut buffer, op, end - HEADER_SIZE).map_err(|_| BROKEN)?;
    let mut message = Message::new(&mut buffer).map_err(|_| BROKEN)?;
    message.set_len(size).map_err(|_| BROKEN)?;
    let now = clock_get().map_err(|_| BROKEN)?;
    let deadline = Deadline::At(now.saturating_add(PATIENCE));
    let sent = service.call(&mut message, deadline);
    sent.map_err(|_| BROKEN)?;
    let own = message.caps().map(OwnedHandle::from_received).last();
    let length = message.bytes().len();
    let answer = buffer.get(..length).ok_or(BROKEN)?;
    let answer = protocol::decode(answer).map_err(|_| BROKEN)?;
    if answer.op == op {
        return Ok((read(answer.payload)?, own));
    }
    match (answer.op, answer.payload.first_chunk()) {
        (FAILURE, Some(code)) => Err(Error::Disk(u32::from_le_bytes(*code))),
        _ => Err(BROKEN),
    }
}

/// The number in a `META`.
fn node(answer: &[u8]) -> Result<Node> {
    match answer.first_chunk() {
        Some(node) if answer.len() == META_SIZE => Ok(u64::from_le_bytes(*node)),
        _ => Err(BROKEN),
    }
}

fn length(name: &str) -> Result<[u8; 1]> {
    let length = u8::try_from(name.len());
    length
        .map(|l| [l])
        .map_err(|_| Error::Disk(protocol::ERR_INVALID_NAME))
}

/// One entry of `TREE_LIST`: a number, the kind, the name's length and the name.
fn entry(bytes: &[u8]) -> Option<((String, bool), &[u8])> {
    let (_, rest) = bytes.split_at_checked(8)?;
    let ([kind, length], rest) = rest.split_first_chunk()?;
    let (name, rest) = rest.split_at_checked(usize::from(*length))?;
    let name = String::from_utf8(name.to_vec()).ok()?;
    Some(((name, *kind == KIND_DIR), rest))
}

impl Disk for Folder {
    fn root(&self) -> Node {
        self.root
    }

    fn lookup(&mut self, folder: Node, name: &str) -> Result<Option<Node>> {
        let parts = [&folder.to_le_bytes()[..], name.as_bytes()];
        match self.ask(TREE_LOOKUP, &parts, node) {
            Ok(node) => Ok(Some(node)),
            Err(Error::Disk(ERR_NOT_FOUND)) => Ok(None),
            Err(error) => Err(error),
        }
    }

    fn list(&mut self, folder: Node) -> Result<Vec<(String, bool)>> {
        let mut all = Vec::new();
        loop {
            let start = u32::try_from(all.len()).map_err(|_| BROKEN)?;
            let parts = [&folder.to_le_bytes()[..], &start.to_le_bytes()];
            let total = self.ask(TREE_LIST, &parts, |answer| {
                let (total, mut rest) = answer.split_first_chunk().ok_or(BROKEN)?;
                while !rest.is_empty() {
                    let (one, more) = entry(rest).ok_or(BROKEN)?;
                    all.push(one);
                    rest = more;
                }
                Ok(u32::from_le_bytes(*total))
            })?;
            if all.len() >= total as usize {
                all.sort_unstable();
                return Ok(all);
            }
            if all.len() == start as usize {
                return Err(BROKEN);
            }
        }
    }

    fn create(&mut self, folder: Node, name: &str, kind: Kind) -> Result<Node> {
        let (kind, permissions) = match kind {
            Kind::Folder => (KIND_DIR, PROGRAM),
            Kind::File(true) => (KIND_FILE, PROGRAM),
            Kind::File(false) => (KIND_FILE, FILE),
        };
        let folder = folder.to_le_bytes();
        let permissions = permissions.to_le_bytes();
        let parts = [&folder[..], &[kind], &permissions, name.as_bytes()];
        self.ask(TREE_CREATE, &parts, node)
    }

    fn create_link(&mut self, folder: Node, name: &str, target: &str) -> Result<()> {
        let (folder, length) = (folder.to_le_bytes(), length(name)?);
        let parts = [&folder[..], &length, name.as_bytes(), target.as_bytes()];
        self.change(TREE_CREATE_LINK, &parts)
    }

    fn write(&mut self, file: Node, offset: u64, data: &[u8]) -> Result<()> {
        let mut at = offset;
        for piece in data.chunks(PIECE) {
            let parts = [&file.to_le_bytes()[..], &at.to_le_bytes(), piece];
            self.change(TREE_WRITE, &parts)?;
            at = at.saturating_add(piece.len() as u64);
        }
        Ok(())
    }

    fn read(&mut self, file: Node, most: usize) -> Result<Vec<u8>> {
        let mut all = Vec::new();
        loop {
            let (at, len) = (all.len() as u64, PIECE as u32);
            let parts = [
                &file.to_le_bytes()[..],
                &at.to_le_bytes(),
                &len.to_le_bytes(),
            ];
            let count = self.ask(TREE_READ, &parts, |bytes| {
                all.try_reserve(bytes.len()).map_err(|_| Error::NoMemory)?;
                all.extend_from_slice(bytes);
                Ok(bytes.len())
            })?;
            if count == 0 {
                return Ok(all);
            }
            if all.len() > most {
                return Err(Error::Disk(ERR_TOO_LARGE));
            }
        }
    }

    fn make_program(&mut self, file: Node) -> Result<()> {
        let parts = [&file.to_le_bytes()[..], &PROGRAM.to_le_bytes()];
        self.change(TREE_PERMISSIONS, &parts)
    }

    fn add_name(&mut self, file: Node, folder: Node, name: &str) -> Result<()> {
        let parts = [
            &file.to_le_bytes()[..],
            &folder.to_le_bytes(),
            name.as_bytes(),
        ];
        self.change(TREE_ADD_NAME, &parts)
    }

    fn rename(&mut self, from: Node, name: &str, to: Node, new: &str) -> Result<()> {
        let (from, to, length) = (from.to_le_bytes(), to.to_le_bytes(), length(name)?);
        let parts = [&from[..], &to, &length, name.as_bytes(), new.as_bytes()];
        self.change(TREE_RENAME, &parts)
    }

    fn remove(&mut self, folder: Node, name: &str) -> Result<()> {
        let parts = [&folder.to_le_bytes()[..], name.as_bytes()];
        self.change(TREE_REMOVE, &parts)
    }

    fn is_used(&mut self, folder: Node) -> Result<bool> {
        self.ask(
            TREE_IN_USE,
            &[&folder.to_le_bytes()],
            |answer| match answer {
                [used] => Ok(*used != 0),
                _ => Err(BROKEN),
            },
        )
    }

    fn save(&mut self) -> Result<()> {
        self.change(TREE_SYNC, &[])
    }

    fn free(&mut self) -> Result<u64> {
        self.ask(TREE_SPACE, &[], |answer| {
            let free = answer.get(8..).and_then(|rest| rest.first_chunk());
            free.map(|f| u64::from_le_bytes(*f)).ok_or(BROKEN)
        })
    }
}
