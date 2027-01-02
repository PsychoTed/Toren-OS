// SPDX-License-Identifier: MIT OR Apache-2.0
//! Installs and removes Linux programs from a Flatpak repository (ADR-0065, step 3), without a network or a disk of its own:
//! the caller has them ([`Server`], [`Disk`]).
//!
//! The disk is the folder `/apps`, and looks like this:
//!
//! | Path | |
//! |---|---|
//! | `linux/<id>/<version>/` | An app: `metadata`, what it says about itself, and `files`, which it sees as `/app` |
//! | `linux/<id>/<version>/extensions/<part>/<version>/` | Which version of a part, that Flathub has apart, is among its files |
//! | `runtimes/<id>/<branch>/<version>/` | What several apps share: `metadata`, and `files`, which they see as `/usr`. What draws with the graphics card is one too, which they see as `/graphics` |
//! | `draw/<id>` | `1` if the app is to have that: the shell writes it, from what the user lets the app do |
//! | `files/share/runtime/locale/<language>/` in both | What they say in the user's language |
//! | `.new/<version>/` | What is being fetched: `files`, by their checksums, `came`, which says what of them is whole, and then `tree`. After an attempt that failed it stays for three days at most, and the next one for the same version goes on from there |
//! | `.old/` | What was removed or replaced. The files go when no program that runs has them any more |
//! | `.list-*`, `.verified-*` | The last lists of apps, by their checksums |
//! | `.catalogue-*` | What people read about the apps ([`toren_flatpak::Condenser`]) |
//! | `.icons-*` | The apps' pictures ([`toren_shelf::icons`]) |
//! | `.shelf-*` | All of it together, as the window of the app library reads it ([`toren_shelf`]) |
//! | `.index` | When the newest index was signed. An older one is refused from then on |
//!
//! A version is the first 16 digits of the commit. An app is moved to its place when all of it is there and on the disk, and
//! a folder for it that is there is therefore whole. The same goes for the folder of a language, which comes after it.
#![cfg_attr(not(test), no_std)]
#![forbid(unsafe_code)]
#![deny(clippy::arithmetic_side_effects, clippy::indexing_slicing)]
#![cfg_attr(test, allow(clippy::arithmetic_side_effects, clippy::indexing_slicing))]

extern crate alloc;

mod extension;
mod fetch;
mod icons;
mod kept;
mod language;
mod place;
mod shelf;
#[cfg(test)]
mod tests;
mod tool;
mod wanted;

use alloc::format;
use alloc::string::String;
use alloc::vec::Vec;
use extension::Extension;
use language::ENDS;
pub use language::Untranslated;
pub use tool::{PROTON, WINE};
use toren_flatpak::{Checksum, Index, Keys, Manifest, PROCESSOR, Summary, is_name, path, unpack};

/// What the name of the list with the verified apps begins with.
const VERIFIED: &str = "verified-";
const APPS: &str = "linux";
const RUNTIMES: &str = "runtimes";
const DRAW: &str = "draw";
const NEW: &str = ".new";
const OLD: &str = ".old";
const INDEX: &str = ".index";
/// What the name of the kept list with all apps begins with.
const LIST: &str = ".list-";
/// The index and its signature have a few KiB, the lists a few MiB.
const INDEX_MAX: usize = 1 << 20;
const LIST_MAX: usize = 32 << 20;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Error {
    /// What [`Server`] says.
    Server(u32),
    /// What [`Disk`] says.
    Disk(u32),
    /// The server sent something that is wrong or that Toren cannot read.
    Repository(toren_flatpak::Error),
    /// The server sent an older index than the last time.
    Old,
    /// There is no such app on the server.
    Unknown,
    NotInstalled,
    /// The app downloads the rest of itself from its maker.
    Incomplete,
    /// The caller's [`Server`] says that the user wants no more of it.
    Stopped,
    /// Bytes that are missing on the disk.
    NoSpace(u64),
    /// There is not enough memory.
    NoMemory,
}

pub type Result<T> = core::result::Result<T, Error>;

impl From<toren_flatpak::Error> for Error {
    fn from(error: toren_flatpak::Error) -> Self {
        match error {
            toren_flatpak::Error::Memory => Error::NoMemory,
            error => Error::Repository(error),
        }
    }
}

/// Where the repository is.
pub trait Server {
    /// Fetches a file, named from the repository's address, and hands out its bytes as they come. More than `most` are an
    /// error.
    fn get(
        &mut self,
        path: &str,
        most: u64,
        give: &mut dyn FnMut(&[u8]) -> Result<()>,
    ) -> Result<()>;

