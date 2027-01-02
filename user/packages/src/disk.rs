// SPDX-License-Identifier: MIT OR Apache-2.0
//! The folder `/apps`, through the tree ops of the file service. The installer has this file too.

extern crate alloc;

use crate::protocol::{
    ERR_INTERNAL, ERR_INVALID_NAME, ERR_NOT_FOUND, ERR_TOO_LARGE, KIND_DIR, KIND_FILE, META_SIZE,
    TREE_ADD_NAME, TREE_CREATE, TREE_CREATE_LINK, TREE_IN_USE, TREE_LIST, TREE_LOOKUP,
    TREE_MAKE_ROOM, TREE_PERMISSIONS, TREE_READ, TREE_REMOVE, TREE_RENAME, TREE_SPACE, TREE_SYNC,
    TREE_WRITE,
};
use alloc::string::String;
use alloc::vec::Vec;
use libtoren::wire::{HEADER_SIZE, MAX_MESSAGE};
use toren_packages::{Disk, Error, Kind, Node, Result};

/// What fits in a request after the file and the offset.
const PIECE: usize = MAX_MESSAGE - HEADER_SIZE - 16;
const PROGRAM: u16 = 0o755;
const FILE: u16 = 0o644;

pub const BROKEN: Error = Error::Disk(ERR_INTERNAL);

/// Who answers the requests: the file service, or its code in the same program (the installer).
pub trait Files {
    /// The request's payload is in `buffer` from `HEADER_SIZE` up to `end`. Returns the answer's.
    fn ask<'a>(
        &'a mut self,
        op: u32,
        buffer: &'a mut [u8; MAX_MESSAGE],
        end: usize,
    ) -> Result<&'a [u8]>;

    /// Writes all of `data`, in larger pieces than a request holds: TFS encrypts a whole chunk anew for each piece of it. `None`:
    /// there is no way to, or not any more, and all of it has to go in requests.
    fn write(&mut self, file: Node, offset: u64, data: &[u8]) -> Option<Result<()>>;
}

pub struct Folder<F> {
    files: F,
    root: Node,
}

impl<F: Files> Folder<F> {
    /// `root` came with the folder.
    pub fn new(files: F, root: Node) -> Self {
        Folder { files, root }
    }

    fn ask<R>(
        &mut self,
        op: u32,
        parts: &[&[u8]],
        read: impl FnOnce(&[u8]) -> Result<R>,
    ) -> Result<R> {
        let mut buffer = [0; MAX_MESSAGE];
        let end = put(&mut buffer, parts)?;
        read(self.files.ask(op, &mut buffer, end)?)
    }

    fn change(&mut self, op: u32, parts: &[&[u8]]) -> Result<()> {
        self.ask(op, parts, |_| Ok(()))
    }

    /// Hands out what is in a file as it comes, until the end or the first error of `give`.
    pub fn read_pieces(
        &mut self,
        file: Node,
        give: &mut dyn FnMut(&[u8]) -> Result<()>,
    ) -> Result<()> {
        let (mut at, len) = (0u64, PIECE as u32);
        loop {
            let parts = [
                &file.to_le_bytes()[..],
                &at.to_le_bytes(),
                &len.to_le_bytes(),
            ];
            let count = self.ask(TREE_READ, &parts, |bytes| {
                give(bytes)?;
                Ok(bytes.len())
            })?;
            if count == 0 {
                return Ok(());
            }
            at = at.saturating_add(count as u64);
        }
    }
}

/// Writes a request's payload where [`Files::ask`] expects it, and returns its end.
pub fn put(buffer: &mut [u8; MAX_MESSAGE], parts: &[&[u8]]) -> Result<usize> {
    let mut end = HEADER_SIZE;
    for part in parts {
        let start = end;
        end = start.saturating_add(part.len());
        let room = buffer.get_mut(start..end);
        // Only a name or a link's target can be too long.
        let room = room.ok_or(Error::Disk(ERR_INVALID_NAME))?;
        room.copy_from_slice(part);
    }
    Ok(end)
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
        .map_err(|_| Error::Disk(ERR_INVALID_NAME))
}

/// One entry of `TREE_LIST`: a number, the kind, the name's length and the name.
fn entry(bytes: &[u8]) -> Option<((String, bool), &[u8])> {
    let (_, rest) = bytes.split_at_checked(8)?;
    let ([kind, length], rest) = rest.split_first_chunk()?;
    let (name, rest) = rest.split_at_checked(usize::from(*length))?;
    let name = String::from_utf8(name.to_vec()).ok()?;
    Some(((name, *kind == KIND_DIR), rest))
}

impl<F: Files> Disk for Folder<F> {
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
        if data.len() > PIECE
            && let Some(done) = self.files.write(file, offset, data)
        {
            return done;
        }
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
        self.read_pieces(file, &mut |piece| {
            all.try_reserve(piece.len()).map_err(|_| Error::NoMemory)?;
            all.extend_from_slice(piece);
            if all.len() > most {
                return Err(Error::Disk(ERR_TOO_LARGE));
            }
            Ok(())
        })?;
        Ok(all)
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

    fn make_room(&mut self) -> Result<bool> {
        self.ask(TREE_MAKE_ROOM, &[], |answer| match answer {
            [more] => Ok(*more != 0),
            _ => Err(BROKEN),
        })
    }
}
