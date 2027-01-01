// SPDX-License-Identifier: MIT OR Apache-2.0
//! What clients of the trees were told and may use again, until it changes (`TREE_COUNTS`, ADR-0079).
//!
//! Each tree has a page of counts that its clients can read. TFS notes every object that changes, and the counts of those that the
//! tree's client knows ([`Tree::knows`]) go up. Those of others do not: the client could find out what somebody else does.

use super::trees::Tree;
use super::{Code, Service};
use crate::protocol::{ERR_GRANTS_FULL, ERR_MALFORMED, count_of};
use alloc::boxed::Box;
use libtoren::{Error, OwnedHandle};
use tfs::dev::BlockDevice;

/// The page. All counts are 0 at first, and again when it is dropped.
pub trait Counts {
    /// Everything that was written before must be seen by those who see this.
    fn raise(&self, at: usize);
    /// The capability for a client.
    fn share(&self) -> Result<OwnedHandle, Error>;
    #[cfg(test)]
    fn read(&self, at: usize) -> u64;
}

impl Tree {
    /// Something about `node` is not as the client may have been told.
    pub(super) fn tell(&self, node: u64) {
        if let Some(counts) = &self.counts {
            counts.raise(count_of(node));
        }
    }

    /// Anything may be different.
    pub(super) fn tell_all(&self) {
        if let Some(counts) = &self.counts {
            counts.raise(0);
        }
    }
}

impl<D: BlockDevice> Service<D> {
    /// `TREE_COUNTS`.
    #[allow(dead_code)] // the installer, which shares this file, serves nobody
    pub fn lend_counts(
        &mut self,
        id: usize,
        payload: &[u8],
        make: impl FnOnce() -> Option<Box<dyn Counts>>,
    ) -> Result<&dyn Counts, Code> {
        if !payload.is_empty() {
            return Err(ERR_MALFORMED);
        }
        let (fs, vol) = self.fs()?;
        fs.note_changes(vol);
        let tree = self.tree(id)?;
        if tree.counts.is_none() {
            let counts = make().ok_or(ERR_GRANTS_FULL)?;
            // 0 is for one that is gone.
            counts.raise(0);
            tree.counts = Some(counts);
        }
        tree.counts.as_deref().ok_or(ERR_GRANTS_FULL)
    }

    /// The counts of `node` go up for all who know it.
    pub(super) fn tell_of(&self, node: u64) {
        let trees = self.trees.list.values();
        trees
            .filter(|tree| tree.counts.is_some() && tree.knows(node))
            .for_each(|tree| tree.tell(node));
    }

    /// Before anybody can see what was changed: each time that somebody is done with this service.
    pub fn tell_changes(&mut self) {
        let Some(fs) = &mut self.fs else { return };
        let noted = fs.take_noted();
        self.trees.lists.changed(&noted);
        for tree in self.trees.list.values_mut() {
            if tree.counts.is_none() {
                continue;
            }
            for node in &noted {
                if tree.knows(*node) {
                    tree.tell(*node);
                }
            }
            let picks = tree.picks.as_mut();
            let picked = picks.map(|picks| picks.changed(&self.grants));
            for node in picked.unwrap_or_default() {
                tree.tell(node);
            }
        }
    }

    /// Changes were dropped, or the disk was mounted again and what was noted is lost.
    pub(super) fn begin_again(&mut self) {
        self.trees.lists.clear();
        let mut counts = self.trees.list.values().filter(|t| t.counts.is_some());
        if counts.next().is_none() {
            return;
        }
        if let (Some(fs), vol) = (&mut self.fs, self.vol) {
            fs.note_changes(vol);
        }
        self.trees.list.values().for_each(Tree::tell_all);
    }
}