    /// The file that [`Self::get`] is asked for next. A server can begin to fetch it while the last one is written.
    fn ahead(&mut self, _path: &str, _most: u64) {}
}

/// The number of a file or a folder.
pub type Node = u64;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Kind {
    Folder,
    /// Whether it is a program.
    File(bool),
}

/// The folder `/apps`. A number may be forgotten when some thousand others were used since.
pub trait Disk {
    fn root(&self) -> Node;
    fn lookup(&mut self, folder: Node, name: &str) -> Result<Option<Node>>;
    /// The names in a folder, sorted, and whether each is a folder.
    fn list(&mut self, folder: Node) -> Result<Vec<(String, bool)>>;
    /// It is an error if the name is there.
    fn create(&mut self, folder: Node, name: &str, kind: Kind) -> Result<Node>;
    fn create_link(&mut self, folder: Node, name: &str, target: &str) -> Result<()>;
    fn write(&mut self, file: Node, offset: u64, data: &[u8]) -> Result<()>;
    fn read(&mut self, file: Node, most: usize) -> Result<Vec<u8>>;
    fn make_program(&mut self, file: Node) -> Result<()>;
    /// One more name for a file.
    fn add_name(&mut self, file: Node, folder: Node, name: &str) -> Result<()>;
    fn rename(&mut self, from: Node, name: &str, to: Node, new: &str) -> Result<()>;
    /// A file, a link or an empty folder.
    fn remove(&mut self, folder: Node, name: &str) -> Result<()>;
    /// Whether a program that runs has files in the folder.
    fn is_used(&mut self, folder: Node) -> Result<bool>;
    /// Returns when everything until now is on the disk.
    fn save(&mut self) -> Result<()>;
    fn free(&mut self) -> Result<u64>;
    /// One step towards that what was removed is free. Whether there is more to do.
    fn make_room(&mut self) -> Result<bool>;
}

/// There may be more to do as long as somebody else changes something.
const ROOM_STEPS: u32 = 1000;

/// What the user can be shown while it goes on.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Progress<'a> {
    /// Before anything of the app is fetched: whether Flathub knows who publishes it ([`toren_shelf::About::is_verified`]).
    Publisher { id: &'a str, is_verified: bool },
    /// Fetching begins, of an app or of its runtime.
    Begins { name: &'a str, bytes: u64 },
    /// So much of it is fetched and on the disk. What is only fetched counts half.
    Done(u64),
    /// Nobody looks after the app or the runtime any more, and why.
    EndOfLife { name: &'a str, why: &'a str },
}

/// An app that is there.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Installed {
    pub id: String,
    pub version: String,
    /// `org.gnome.Platform/x86_64/51`
    pub runtime: String,
    /// Which one of that is there.
    pub runtime_version: String,
    /// What draws for it with the graphics card, as `runtime/org.freedesktop.Platform.GL.default/x86_64/25.08`, and which one of that is
    /// there. Both are empty for an app that does not have it.
    pub driver: String,
    pub driver_version: String,
    /// What of the app and its runtime is there without the user's language, which the server may have.
    pub untranslated: Vec<Untranslated>,
    /// The app's parts that Flathub has apart from it.
    pub extensions: Vec<Extension>,
}

pub struct Packages<'a, S, D> {
    pub server: S,
    pub disk: D,
    pub keys: &'a Keys,
    /// Seconds since 1970.
    pub now: u64,
    /// Bytes that must stay free besides the content of the files. What the disk itself needs for them comes out of it.
    pub spare: u64,
    /// The user's language, as `sv`. Empty if it is not known.
    pub language: &'a str,
}

