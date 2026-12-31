// SPDX-License-Identifier: MIT OR Apache-2.0
//! Apps that the user has asked for before there was a network, as when Toren was installed. Each is an empty file with the
//! app's id as its name, so one is there or is not, whenever the power goes.

use crate::{Disk, Kind, Packages, Result, Server};
use alloc::string::String;
use alloc::vec::Vec;
use toren_flatpak::is_name;

const WANTED: &str = ".wanted";

impl<S: Server, D: Disk> Packages<'_, S, D> {
    pub fn want(&mut self, id: &str) -> Result<()> {
        let folder = self.folder(&[WANTED])?;
        if self.disk.lookup(folder, id)?.is_none() {
            self.disk.create(folder, id, Kind::File(false))?;
        }
        self.disk.save()
    }

    /// Every app that is still to come. It asks nobody.
    pub fn still_wanted(&mut self) -> Result<Vec<String>> {
        let root = self.disk.root();
        let Some(folder) = self.disk.lookup(root, WANTED)? else {
            return Ok(Vec::new());
        };
        let names = self.disk.list(folder)?.into_iter();
        Ok(names.map(|(id, _)| id).filter(|id| is_name(id)).collect())
    }

    /// It came, or the user does not want it any more.
    pub fn not_wanted(&mut self, id: &str) -> Result<()> {
        let folder = self.folder(&[WANTED])?;
        if self.disk.lookup(folder, id)?.is_some() {
            self.disk.remove(folder, id)?;
        }
        self.disk.save()
    }
}
