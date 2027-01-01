// SPDX-License-Identifier: MIT OR Apache-2.0
//! Fetches what an app and its runtime say in the user's language.
//!
//! Flathub has the translations apart from what they belong to, all languages of one app together, in a runtime of its own
//! whose name ends with [`ENDS`]. The app has a link for each language to where its folder is to come. All languages of a
//! runtime are hundreds of megabytes and one is a few, so only its files are fetched, each by itself.

use crate::fetch::{Came, FILES, TREE};
use crate::{Disk, Error, NEW, Packages, Result, Server, version};
use alloc::collections::BTreeSet;
use alloc::string::{String, ToString};
use alloc::vec::Vec;
use toren_flatpak::tree::{Entry, entries};
use toren_flatpak::{App, Commit, path};

/// What the texts in the programs themselves are in.
const OWN: &str = "en";
pub(crate) const ENDS: &str = ".Locale";
/// Has a link for each language, among folders for what is there already.
const LINKS: [&str; 3] = ["files", "share", "locale"];
/// Where they lead: a folder for each language that was fetched.
const FETCHED: [&str; 4] = ["files", "share", "runtime", "locale"];
const SMALL: usize = 1 << 20;
/// The largest file for Swedish has 2 MB.
const FILE_MAX: u64 = 64 << 20;
/// One language of a large runtime has some 50 folders.
const FOLDERS: usize = 4000;

/// Something that is there without its translation, although there is one.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Untranslated {
    /// `runtime/org.gnome.Calculator.Locale/x86_64/stable`
    pub name: String,
    /// How many languages are in it.
    pub languages: u64,
    /// The folder of the app's or the runtime's version.
    pub(crate) place: Vec<String>,
}

impl Untranslated {
    /// How much there is to fetch, about: the server only says how much all languages are.
    pub(crate) fn bytes(&self, all: &App<'_>) -> u64 {
        all.download.checked_div(self.languages).unwrap_or(0).max(1)
    }
}

impl<S: Server, D: Disk> Packages<'_, S, D> {
    /// Whether the version in the folder `place` could be in the user's language and is not. `name`: of its translations.
    pub(crate) fn untranslated(
        &mut self,
        place: &[&str],
        name: String,
    ) -> Result<Option<Untranslated>> {
        let language = self.language;
        if language == OWN || language.is_empty() {
            return Ok(None);
        }
        // Many apps have empty folders for them.
        if let Some(there) = self.find_folder(&[place, &FETCHED].concat(), language)?
            && !self.disk.list(there)?.is_empty()
        {
            return Ok(None);
        }
        let [above @ .., last] = LINKS;
        let Some(links) = self.find_folder(&[place, &above].concat(), last)? else {
            return Ok(None);
        };
        let mut links = self.disk.list(links)?;
        links.retain(|(_, is_folder)| !is_folder);
        if !links.iter().any(|(name, _)| name == language) {
            return Ok(None);
        }
        Ok(Some(Untranslated {
            name,
            languages: links.len() as u64,
            place: place.iter().map(ToString::to_string).collect(),
        }))
    }

    /// Fetches the user's language out of `all`. It is in its place when all of it is there and on the disk. `false`: it is not
    /// among them.
    pub(crate) fn translate(&mut self, what: &Untranslated, all: &App<'_>) -> Result<bool> {
        let language = self.language;
        let data = self.whole(&path::commit(&all.commit), SMALL)?;
        let commit = Commit::parse(&all.commit, &data)?;
        if !commit.is_for(all.name)? {
            return Err(Error::Repository(toren_flatpak::Error::Checksum));
        }
        let mut root = commit.root;
        for name in ["files", language] {
            let inner = self.names(&root)?.into_iter().find(|(n, _)| n == name);
            let Some((_, Entry::Folder(inner))) = inner else {
                return Ok(false);
            };
            root = inner;
        }

        let mut came = Came::default();
        let mut files = BTreeSet::new();
        let mut ahead = Vec::from([root]);
        while let Some(folder) = ahead.pop() {
            if came.folders.contains_key(&folder) {
                continue;
            }
            if came.folders.len() == FOLDERS {
                return Err(Error::Repository(toren_flatpak::Error::TooLarge));
            }
            let data = self.whole(&path::names(&folder), SMALL)?;
            for (_, entry) in entries(&folder, &data)? {
                match entry {
                    Entry::Folder(inner) => ahead.push(inner),
                    Entry::File(file) => {
                        files.insert(file);
                    }
                }
            }
            came.folders.insert(folder, data);
        }
        let new = version(&all.commit);
        self.drop_new(&new)?;
        self.folder(&[NEW, &new, FILES])?;
        for file in &files {
            self.fetch_loose(&new, file, FILE_MAX, &mut came, &mut |_| ())?;
        }
        self.put_in_folders(&new, &root, &came)?;
        self.disk.save()?;

        let place: Vec<_> = what.place.iter().map(String::as_str).collect();
        let to = self.folder(&[&place[..], &FETCHED].concat())?;
        if self.disk.lookup(to, language)?.is_some() {
            // Empty, or it would not be fetched.
            self.disk.remove(to, language)?;
        }
        let from = self.folder(&[NEW, &new])?;
        self.disk.rename(from, TREE, to, language)?;
        self.disk.save()?;
        Ok(true)
    }
}
