// SPDX-License-Identifier: MIT OR Apache-2.0
//! Pages of files that the programs of a tree get instead of copies of their own (`TREE_PAGES`, ADR-0066).
//!
//! The server keeps parts of the files that were asked for, and lends their pages to every program that asks again.
//! The kernel gives a program that writes there a page of its own, so nobody sees what another changes, and neither
//! does the server. A part goes when its file changes: programs that have its pages keep them as they were.
//!
//! What one tree asked for is not used for another, or a program could find out from the time it takes which files
//! others have read.

use super::{Code, Service, code};
use crate::protocol::{
    ERR_GRANTS_FULL, ERR_INTERNAL, ERR_IS_A_DIRECTORY, ERR_MALFORMED, MAPPED_BYTES,
};
use alloc::boxed::Box;
use alloc::collections::BTreeMap;
use alloc::vec::Vec;
use libtoren::{Error, OwnedHandle};
use tfs::dev::BlockDevice;
use tfs::fs::ObjKind;

const PART: u64 = MAPPED_BYTES as u64;

/// The pages of one part. Dropped, the server has them no longer, and the programs that do keep them.
pub trait Lent {
    /// An object with the pages.
    fn lend(&self) -> Result<OwnedHandle, Error>;
}

struct Part {
    pages: Box<dyn Lent>,
    /// The bytes of the file in them. The rest is zeros.
    len: u32,
    /// The later, the higher.
    used: u64,
}

#[derive(Default)]
pub struct Kept {
    /// By file, where in it the part starts, and tree.
    parts: BTreeMap<(u64, u64, usize), Part>,
    uses: u64,
}

impl Kept {
    fn next_use(&mut self) -> u64 {
        self.uses += 1;
        self.uses
    }

    /// The bytes `from..to` of `file` are not what they were, or the end of the file is not where it was.
    pub(super) fn changed(&mut self, file: u64, from: u64, to: u64) {
        let of_file = (file, 0, 0)..=(file, u64::MAX, usize::MAX);
        let old = self.parts.range(of_file).filter(|((_, start, _), part)| {
            let end = start.saturating_add(PART);
            *start < to && from < end || u64::from(part.len) < PART
        });
        let old: Vec<_> = old.map(|(key, _)| *key).collect();
        for key in old {
            self.parts.remove(&key);
        }
    }

    /// Nobody can ask for `file` again.
    pub(super) fn forget(&mut self, file: u64) {
        self.changed(file, 0, u64::MAX);
    }

    pub(super) fn close(&mut self, id: usize) {
        self.parts.retain(|(_, _, tree), _| *tree != id);
    }

    pub(super) fn clear(&mut self) {
        self.parts.clear();
    }

    /// The one that was not asked for the longest goes. False if there is none.
    fn drop_oldest(&mut self) -> bool {
        let oldest = self.parts.iter().min_by_key(|(_, part)| part.used);
        let oldest = oldest.map(|(key, _)| *key);
        oldest.is_some_and(|key| self.parts.remove(&key).is_some())
    }

    /// `make` something that needs memory for ordinary programs. If there is none, or this server has all that it may,
    /// the oldest part goes. If that does not help, others need the memory more, and all parts go.
    fn with_room<T>(&mut self, mut make: impl FnMut() -> Option<T>) -> Option<T> {
        let made = make().or_else(|| self.drop_oldest().then(&mut make).flatten());
        if made.is_none() {
            self.clear();
        }
        made
    }
}

impl<D: BlockDevice> Service<D> {
    /// `TREE_PAGES` from the client of tree `id`: the pages, and how many bytes of the file are in them. `make` makes
    /// pages that hold what it gets, or gives `None` when there is no room.
    #[allow(dead_code)] // the installer, which shares this file, serves nobody
    pub fn keep_part(
        &mut self,
        id: usize,
        payload: &[u8],
        mut make: impl FnMut(&[u8]) -> Option<Box<dyn Lent>>,
    ) -> Result<(&dyn Lent, u32), Code> {
        let (node, rest) = payload.split_first_chunk().ok_or(ERR_MALFORMED)?;
        let start = u64::from_le_bytes(rest.try_into().map_err(|_| ERR_MALFORMED)?);
        let node = u64::from_le_bytes(*node);
        if !start.is_multiple_of(PART) || start > i64::MAX as u64 {
            return Err(ERR_MALFORMED);
        }
        self.trees.holds(id, node)?;
        // Programs may be changing it at this moment.
        if self.trees.mapped.is_written(node, start) {
            return Err(ERR_GRANTS_FULL);
        }
        let key = (node, start, id);
        if !self.trees.kept.parts.contains_key(&key) {
            let (fs, vol) = self.fs()?;
            if fs.stat(vol, node).map_err(code)?.kind != ObjKind::File {
                return Err(ERR_IS_A_DIRECTORY);
            }
            let mut data = super::mapped::buffer(MAPPED_BYTES)?;
            let len = fs.read_into(vol, node, start, &mut data).map_err(code)?;
            if len == 0 {
                return Err(ERR_GRANTS_FULL);
            }
            let kept = &mut self.trees.kept;
            let pages = kept.with_room(|| make(&data)).ok_or(ERR_GRANTS_FULL)?;
            let (len, used) = (len as u32, kept.next_use());
            kept.parts.insert(key, Part { pages, len, used });
        }
        let kept = &mut self.trees.kept;
        let now = kept.next_use();
        let part = kept.parts.get_mut(&key).ok_or(ERR_INTERNAL)?;
        part.used = now;
        Ok((&*part.pages, part.len))
    }

    /// From time to time: whether some parts are kept. If `has_room` says that others need the memory more, none.
    #[allow(dead_code)] // as above
    pub fn keeps_parts(&mut self, mut has_room: impl FnMut() -> bool) -> bool {
        let kept = &mut self.trees.kept;
        if !kept.parts.is_empty() {
            kept.with_room(|| has_room().then_some(()));
        }
        !kept.parts.is_empty()
    }
}