impl<S: Server, D: Disk> Packages<'_, S, D> {
    /// Installs the newest version of an app and of its runtime, and removes the older ones. What there is in the user's
    /// language comes too, also for an app that is there. `false`: all of it was there.
    pub fn install(&mut self, id: &str, show: &mut dyn FnMut(Progress<'_>)) -> Result<bool> {
        if !is_name(id) {
            return Err(Error::Unknown);
        }
        let index = self.index()?;
        let (checksum, list) = self.list(&index, "")?;
        let list = Summary::parse(&checksum, &list)?;
        let name = tool::full_name(id);
        let app = list.find(&name)?.ok_or(Error::Unknown)?;
        let manifest = Manifest::new(app.manifest);
        if manifest.get("Extra Data", "uri").is_some() {
            return Err(Error::Incomplete);
        }
        let wanted = tool::runtime_of(id, manifest).and_then(runtime);
        let (base, branch) = wanted.ok_or(BAD)?;
        let runtime_name = format!("runtime/{base}/{PROCESSOR}/{branch}");
        let shared = list.find(&runtime_name)?.ok_or(BAD)?;

        self.clean()?;
        let runtime_place = [RUNTIMES, base, branch];
        let app_place = [APPS, id];
        let mut missing = Vec::new();
        for (app, place) in [(shared, &runtime_place[..]), (app, &app_place)] {
            if self.find_folder(place, &version(&app.commit))?.is_none() {
                missing.push((app, place));
            }
        }
        let driver = match self.draws(id)? {
            true => tool::shared_drivers(Manifest::new(shared.manifest)),
            false => None,
        };
        let driver_place = [RUNTIMES, tool::DRIVERS, driver.unwrap_or_default()];
        let driver = driver.map(tool::drivers_name);
        if let Some(name) = &driver
            && let Some(new) = list.find(name)?
            && self
                .find_folder(&driver_place, &version(&new.commit))?
                .is_none()
        {
            missing.push((new, &driver_place[..]));
        }
        let own = version(&app.commit);
        let mut extensions = Vec::new();
        for extension in self.extensions_of(id, &own, manifest)? {
            if let Some(new) = list.find(&extension.name)?
                && version(&new.commit) != extension.version
            {
                extensions.push((extension, new));
            }
        }
        let needed = missing.iter().map(|(app, _)| app.installed);
        let needed = needed.chain(extensions.iter().map(|(_, new)| new.installed));
        let needed = needed.fold(self.spare, u64::saturating_add);
        if !(missing.is_empty() && extensions.is_empty()) {
            let mut free = self.disk.free()?;
            if needed > free {
                self.forget()?;
                free = self.disk.free()?;
            }
            let mut steps = 0..ROOM_STEPS;
            while needed > free {
                let more = steps.next().is_some() && self.disk.make_room()?;
                free = self.disk.free()?;
                if !more && needed > free {
                    return Err(Error::NoSpace(needed.saturating_sub(free)));
                }
            }
        }
        if missing.iter().any(|(_, place)| *place == app_place) {
            let (checksum, verified) = self.list(&index, VERIFIED)?;
            let is_verified = Summary::parse(&checksum, &verified)?.find(&name)?.is_some();
            show(Progress::Publisher { id, is_verified });
        }
        for (app, place) in &missing {
            self.fetch(app, place, show)?;
        }
        for (app, place) in &missing {
            self.keep_only(place, &version(&app.commit))?;
        }
        self.remove_unused_runtimes()?;
        for (extension, new) in &extensions {
            self.extend(id, &own, extension, new, show)?;
        }
        let mut is_new = !(missing.is_empty() && extensions.is_empty());
        let mut apps = self.installed()?;
        apps.retain(|app| app.id == id);
        for what in apps.iter().flat_map(|app| &app.untranslated) {
            if let Some(all) = list.find(&what.name)? {
                is_new |= self.translate(what, &all)?;
            }
        }
        self.clean()?;
        Ok(is_new)
    }

    /// The installed apps for which the server has something newer, or the user's language. [`Self::install`] fetches it.
    pub fn outdated(&mut self) -> Result<Vec<String>> {
        let index = self.index()?;
        let list = self.list(&index, "")?;
        let mut apps = self.installed()?;
        apps.retain(|app| newer(&list, app).is_ok_and(|new| new.is_some()));
        Ok(apps.into_iter().map(|app| app.id).collect())
    }

    /// Removes an app, and its runtime if no other app needs it. The user's data is elsewhere, and stays.
    pub fn remove(&mut self, id: &str) -> Result<()> {
        if !is_name(id) {
            return Err(Error::NotInstalled);
        }
        self.clean()?;
        let root = self.disk.root();
        let apps = self.disk.lookup(root, APPS)?.ok_or(Error::NotInstalled)?;
        self.disk.lookup(apps, id)?.ok_or(Error::NotInstalled)?;
        self.discard(&[APPS], id)?;
        if let Some(draw) = self.disk.lookup(root, DRAW)?
            && self.disk.lookup(draw, id)?.is_some()
        {
            self.disk.remove(draw, id)?;
        }
        self.remove_unused_runtimes()?;
        self.clean()
    }

    pub fn installed(&mut self) -> Result<Vec<Installed>> {
        let root = self.disk.root();
        let mut found = Vec::new();
        let Some(apps) = self.disk.lookup(root, APPS)? else {
            return Ok(found);
        };
        for (id, _) in self.disk.list(apps)? {
            let versions = match self.find_folder(&[APPS], &id)? {
                Some(app) => self.disk.list(app)?,
                None => continue,
            };
            for (version, _) in versions {
                let manifest = self.manifest_of(&[APPS, &id, &version])?;
                let manifest = Manifest::new(&manifest);
                let extensions = self.extensions_of(&id, &version, manifest)?;
                let runtime = tool::runtime_of(&id, manifest).unwrap_or_default().into();
                let id = id.clone();
                found.push(Installed {
                    id,
                    version,
                    runtime,
                    runtime_version: String::new(),
                    driver: String::new(),
                    driver_version: String::new(),
                    untranslated: Vec::new(),
                    extensions,
                });
            }
        }
        for app in &mut found {
            app.runtime_version = self.version_of(&app.runtime)?;
            let name = format!("runtime/{}{ENDS}/{PROCESSOR}/stable", app.id);
            let own = self.untranslated(&[APPS, &app.id, &app.version], name)?;
            app.untranslated.extend(own);
            if let Some((id, branch)) = runtime(&app.runtime)
                && !app.runtime_version.is_empty()
            {
                let name = format!("runtime/{id}{ENDS}/{PROCESSOR}/{branch}");
                let place = [RUNTIMES, id, branch, &app.runtime_version];
                app.untranslated.extend(self.untranslated(&place, name)?);
                if self.draws(&app.id)? {
                    let manifest = self.manifest_of(&place)?;
                    if let Some(branch) = tool::shared_drivers(Manifest::new(&manifest)) {
                        app.driver_version = self.version_at(tool::DRIVERS, branch)?;
                        app.driver = tool::drivers_name(branch);
                    }
                }
            }
        }
        Ok(found)
    }

    /// Whether the app is to have what draws with the graphics card, or with the processor as if it was one.
    fn draws(&mut self, id: &str) -> Result<bool> {
        if tool::always_draws(id) {
            return Ok(true);
        }
        let Some(file) = self.find_folder(&[DRAW], id)? else {
            return Ok(false);
        };
        Ok(self.disk.read(file, 1)? == b"1")
    }

    fn manifest_of(&mut self, place: &[&str]) -> Result<String> {
        let file = self.find_folder(place, "metadata")?;
        let file = file.ok_or(GONE)?;
        let text = self.disk.read(file, INDEX_MAX)?;
        String::from_utf8(text).map_err(|_| GONE)
    }

    /// The version of a runtime that is there, or nothing.
    fn version_of(&mut self, name: &str) -> Result<String> {
        match runtime(name) {
            Some((id, branch)) => self.version_at(id, branch),
            None => Ok(String::new()),
        }
    }

    fn version_at(&mut self, id: &str, branch: &str) -> Result<String> {
        let Some(folder) = self.find_folder(&[RUNTIMES, id], branch)? else {
            return Ok(String::new());
        };
        let version = self.disk.list(folder)?.into_iter().next();
        Ok(version.map(|(name, _)| name).unwrap_or_default())
    }

    /// The signed index, not older than any before.
    fn index(&mut self) -> Result<Vec<u8>> {
        // The server can put a new one there between the two questions.
        let mut tries = 0;
        loop {
            let index = self.whole(path::INDEX, INDEX_MAX)?;
            let signature = self.whole(path::INDEX_SIGNATURE, INDEX_MAX)?;
            match self.keys.check(&index, &signature, self.now) {
                Ok((_, made)) => {
                    self.not_older(made)?;
                    return Ok(index);
                }
                Err(error) if tries == 2 => return Err(error.into()),
                Err(_) => tries = i32::saturating_add(tries, 1),
            }
        }
    }

    fn not_older(&mut self, made: u64) -> Result<()> {
        let root = self.disk.root();
        if let Some(file) = self.disk.lookup(root, INDEX)? {
            let last = self.disk.read(file, 8)?;
            // Cut short when the power went: as if there was none.
            let last = last.first_chunk().map_or(0, |l| u64::from_le_bytes(*l));
            if made < last {
                return Err(Error::Old);
            }
            if made > last {
                self.disk.write(file, 0, &made.to_le_bytes())?;
            }
            return Ok(());
        }
        let file = self.disk.create(root, INDEX, Kind::File(false))?;
        self.disk.write(file, 0, &made.to_le_bytes())
    }

    /// A list of apps and its checksum: `""` has all, `"verified-"` those whose publisher is known.
    fn list(&mut self, index: &[u8], which: &str) -> Result<(Checksum, Vec<u8>)> {
        let name = format!("{which}{PROCESSOR}");
        let checksum = Index::parse(index)?.list(&name)?;
        let checksum = checksum.ok_or(Error::Repository(toren_flatpak::Error::Malformed(
            "no list for this processor",
        )))?;
        let front = if which.is_empty() { LIST } else { ".verified-" };
        let kept = format!("{front}{checksum}");
        let root = self.disk.root();
        if let Some(file) = self.disk.lookup(root, &kept)? {
            let list = unpack(&self.disk.read(file, LIST_MAX)?);
            // Else it was not written whole, and is fetched again.
            if let Ok(list) = list
                && Checksum::of(&list) == checksum
            {
                return Ok((checksum, list));
            }
        }
        let packed = self.whole(&path::list(&checksum), LIST_MAX)?;
        let list = unpack(&packed)?;
        Summary::parse(&checksum, &list)?;
        self.replace(front, &kept, &packed)?;
        Ok((checksum, list))
    }

    /// The list with all apps as it was fetched last. It asks nobody.
    pub(crate) fn kept_list(&mut self) -> Result<Option<(Checksum, Vec<u8>)>> {
        let root = self.disk.root();
        for (name, _) in self.disk.list(root)? {
            let checksum = name.strip_prefix(LIST).and_then(Checksum::from_text);
            if let Some(checksum) = checksum
                && let Some(file) = self.disk.lookup(root, &name)?
                && let Ok(list) = unpack(&self.disk.read(file, LIST_MAX)?)
                && Checksum::of(&list) == checksum
            {
                return Ok(Some((checksum, list)));
            }
        }
        Ok(None)
    }

    /// A whole file from the server.
    fn whole(&mut self, path: &str, most: usize) -> Result<Vec<u8>> {
        let mut all = Vec::new();
        self.server
            .get(path, most as u64, &mut |piece| append(&mut all, piece))?;
        Ok(all)
    }
}

