// SPDX-License-Identifier: MIT OR Apache-2.0
//! Everything that the server has, to look at and to search. All of it is fetched at once and searched on this machine, so the
//! server does not learn what somebody looks for or looks at.

use crate::extension::extensions;
use crate::tool::{self, PROTON};
use crate::{Disk, Error, Kind, PROCESSOR, Packages, Result, Server, VERIFIED, newer};
use alloc::collections::BTreeMap;
use alloc::format;
use alloc::string::String;
use alloc::vec::Vec;
use toren_flatpak::tree::{Entry, entries};
use toren_flatpak::{
    Checksum, Commit, Condenser, LooseFile, Manifest, Summary, app_id, path, seal, whole,
};
use toren_shelf::{Wish, begin, write};

/// The number goes up when a [`Condenser`] writes something else than before.
const KEPT: &str = ".catalogue-1-";
/// The whole list as it was made last, with the time in its first line. The number goes up when more is in it.
const SHELF: &str = ".shelf-2";
const SHELVES: &str = ".shelf";
const MADE: &str = "made ";
const FILE: &str = "appstream.xml";
/// Flathub's has 12 MB packed, and 4 MB when it is short.
const PACKED_MAX: u64 = 128 << 20;
const SHORT_MAX: usize = 96 << 20;
const SMALL: usize = 1 << 20;
const MISSING: Error = Error::Repository(toren_flatpak::Error::Malformed("no catalogue"));

