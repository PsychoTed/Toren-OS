// SPDX-License-Identifier: MIT OR Apache-2.0
//! Apps that the user has asked for before there was a network, as when Toren was installed. Each is a file with the
//! app's id as its name, so one is there or is not, whenever the power goes. In it is the user's language, if it is known.

use crate::{Disk, Kind, Packages, Result, Server};
use alloc::string::String;
use alloc::vec::Vec;
use toren_flatpak::is_name;

const WANTED: &str = ".wanted";
const LANGUAGE_MAX: usize = 3;

impl<S: Server, D: Disk> Packages<'_, S, D> {
    pub fn want(&mut self, id: &str) -> Result<()> {
        let folder = self.folder(&[WANTED])?;
        if self.disk.lookup(folder, id)?.is_none() {
            let file = self.disk.create(folder, id, Kind::File(false))?;
            if !self.language.is_empty() {
                self.disk.write(file, 0, self.language.as_bytes())?;
            }
        }
        self.disk.save()
    }

    /// Every app that is still to come, and the language that it is wanted in, or nothing. It asks nobody.
    pub fn still_wanted(&mut self) -> Result<Vec<(String, String)>> {
        let root = self.disk.root();
        let Some(folder) = self.disk.lookup(root, WANTED)? else {
            return Ok(Vec::new());
        };
        let mut names = self.disk.list(folder)?;
        names.retain(|(id, _)| is_name(id));
        let mut all = Vec::new();
        for (id, _) in names {
            let Some(file) = self.disk.lookup(folder, &id)? else {
                continue;
            };
            // It becomes the name of a folder.
            let language =
                String::from_utf8(self.disk.read(file, LANGUAGE_MAX).unwrap_or_default());
            let mut language = language.unwrap_or_default();
            if !language.bytes().all(|b| b.is_ascii_lowercase()) {
                language.clear();
            }
            all.push((id, language));
        }
        Ok(all)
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
