// SPDX-License-Identifier: MIT OR Apache-2.0

//! Open files and their locks, for hosts whose files know nothing of either.

use super::LockTable;
use crate::{LockOwner, OpenFile, OpenState};
use alloc::collections::BTreeMap;

/// It panics when the library breaks the contract of [`Files`](crate::Files).
#[derive(Clone, Default)]
pub struct OpenFiles {
    /// How many hold each.
    opens: BTreeMap<OpenFile, (OpenState, u32)>,
    last: OpenFile,
    pub locks: LockTable,
}

impl OpenFiles {
    fn get(&mut self, open: OpenFile) -> &mut (OpenState, u32) {
        self.opens.get_mut(&open).expect("an open file")
    }

    pub fn open(&mut self, flags: u32) -> OpenFile {
        self.last += 1;
        let state = OpenState { position: 0, flags };
        self.opens.insert(self.last, (state, 1));
        self.last
    }

    pub fn state(&mut self, open: OpenFile) -> &mut OpenState {
        &mut self.get(open).0
    }

    pub fn hold(&mut self, open: OpenFile) {
        self.get(open).1 += 1;
    }

    pub fn release(&mut self, open: OpenFile) {
        let held = &mut self.get(open).1;
        *held -= 1;
        if *held == 0 {
            self.opens.remove(&open);
            self.locks.release(|_, owner| {
                owner == LockOwner::Open(open) || owner == LockOwner::Whole(open)
            });
        }
    }

    /// Whether nobody holds an open file or has a lock.
    pub fn is_empty(&self) -> bool {
        self.opens.is_empty() && self.locks.is_empty()
    }
}
