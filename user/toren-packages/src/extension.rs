// SPDX-License-Identifier: MIT OR Apache-2.0
//! Parts of an app that Flathub has apart from it, such as what Wine runs .NET programs with. The app names them, each with
//! the folder that it looks for it in.

use crate::fetch::{FILES, TREE};
use crate::language::ENDS;
use crate::{APPS, Disk, NEW, Packages, Progress, Result, Server, tool, version};
use alloc::format;
use alloc::string::String;
use alloc::vec::Vec;
use toren_flatpak::{App, Manifest, PROCESSOR, Summary, is_name};

/// Beside the app's `files`: `<id>/<version>/metadata` for each part that is among them.
const EXTENSIONS: &str = "extensions";

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Extension {
    /// `runtime/org.winehq.Wine.mono-user/x86_64/stable`
    pub name: String,
    /// The one that is there, or nothing.
    pub version: String,
    id: String,
    /// Where it belongs, in the app's `files`.
    folder: Vec<String>,
}

impl Extension {
    /// One that is not there yet.
    pub(crate) fn new(id: &str, branch: &str, folder: &[&str]) -> Self {
        Extension {
            name: format!("runtime/{id}/{PROCESSOR}/{branch}"),
            version: String::new(),
            id: id.into(),
            folder: folder.iter().copied().map(String::from).collect(),
        }
    }
}

/// What `manifest` says that belongs to its app always. Not what only some computers need, what the app must be told to look
/// for, and what has only names for other parts: Toren does not do that. Translations come as [`crate::Untranslated`].
pub(crate) fn extensions<'a>(
    app: &str,
    manifest: Manifest<'a>,
) -> impl Iterator<Item = Extension> + use<'a> {
    let own = manifest.headings().filter_map(move |heading| {
        let id = heading.strip_prefix("Extension ")?;
        let other = [
            "no-autodownload",
            "subdirectories",
            "locale-subset",
            "download-if",
            "add-ld-path",
        ];
        let says = |key: &&str| {
            let value = manifest.get(heading, key);
            value.is_some_and(|value| value != "false")
        };
        let branch = manifest.get(heading, "version").unwrap_or("stable");
        let folder: Vec<_> = manifest.get(heading, "directory")?.split('/').collect();
        let good = is_name(id) && is_name(branch) && folder.iter().all(|part| is_name(part));
        if !good || id.ends_with(ENDS) || other.iter().any(says) {
            return None;
        }
        Some(Extension::new(id, branch, &folder))
    });
    own.chain(tool::drivers_of(app, manifest))
}

impl<S: Server, D: Disk> Packages<'_, S, D> {
    /// The parts that the app's version `own` says it has, with what is there of them.
    pub(crate) fn extensions_of(
        &mut self,
        id: &str,
        own: &str,
        manifest: Manifest<'_>,
    ) -> Result<Vec<Extension>> {
        let mut found: Vec<_> = extensions(id, manifest).collect();
        for extension in &mut found {
            let place = [APPS, id, own, EXTENSIONS];
            if let Some(kept) = self.find_folder(&place, &extension.id)? {
                let version = self.disk.list(kept)?.into_iter().next();
                extension.version = version.map(|(name, _)| name).unwrap_or_default();
            }
        }
        Ok(found)
    }

    /// Fetches the version of `extension` that `new` names, and puts it among the files of the app's version `own`. If it is
    /// interrupted, it counts as not there.
    pub(crate) fn extend(
        &mut self,
        id: &str,
        own: &str,
        extension: &Extension,
        new: &App<'_>,
        show: &mut dyn FnMut(Progress<'_>),
    ) -> Result<()> {
        let fetched = self.fetch_new(new, show)?;
        let kept = [APPS, id, own, EXTENSIONS, &extension.id];
        self.keep_only(&kept, "")?;

        let mut above = Vec::from([APPS, id, own, FILES]);
        above.extend(extension.folder.iter().map(String::as_str));
        let Some(name) = above.pop() else {
            return Ok(());
        };
        let folder = self.folder(&above)?;
        if self.disk.lookup(folder, name)?.is_some() {
            // An older one, or an empty folder that shows where it belongs.
            self.discard(&above, name)?;
        }
        let (from, to) = (self.folder(&[NEW, &fetched, TREE])?, self.folder(&above)?);
        self.disk.rename(from, FILES, to, name)?;
        let (from, to) = (self.folder(&[NEW, &fetched])?, self.folder(&kept)?);
        self.disk.rename(from, TREE, to, &version(&new.commit))?;
        self.disk.save()
    }
}

/// What there is to fetch of an app's parts, in bytes. `is_new`: the app itself is, and all of them come with it.
pub(crate) fn newer(
    list: &Summary<'_>,
    extensions: &[Extension],
    is_new: bool,
) -> Result<Option<u64>> {
    let mut bytes = None;
    for extension in extensions {
        if let Some(found) = list.find(&extension.name)?
            && (is_new || version(&found.commit) != extension.version)
        {
            bytes = Some(found.download.saturating_add(bytes.unwrap_or(0)));
        }
    }
    Ok(bytes)
}
