// SPDX-License-Identifier: MIT OR Apache-2.0

//! Who has locked which files.

use crate::{Lock, LockOwner, Node};
use alloc::collections::BTreeMap;
use alloc::vec::Vec;

#[derive(Clone, Default)]
pub struct LockTable {
    /// With the program that asked for each.
    files: BTreeMap<Node, Vec<(u32, Lock)>>,
}

/// Whether the owners are the same: programs are told apart by their numbers.
fn same(a: (u32, LockOwner), b: (u32, LockOwner)) -> bool {
    a.1 == b.1 && (a.1 != LockOwner::Program || a.0 == b.0)
}

fn whole(owner: LockOwner) -> bool {
    matches!(owner, LockOwner::Whole(_))
}

impl LockTable {
    /// A lock that keeps `lock` out.
    pub fn find(&self, pid: u32, file: Node, lock: Lock) -> Option<(Lock, u32)> {
        let held = self.files.get(&file)?;
        held.iter()
            .find(|(holder, held)| {
                !same((*holder, held.owner), (pid, lock.owner))
                    && whole(held.owner) == whole(lock.owner)
                    && (held.write || lock.write)
                    && held.start < lock.end
                    && lock.start < held.end
            })
            .map(|(holder, held)| (*held, *holder))
    }

    pub fn lock(&mut self, pid: u32, file: Node, mut lock: Lock) -> bool {
        if self.find(pid, file, lock).is_some() {
            return false;
        }
        self.unlock(pid, file, lock.owner, lock.start, lock.end);
        let held = self.files.entry(file).or_default();
        // Neighbours of the same kind become one lock.
        held.retain(|(holder, held)| {
            let joins = same((*holder, held.owner), (pid, lock.owner))
                && held.write == lock.write
                && (held.end == lock.start || held.start == lock.end);
            if joins {
                lock.start = lock.start.min(held.start);
                lock.end = lock.end.max(held.end);
            }
            !joins
        });
        held.push((pid, lock));
        true
    }

    pub fn unlock(&mut self, pid: u32, file: Node, owner: LockOwner, start: u64, end: u64) {
        let Some(held) = self.files.get_mut(&file) else {
            return;
        };
        for (holder, lock) in core::mem::take(held) {
            if !same((holder, lock.owner), (pid, owner)) {
                held.push((holder, lock));
                continue;
            }
            // What is left before and after the part.
            for (start, end) in [
                (lock.start, lock.end.min(start)),
                (lock.start.max(end), lock.end),
            ] {
                if start < end {
                    held.push((holder, Lock { start, end, ..lock }));
                }
            }
        }
        if held.is_empty() {
            self.files.remove(&file);
        }
    }

    /// Drop the locks of owners that are gone.
    pub fn release(&mut self, gone: impl Fn(u32, LockOwner) -> bool) {
        self.files.retain(|_, held| {
            held.retain(|(pid, lock)| !gone(*pid, lock.owner));
            !held.is_empty()
        });
    }

    /// The program is gone.
    pub fn release_program(&mut self, pid: u32) {
        self.release(|holder, owner| holder == pid && owner == LockOwner::Program);
    }

    pub fn is_empty(&self) -> bool {
        self.files.is_empty()
    }
}
