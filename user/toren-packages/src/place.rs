// SPDX-License-Identifier: MIT OR Apache-2.0
//! What is done with folders in `/apps`.

use crate::{APPS, Disk, Kind, Node, OLD, Packages, RUNTIMES, Result, Server, runtime};
use alloc::format;
use alloc::string::String;
use alloc::vec::Vec;

impl<S: Server, D: Disk> Packages<'_, S, D> {
    /// The folder `name` in the one at `place`, if both are there.
    pub(crate) fn find_folder(&mut self, place: &[&str], name: &str) -> Result<Option<Node>> {
        let mut folder = self.disk.root();
        for part in place {
            let Some(next) = self.disk.lookup(folder, part)? else {
                return Ok(None);
            };
            folder = next;
        }
        self.disk.lookup(folder, name)
    }

    /// The folder at `place`, made if it is not there.
    pub(crate) fn folder(&mut self, place: &[&str]) -> Result<Node> {
        let mut folder = self.disk.root();
        for part in place {
            folder = match self.disk.lookup(folder, part)? {
                Some(next) => next,
                None => self.disk.create(folder, part, Kind::Folder)?,
            };
        }
        Ok(folder)
    }

    /// Removes the versions at `place` other than `version`.
    pub(crate) fn keep_only(&mut self, place: &[&str], version: &str) -> Result<()> {
        let folder = self.folder(place)?;
        for (name, _) in self.disk.list(folder)? {
            if name != version {
                self.discard(place, &name)?;
            }
        }
        Ok(())
    }

    pub(crate) fn remove_unused_runtimes(&mut self) -> Result<()> {
        let apps = self.installed()?;
        let used: Vec<_> = apps
            .iter()
            .flat_map(|app| [Some(&*app.runtime), app.driver.strip_prefix("runtime/")])
            .filter_map(|name| runtime(name?))
            .collect();
        let runtimes = self.folder(&[RUNTIMES])?;
        for (id, _) in self.disk.list(runtimes)? {
            let folder = self.folder(&[RUNTIMES, &id])?;
            let mut left = 0usize;
            for (branch, _) in self.disk.list(folder)? {
                if used.contains(&(&id, &branch)) {
                    left = left.saturating_add(1);
                } else {
                    self.discard(&[RUNTIMES, &id], &branch)?;
                }
            }
            if left == 0 {
                let runtimes = self.folder(&[RUNTIMES])?;
                self.disk.remove(runtimes, &id)?;
            }
        }
        Ok(())
    }

    /// Takes a folder away. What is in it goes with [`Self::remove_old`].
    pub(crate) fn discard(&mut self, place: &[&str], name: &str) -> Result<()> {
        let old = self.folder(&[OLD])?;
        let names = self.disk.list(old)?;
        let mut number = 0u32;
        let free = loop {
            let free = format!("{number}");
            if !names.iter().any(|(name, _)| *name == free) {
                break free;
            }
            number = number.saturating_add(1);
        };
        let (from, old) = (self.folder(place)?, self.folder(&[OLD])?);
        self.disk.rename(from, name, old, &free)
    }

    /// Removes the files of what was taken away, except where a program that runs has them. It started before they were taken
    /// away: none finds them now.
    fn remove_old(&mut self) -> Result<()> {
        let root = self.disk.root();
        let Some(old) = self.disk.lookup(root, OLD)? else {
            return Ok(());
        };
        let mut is_empty = true;
        for (name, _) in self.disk.list(old)? {
            let folder = self.folder(&[OLD, &name])?;
            if self.disk.is_used(folder)? {
                is_empty = false;
                continue;
            }
            self.empty(&[OLD, &name])?;
            let old = self.folder(&[OLD])?;
            self.disk.remove(old, &name)?;
        }
        if is_empty {
            self.disk.remove(root, OLD)?;
        }
        Ok(())
    }

    /// Removes what is not used any more, and what an earlier command did not finish, unless a new attempt can go on with it.
    /// One that changes something does it itself.
    pub fn clean(&mut self) -> Result<()> {
        self.clean_all(false)
    }

    /// The same, and what a new attempt could go on with too: the user does not want it, or the space is needed.
    pub fn forget(&mut self) -> Result<()> {
        self.clean_all(true)
    }

    fn clean_all(&mut self, all: bool) -> Result<()> {
        self.folder(&[APPS])?;
        self.clean_new(all)?;
        self.remove_old()?;
        self.disk.save()
    }

    /// Removes everything in the folder at `place`.
    pub(crate) fn empty(&mut self, place: &[&str]) -> Result<()> {
        let mut path: Vec<String> = place.iter().map(|p| String::from(*p)).collect();
        loop {
            let parts: Vec<_> = path.iter().map(String::as_str).collect();
            // Looked up again each time, for the disk forgets numbers.
            let folder = self.folder(&parts)?;
            let mut inner = None;
            for (name, is_folder) in self.disk.list(folder)? {
                if is_folder {
                    inner = Some(name);
                } else {
                    self.disk.remove(folder, &name)?;
                }
            }
            if let Some(inner) = inner {
                path.push(inner);
            } else if path.len() == place.len() {
                return Ok(());
            } else if let Some(name) = path.pop() {
                let parts: Vec<_> = path.iter().map(String::as_str).collect();
                let above = self.folder(&parts)?;
                self.disk.remove(above, &name)?;
            }
        }
    }
}
