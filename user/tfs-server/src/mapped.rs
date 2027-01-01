// SPDX-License-Identifier: MIT OR Apache-2.0
//! Pages of files that programs map and share (`TREE_MAP`, ADR-0052).
//!
//! While some client has a part of a file mapped, the part's memory is what the file holds. Reads take
//! their bytes from there ([`Service::read_file`]), and what changes the file in any other way is copied
//! there ([`Service::reload`]). What the programs store themselves nobody tells the server. So before
//! changes are saved, the pages are compared with the file, and those that differ are written to it.
//!
//! The memory is the server's, so a client that ends takes nothing from the others. It lives until no
//! client holds the file ([`Service::let_go`]).

use super::{Code, Service, code};
use crate::protocol::{
    ERR_GRANTS_FULL, ERR_INTERNAL, ERR_IS_A_DIRECTORY, ERR_LOST, ERR_MALFORMED, MAP_IF_WRITTEN,
    MAP_OR_COPY, MAPPED_BYTES,
};
use alloc::boxed::Box;
use alloc::collections::BTreeMap;
use alloc::vec::Vec;
use libtoren::{Error, OwnedHandle};
use tfs::dev::BlockDevice;
use tfs::fs::ObjKind;

const PART: u64 = MAPPED_BYTES as u64;
const PAGE: usize = 4096;
/// All parts there can be: 56 MiB. They are made when a program maps them. The web part of Steam alone maps 100.
pub const PARTS: usize = 896;
/// Of those, these can come from programs that a copy would serve as well.
pub const PARTS_FOR_COPIES: usize = 64;
/// No client may have made more parts than this many times what is left for the others, so none takes everything.
const SHARE: usize = 3;

/// The memory of one part, all zeros at first. Dropped, no client can reach it any more.
pub trait Pages {
    /// `at` and what follows must be inside the part, here and in `write`.
    fn read(&self, at: usize, out: &mut [u8]);
    fn write(&self, at: usize, data: &[u8]);
    /// The capability for a client.
    fn share(&self, writable: bool) -> Result<OwnedHandle, Error>;
}

struct Part {
    pages: Box<dyn Pages>,
    /// What the file holds there, if a program can change `pages`: to find out what it changed without the disk. `None` when that
    /// is not known, or there was no memory for it. It is of the same kind as `pages`, and no client gets it.
    saved: Option<Box<dyn Pages>>,
    /// The tree that it was made for.
    maker: usize,
    /// Some client can change it.
    writable: bool,
}

#[derive(Default)]
pub struct Mapped {
    /// By file, and where in it the part starts.
    parts: BTreeMap<(u64, u64), Part>,
}

impl Mapped {
    /// The part of `file` that `at` is in, and where in the part that is.
    pub(super) fn find(&self, file: u64, at: u64) -> Option<(&dyn Pages, usize)> {
        let within = at % PART;
        let part = self.parts.get(&(file, at - within))?;
        Some((&*part.pages, within as usize))
    }

    fn of(&self, file: u64) -> impl Iterator<Item = (u64, &Part)> {
        self.parts
            .range((file, 0)..=(file, u64::MAX))
            .map(|((_, start), part)| (*start, part))
    }

    /// Whether the client of tree `id` may make one more.
    fn has_room(&self, id: usize) -> bool {
        let own = self.parts.values().filter(|part| part.maker == id).count();
        own < SHARE * PARTS.saturating_sub(self.parts.len())
    }

    /// Whether some client can change the part of `file` from `start`.
    pub(super) fn is_written(&self, file: u64, start: u64) -> bool {
        let part = self.parts.get(&(file, start));
        part.is_some_and(|part| part.writable)
    }

    /// Whether some client can change any part of `file`, and nobody hears when it does.
    fn is_written_somewhere(&self, file: u64) -> bool {
        self.of(file).any(|(_, part)| part.writable)
    }

    pub(super) fn clear(&mut self) {
        self.parts.clear();
    }
}

