// SPDX-License-Identifier: MIT OR Apache-2.0
//! What is done with folders in `/apps`.

use crate::{APPS, Disk, Kind, NEW, Node, Packages, RUNTIMES, Result, Server, runtime};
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
            .filter_map(|app| runtime(&app.runtime))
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

    /// Takes a folder away at once, and then what is in it. Until [`Self::clean`] is through, some of it is in [`NEW`].
    pub(crate) fn discard(&mut self, place: &[&str], name: &str) -> Result<()> {
        let (from, new) = (self.folder(place)?, self.folder(&[NEW])?);
        self.disk.rename(from, name, new, "old")?;
        self.empty(&[NEW, "old"])?;
        let new = self.folder(&[NEW])?;
        self.disk.remove(new, "old")
    }

    /// Removes what an earlier command did not finish. One that changes something does it itself.
    pub fn clean(&mut self) -> Result<()> {
        let root = self.disk.root();
        self.folder(&[APPS])?;
        if self.disk.lookup(root, NEW)?.is_some() {
            self.empty(&[NEW])?;
            self.disk.remove(root, NEW)?;
        }
        self.disk.save()
    }

    /// Removes everything in the folder at `place`.
    fn empty(&mut self, place: &[&str]) -> Result<()> {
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
