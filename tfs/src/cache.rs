// SPDX-License-Identifier: MIT OR Apache-2.0
//! Tree nodes that were read lately, checked and opened, so that the next lookup does not read them
//! again (TFS.md, "Speed").
//!
//! An entry is found by the whole pointer to the node, checksum included, and never by its address
//! alone: a block that was freed and used again has another pointer. A written block never changes, so
//! an entry cannot be out of date.
//!
//! The contents of an encrypted pool lie here in plain text. They are overwritten when an entry goes. All
//! the memory is taken at once, so that nodes that come and go do not split up a small heap.

use crate::format::{BLOCK_SIZE, BlockPtr};
use alloc::vec::Vec;
use zeroize::Zeroize;

struct Entry {
    ptr: BlockPtr,
    /// When it was used last.
    used: u64,
}

/// The one that was not used for the longest time makes room.
#[derive(Default)]
pub(crate) struct NodeCache {
    clock: u64,
    entries: Vec<Entry>,
    /// What the entries have, in the same order. Its length is the most there can be.
    nodes: Vec<[u8; BLOCK_SIZE]>,
}

impl core::fmt::Debug for NodeCache {
    fn fmt(&self, f: &mut core::fmt::Formatter<'_>) -> core::fmt::Result {
        let (len, limit) = (self.entries.len(), self.nodes.len());
        write!(f, "NodeCache({len} of {limit})")
    }
}

impl Drop for NodeCache {
    fn drop(&mut self) {
        self.clear();
    }
}

impl NodeCache {
    /// Room for `limit` nodes, or for none if there is no memory for that.
    pub(crate) fn new(limit: usize) -> Self {
        let mut cache = Self::default();
        if cache.entries.try_reserve_exact(limit).is_ok()
            && cache.nodes.try_reserve_exact(limit).is_ok()
        {
            cache.nodes.resize(limit, [0; BLOCK_SIZE]);
        }
        cache
    }

    pub(crate) fn clear(&mut self) {
        self.entries.clear();
        self.nodes.iter_mut().for_each(Zeroize::zeroize);
    }

    pub(crate) fn get(&mut self, ptr: &BlockPtr) -> Option<&[u8; BLOCK_SIZE]> {
        self.clock = self.clock.saturating_add(1);
        let i = self
            .entries
            .iter()
            .position(|e| e.ptr.addr0 == ptr.addr0 && e.ptr == *ptr)?;
        self.entries.get_mut(i)?.used = self.clock;
        self.nodes.get(i)
    }

    pub(crate) fn put(&mut self, ptr: &BlockPtr, bytes: &[u8; BLOCK_SIZE]) {
        let used = self.clock;
        let entry = || Entry { ptr: *ptr, used };
        // The same place for a block that has been used again.
        let again = self.entries.iter().position(|e| e.ptr.addr0 == ptr.addr0);
        let i = match again {
            Some(i) => i,
            None if self.entries.len() < self.nodes.len() => {
                self.entries.push(entry());
                self.entries.len() - 1
            }
            None => {
                let oldest = self.entries.iter().enumerate().min_by_key(|(_, e)| e.used);
                let Some((i, _)) = oldest else { return };
                i
            }
        };
        if let (Some(e), Some(node)) = (self.entries.get_mut(i), self.nodes.get_mut(i)) {
            *e = entry();
            *node = *bytes;
        }
    }
}