impl<D: BlockDevice> Service<D> {
    /// `TREE_MAP` from the client of tree `id`: the memory that it gets a capability for, and whether it
    /// may write there. `make` makes a part's memory, or gives `None` when there is no more. Kept pages of files then go first.
    #[allow(dead_code)] // the installer, which shares this file, serves nobody
    pub fn map_part(
        &mut self,
        id: usize,
        payload: &[u8],
        mut make: impl FnMut() -> Option<Box<dyn Pages>>,
    ) -> Result<(&dyn Pages, bool), Code> {
        let (node, rest) = payload.split_first_chunk().ok_or(ERR_MALFORMED)?;
        let (start, rest) = rest.split_first_chunk().ok_or(ERR_MALFORMED)?;
        let (writable, or_copy) = match *rest {
            [0] => (false, false),
            [1] => (true, false),
            [MAP_OR_COPY] => (false, true),
            [MAP_IF_WRITTEN] => (false, false),
            _ => return Err(ERR_MALFORMED),
        };
        let key @ (node, start) = (u64::from_le_bytes(*node), u64::from_le_bytes(*start));
        if !start.is_multiple_of(PART) || start > i64::MAX as u64 {
            return Err(ERR_MALFORMED);
        }
        self.trees.holds(id, node)?;
        if writable {
            self.may_change(id)?;
        }
        if *rest == [MAP_IF_WRITTEN] && !self.trees.mapped.is_written(node, start) {
            return Err(ERR_GRANTS_FULL);
        }
        if !self.trees.mapped.parts.contains_key(&key) {
            if or_copy && self.trees.mapped.parts.len() >= PARTS_FOR_COPIES {
                return Err(ERR_GRANTS_FULL);
            }
            if !self.trees.mapped.has_room(id) {
                return Err(ERR_GRANTS_FULL);
            }
            let (fs, vol) = self.fs()?;
            if fs.stat(vol, node).map_err(code)?.kind != ObjKind::File {
                return Err(ERR_IS_A_DIRECTORY);
            }
            let mut data = buffer(MAPPED_BYTES)?;
            fs.read_into(vol, node, start, &mut data).map_err(code)?;
            let kept = &mut self.trees.kept;
            let pages = kept.with_room(&mut make).ok_or(ERR_GRANTS_FULL)?;
            pages.write(0, &data);
            let part = Part {
                pages,
                saved: None,
                maker: id,
                writable: false,
            };
            self.trees.mapped.parts.insert(key, part);
        }
        let part = self.trees.mapped.parts.get_mut(&key).ok_or(ERR_INTERNAL)?;
        let begins = writable && !part.writable;
        if begins {
            // Nobody could change the memory until now, so it is what the file holds.
            let mut data = buffer(MAPPED_BYTES)?;
            part.pages.read(0, &mut data);
            part.saved = make();
            if let Some(saved) = &part.saved {
                saved.write(0, &data);
            }
            part.writable = true;
        }
        if writable {
            self.trees.kept.changed(node, start, start + PART);
        }
        if begins {
            // From now on nobody can tell when the file changes.
            self.tell_of(node);
        }
        let part = self.trees.mapped.parts.get(&key).ok_or(ERR_INTERNAL)?;
        Ok((&*part.pages, writable))
    }

    /// Whether what was just read of `file` is true for as long as its count stays (`TREE_READ_SHARED`).
    #[allow(dead_code)] // as above
    pub fn can_be_kept(&self, file: u64) -> bool {
        !self.trees.mapped.is_written_somewhere(file)
    }

    /// The bytes `from..to` of `file` were changed, other than by a program in its memory.
    pub(super) fn reload(&mut self, file: u64, from: u64, to: u64) {
        self.trees.kept.changed(file, from, to);
        let (Some(fs), vol) = (&mut self.fs, self.vol) else {
            return;
        };
        let mut unreadable = Vec::new();
        let parts = self
            .trees
            .mapped
            .parts
            .range_mut((file, 0)..=(file, u64::MAX));
        for ((_, start), part) in parts {
            let start = *start;
            let from = from.clamp(start, start + PART);
            let to = to.clamp(start, start + PART);
            if from >= to {
                continue;
            }
            // Zeros after the end of the file.
            let read = buffer((to - from) as usize).and_then(|mut data| {
                fs.read_into(vol, file, from, &mut data).map_err(code)?;
                Ok(data)
            });
            match read {
                Ok(data) => {
                    let at = (from - start) as usize;
                    part.pages.write(at, &data);
                    if let Some(saved) = &part.saved {
                        saved.write(at, &data);
                    }
                }
                Err(_) => unreadable.push((file, start)),
            }
        }
        // Better none than one that is not the file's.
        for key in unreadable {
            self.trees.mapped.parts.remove(&key);
        }
    }

