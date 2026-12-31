// SPDX-License-Identifier: MIT OR Apache-2.0
//! The user's home as a tree (`TREE_OF_HOME`), for an app that the user lets have all files (ADR-0065, "What an app may do").
//!
//! An app gets it when it starts, whether or not it may have the files, and its programs see a folder that is closed. The
//! user's choice opens and closes that, so it counts at once for programs that run. [`Home::check`] looks at every request
//! before anything else does.

use super::{Code, Service};
use crate::access::{HOME_ROOT, NOT_FOR_APPS};
use crate::protocol::{
    ERR_DENIED, ERR_EXISTS, ERR_MALFORMED, ERR_NOT_FOUND, TREE_ADD_NAME, TREE_CREATE,
    TREE_CREATE_LINK, TREE_LOOKUP, TREE_RELEASE, TREE_REMOVE, TREE_RENAME,
};
use tfs::dev::BlockDevice;

type Key = [u8; 16];

pub(super) struct Home {
    /// Only who knows it can open the tree.
    key: Key,
    is_open: bool,
}

impl Home {
    /// Whether `name`, right in the home, is not for apps.
    pub(super) fn hides(name: &[u8]) -> bool {
        NOT_FOR_APPS.contains(&name)
    }

    /// Whether the client may ask for this. `root` is the home. The names that are not for apps are as if nothing had them, but
    /// nothing gets them either (`TREE_WALK` and `TREE_LIST` see to it themselves). What has them cannot be reached in another way, as objects are found only by name.
    pub(super) fn check(&self, root: u64, op: u32, payload: &[u8]) -> Result<(), Code> {
        // To give something back is always possible.
        if op == TREE_RELEASE {
            return Ok(());
        }
        if !self.is_open {
            return Err(ERR_DENIED);
        }
        // Whatever is too short is refused later.
        let Some((first, rest)) = payload.split_first_chunk() else {
            return Ok(());
        };
        let first = u64::from_le_bytes(*first);
        // A folder, and what is asked for in it.
        let here = |folder: u64, name: &[u8]| folder == root && Self::hides(name);
        match op {
            TREE_LOOKUP | TREE_REMOVE if here(first, rest) => Err(ERR_NOT_FOUND),
            // The kind and the permissions come first.
            TREE_CREATE if rest.get(3..).is_some_and(|name| here(first, name)) => Err(ERR_DENIED),
            TREE_CREATE_LINK => match counted(rest) {
                Some((name, _)) if here(first, name) => Err(ERR_DENIED),
                _ => Ok(()),
            },
            TREE_ADD_NAME | TREE_RENAME => {
                let Some((second, rest)) = rest.split_first_chunk() else {
                    return Ok(());
                };
                let second = u64::from_le_bytes(*second);
                if op == TREE_ADD_NAME {
                    return if here(second, rest) {
                        Err(ERR_DENIED)
                    } else {
                        Ok(())
                    };
                }
                match counted(rest) {
                    Some((name, _)) if here(first, name) => Err(ERR_NOT_FOUND),
                    Some((_, name)) if here(second, name) => Err(ERR_DENIED),
                    _ => Ok(()),
                }
            }
            _ => Ok(()),
        }
    }
}

/// `u8` length and that many bytes, and what comes after them.
fn counted(rest: &[u8]) -> Option<(&[u8], &[u8])> {
    let (len, rest) = rest.split_first()?;
    rest.split_at_checked(usize::from(*len))
}

#[allow(dead_code)] // the installer, which shares this file, starts no apps
impl<D: BlockDevice> Service<D> {
    /// `TREE_OF_HOME`: serve the home as tree `id`, which is not in use, and is closed. Returns its number.
    pub fn open_home_tree(&mut self, id: usize, payload: &[u8], now_ns: u64) -> Result<u64, Code> {
        let (key, to_read) = match payload.split_last() {
            Some((to_read @ (0 | 1), key)) => (key, *to_read == 1),
            _ => return Err(ERR_MALFORMED),
        };
        let key: Key = *key.as_array().ok_or(ERR_MALFORMED)?;
        if self.home_tree(&key).is_some() {
            return Err(ERR_EXISTS);
        }
        let root = self.add_tree(id, HOME_ROOT, now_ns, to_read)?;
        self.tree(id)?.home = Some(Home {
            key,
            is_open: false,
        });
        Ok(root)
    }

    fn home_tree(&self, key: &Key) -> Option<usize> {
        let mut trees = self.trees.list.iter();
        let has_key = |home: &Home| home.key == *key;
        trees
            .find(|(_, tree)| tree.home.as_ref().is_some_and(has_key))
            .map(|(id, _)| *id)
    }

    /// `OPEN_HOME`.
    pub fn set_home_open(&mut self, payload: &[u8]) -> Result<(), Code> {
        let (key, is_open) = match payload.split_last() {
            Some((is_open @ (0 | 1), key)) => (key, *is_open == 1),
            _ => return Err(ERR_MALFORMED),
        };
        let key = key.as_array().ok_or(ERR_MALFORMED)?;
        let id = self.home_tree(key).ok_or(ERR_NOT_FOUND)?;
        let mut held = alloc::vec::Vec::new();
        if let Some(tree) = self.trees.list.get_mut(&id) {
            if let Some(home) = &mut tree.home {
                home.is_open = is_open;
            }
            tree.tell_all();
            held.extend(tree.held());
        }
        if !is_open {
            for file in held {
                self.take_memory(file);
            }
        }
        Ok(())
    }
}