impl<S: Server, D: Disk> Packages<'_, S, D> {
    /// All apps, sorted by id, as [`toren_shelf`] reads them. Fetches what is new since the last time.
    pub fn shelf(&mut self) -> Result<String> {
        let index = self.index()?;
        let list = self.list(&index, "")?;
        let verified = self.list(&index, VERIFIED)?;
        let list = Summary::parse(&list.0, &list.1)?;
        let texts = list.find(&format!("appstream2/{PROCESSOR}"))?;
        let catalogue = self.catalogue(&texts.ok_or(MISSING)?.commit)?;
        let mut known: Vec<_> = toren_shelf::apps(whole(&catalogue)?).collect();
        known.sort_unstable_by_key(|about| about.id);
        let mut ids = Vec::new();
        for app in Summary::parse(&verified.0, &verified.1)?.apps()? {
            ids.extend(app_id(app?.name));
        }
        ids.sort_unstable();
        let mut apps = Vec::new();
        let mut runtimes = BTreeMap::new();
        let proton = tool::full_name(PROTON);
        for app in list.apps()? {
            let app = app?;
            if let Some(id) = app_id(app.name) {
                apps.push((id, app));
            } else if app.name == proton {
                apps.push((PROTON, app));
            } else if let Some(name) = app.name.strip_prefix("runtime/") {
                runtimes.insert(name, (app.installed, app.download));
            }
        }
        apps.sort_unstable_by_key(|(id, _)| *id);

        let mut out = String::new();
        for (id, app) in &apps {
            begin(&mut out, id);
            if ids.binary_search(id).is_ok() {
                out.push_str(&format!("{}\n", toren_shelf::VERIFIED));
            }
            let manifest = Manifest::new(app.manifest);
            let (mut size, mut download) = (app.installed, app.download);
            for part in extensions(id, manifest) {
                let name = part.name.strip_prefix("runtime/").unwrap_or_default();
                if let Some((more, packed)) = runtimes.get(name) {
                    size = size.saturating_add(*more);
                    download = download.saturating_add(*packed);
                }
            }
            write(&mut out, toren_shelf::SIZE, size);
            write(&mut out, toren_shelf::DOWNLOAD, download);
            if let Some(why) = app.end_of_life {
                write(&mut out, toren_shelf::OVER, why);
            }
            if manifest.get("Extra Data", "uri").is_some() {
                out.push_str(&format!("{}\n", toren_shelf::INCOMPLETE));
            }
            if let Some(name) = tool::runtime_of(id, manifest) {
                let (size, download) = runtimes.get(name).copied().unwrap_or_default();
                write(&mut out, toren_shelf::RUNTIME, name);
                write(&mut out, toren_shelf::RUNTIME_SIZE, size);
                write(&mut out, toren_shelf::RUNTIME_DOWNLOAD, download);
            }
            for wish in wishes(manifest) {
                write(&mut out, toren_shelf::ASKS, wish.key());
            }
            let about = known.binary_search_by_key(id, |about| about.id);
            if let Some(about) = about.ok().and_then(|at| known.get(at)) {
                out.push_str(about.lines());
            }
            if *id == PROTON {
                out.push_str(tool::ABOUT_PROTON);
            }
        }
        let kept = seal(format!("{MADE}{}\n{out}", self.now));
        self.replace(SHELVES, SHELF, kept.as_bytes())?;
        Ok(out)
    }

    /// What [`Self::shelf`] said last, and when, in seconds since 1970. It asks nobody.
    pub fn kept_shelf(&mut self) -> Result<Option<(u64, String)>> {
        let root = self.disk.root();
        let Some(file) = self.disk.lookup(root, SHELF)? else {
            return Ok(None);
        };
        let kept = self.disk.read(file, SHORT_MAX)?;
        let read = || {
            let (made, apps) = whole(&kept).ok()?.strip_prefix(MADE)?.split_once('\n')?;
            Some((made.parse().ok()?, apps.into()))
        };
        Ok(read())
    }

    /// The installed apps in the same form, and which are older than what the last list has.
    pub fn installed_shelf(&mut self) -> Result<String> {
        let mut out = String::new();
        let list = self.kept_list()?;
        for app in self.installed()? {
            begin(&mut out, &app.id);
            write(&mut out, toren_shelf::VERSION, &app.version);
            write(&mut out, toren_shelf::RUNTIME, &app.runtime);
            let bytes = list.as_ref().map(|list| newer(list, &app)).transpose()?;
            if let Some(new) = bytes.flatten() {
                write(&mut out, toren_shelf::OUTDATED, new.bytes);
                if new.is_only_language {
                    out.push_str(&format!("{}\n", toren_shelf::ONLY_LANGUAGE));
                }
            }
        }
        Ok(out)
    }

    /// Writes a file in the place of those whose names begin with `front`.
    pub(crate) fn replace(&mut self, front: &str, name: &str, data: &[u8]) -> Result<()> {
        let root = self.disk.root();
        for (old, _) in self.disk.list(root)? {
            if old.starts_with(front) {
                self.disk.remove(root, &old)?;
            }
        }
        let file = self.disk.create(root, name, Kind::File(false))?;
        self.disk.write(file, 0, data)
    }

    fn catalogue(&mut self, commit: &Checksum) -> Result<Vec<u8>> {
        let name = format!("{KEPT}{commit}");
        let root = self.disk.root();
        if let Some(file) = self.disk.lookup(root, &name)? {
            let kept = self.disk.read(file, SHORT_MAX)?;
            // Else it was not written whole, and is fetched again.
            if whole(&kept).is_ok() {
                return Ok(kept);
            }
        }
        let short = self.fetch_catalogue(commit)?.into_bytes();
        self.replace(".catalogue-", &name, &short)?;
        Ok(short)
    }

    /// What the version that `commit` is has in its top folder.
    pub(crate) fn top(&mut self, commit: &Checksum) -> Result<Vec<(String, Entry)>> {
        let data = self.whole(&path::commit(commit), SMALL)?;
        self.names(&Commit::parse(commit, &data)?.root)
    }

    /// What is in one folder.
    pub(crate) fn names(&mut self, folder: &Checksum) -> Result<Vec<(String, Entry)>> {
        let data = self.whole(&path::names(folder), SMALL)?;
        let names = entries(folder, &data)?.into_iter();
        Ok(names.map(|(name, entry)| (name.into(), entry)).collect())
    }

    /// Which version the kept catalogue is.
    pub(crate) fn catalogue_kept(&mut self) -> Result<Option<Checksum>> {
        let root = self.disk.root();
        let names = self.disk.list(root)?;
        let mut kept = names.iter().filter_map(|(name, _)| name.strip_prefix(KEPT));
        Ok(kept.find_map(Checksum::from_text))
    }

    /// One file of the version that `commit` is. The rest of it is 80 MB of pictures.
    fn fetch_catalogue(&mut self, commit: &Checksum) -> Result<String> {
        let top = self.top(commit)?;
        let Some((_, Entry::File(checksum))) = top.into_iter().find(|(name, _)| name == FILE)
        else {
            return Err(MISSING);
        };
        let mut file = LooseFile::new(checksum);
        let mut condenser = Condenser::default();
        let path = path::loose(&checksum);
        self.server.get(&path, PACKED_MAX, &mut |piece| {
            Ok(file.push(piece, |data| condenser.push(data))?)
        })?;
        file.finish()?;
        Ok(condenser.finish()?)
    }
}

/// What the app asks for that Toren gives or that the user should know of.
pub(crate) fn wishes(manifest: Manifest<'_>) -> impl Iterator<Item = Wish> {
    let has = move |key: &str, what: &str| manifest.list("Context", key).any(|w| w == what);
    let asks = move |wish: &Wish| match wish {
        Wish::Network => has("shared", "network"),
        Wish::Files => manifest.list("Context", "filesystems").any(is_users),
        // `fallback-x11` is for where there is nothing else.
        Wish::X11 => has("sockets", "x11") && !has("sockets", "wayland"),
        Wish::Devices => manifest.list("Context", "devices").any(|d| d != "dri"),
        Wish::SystemBus => {
            has("sockets", "system-bus") || manifest.has_heading("System Bus Policy")
        }
    };
    Wish::ALL.into_iter().filter(asks)
}

/// Whether a folder that is asked for has the user's own files: not the settings of the desktop, sockets and the like.
fn is_users(folder: &str) -> bool {
    const USERS: [&str; 14] = [
        "home",
        "host",
        "~",
        "xdg-desktop",
        "xdg-documents",
        "xdg-download",
        "xdg-music",
        "xdg-pictures",
        "xdg-public-share",
        "xdg-templates",
        "xdg-videos",
        "/media",
        "/mnt",
        "/run/media",
    ];
    USERS.iter().any(|own| folder.starts_with(own))
}