    /// Write to the files what programs changed in their memory.
    pub(super) fn collect(&mut self) -> Result<(), Code> {
        let parts = &self.trees.mapped.parts;
        let changing = parts.iter().filter(|(_, part)| part.writable);
        let changing: Vec<_> = changing.map(|(key, _)| *key).collect();
        let mut result = Ok(());
        for (file, start) in changing {
            result = result.and(self.collect_part(file, start));
        }
        result
    }

    fn collect_part(&mut self, file: u64, start: u64) -> Result<(), Code> {
        let Some(part) = self.trees.mapped.parts.get_mut(&(file, start)) else {
            // An earlier one failed, and everything is lost.
            return Err(ERR_LOST);
        };
        let (fs, vol) = (self.fs.as_mut().ok_or(ERR_INTERNAL)?, self.vol);
        let size = fs.stat(vol, file).map_err(code)?.size;
        let len = size.saturating_sub(start).min(PART) as usize;
        if len == 0 {
            return Ok(());
        }
        let mut now = buffer(len)?;
        part.pages.read(0, &mut now);
        // If anything below fails, it is read from the file the next time.
        let saved = part.saved.take();
        let mut before = buffer(len)?;
        match &saved {
            Some(saved) => saved.read(0, &mut before),
            None => {
                fs.read_into(vol, file, start, &mut before).map_err(code)?;
            }
        }
        let mut bytes = 0;
        let mut written = Ok(());
        let both = now.chunks(PAGE).zip(before.chunks(PAGE));
        for (i, (now, _)) in both.enumerate().filter(|(_, (now, before))| now != before) {
            bytes += now.len() as u64;
            written = fs.write(vol, file, start + (i * PAGE) as u64, now);
            if written.is_err() {
                break;
            }
            if let Some(saved) = &saved {
                saved.write(i * PAGE, now);
            }
        }
        if written.is_ok() {
            part.saved = saved;
        }
        if bytes == 0 {
            return Ok(());
        }
        self.forget_read();
        if let Err(e) = written {
            return Err(self.failed(e));
        }
        if self.trees.wait(0, bytes) {
            self.commit_waiting()?;
        }
        Ok(())
    }

    /// Some client does not hold `file` any more. If nobody does, its memory goes.
    pub(super) fn let_go(&mut self, file: u64) -> Result<(), Code> {
        if self.is_held(file) {
            return Ok(());
        }
        // What nobody can open again needs no writing.
        let keep = !self.trees.is_unlinked(file);
        self.drop_memory(file, keep)
    }

    /// Nobody has the memory of `file` any more. What programs changed there is in the file.
    /// A program that has mapped it faults when it goes there. It is the only way to take it from one of them, as they all have the same.
    pub(super) fn take_memory(&mut self, file: u64) {
        // If it cannot be written, it goes all the same.
        let _ = self.drop_memory(file, true);
    }

    /// `keep`: what programs changed there goes to the file first.
    fn drop_memory(&mut self, file: u64, keep: bool) -> Result<(), Code> {
        let parts = self.trees.mapped.of(file);
        let parts: Vec<_> = parts.map(|(start, part)| (start, part.writable)).collect();
        let mut result = Ok(());
        for (start, writable) in parts {
            if keep && writable {
                result = result.and(self.collect_part(file, start));
            }
            self.trees.mapped.parts.remove(&(file, start));
        }
        result
    }
}

/// Zeros. `ERR_GRANTS_FULL` without memory.
pub(super) fn buffer(len: usize) -> Result<Vec<u8>, Code> {
    let mut data = Vec::new();
    data.try_reserve_exact(len).map_err(|_| ERR_GRANTS_FULL)?;
    data.resize(len, 0);
    Ok(data)
}