/// Memory that is not there is the app's trouble, not the end of the service.
fn append(all: &mut Vec<u8>, piece: &[u8]) -> Result<()> {
    all.try_reserve(piece.len()).map_err(|_| Error::NoMemory)?;
    all.extend_from_slice(piece);
    Ok(())
}

/// What there is to fetch for an app that is installed.
pub(crate) struct Newer {
    pub bytes: u64,
    /// The app and what it runs on are the newest, and only the user's language is missing.
    pub is_only_language: bool,
}

/// How much there is to fetch if the list has a newer version of the app, of its parts, of its runtime or of what draws for it, or what one of them lacks in the
/// user's language. One that is no longer in the list stays as it is.
pub(crate) fn newer(list: &(Checksum, Vec<u8>), app: &Installed) -> Result<Option<Newer>> {
    let list = Summary::parse(&list.0, &list.1)?;
    let app_name = tool::full_name(&app.id);
    let is_new = list
        .find(&app_name)?
        .is_some_and(|new| version(&new.commit) != app.version);
    let mut bytes = extension::newer(&list, &app.extensions, is_new)?;
    for (name, own) in [
        (app_name, &app.version),
        (format!("runtime/{}", app.runtime), &app.runtime_version),
        (app.driver.clone(), &app.driver_version),
    ] {
        if let Some(found) = list.find(&name)?
            && version(&found.commit) != *own
        {
            bytes = Some(found.download.saturating_add(bytes.unwrap_or(0)));
        }
    }
    let is_only_language = bytes.is_none();
    for what in &app.untranslated {
        if let Some(all) = list.find(&what.name)? {
            bytes = Some(what.bytes(&all).saturating_add(bytes.unwrap_or(0)));
        }
    }
    Ok(bytes.map(|bytes| Newer {
        bytes,
        is_only_language,
    }))
}

const BAD: Error = Error::Repository(toren_flatpak::Error::Malformed("runtime"));
/// Something that was there a moment ago.
const GONE: Error = Error::Disk(0);

/// How an app's folder is called.
fn version(commit: &Checksum) -> String {
    let mut text = format!("{commit}");
    text.truncate(16);
    text
}

/// The id and the branch in `org.gnome.Platform/x86_64/51`.
fn runtime(text: &str) -> Option<(&str, &str)> {
    let mut parts = text.split('/');
    let (id, processor, branch) = (parts.next()?, parts.next()?, parts.next()?);
    let good = parts.next().is_none() && processor == PROCESSOR && is_name(id) && is_name(branch);
    good.then_some((id, branch))
}
