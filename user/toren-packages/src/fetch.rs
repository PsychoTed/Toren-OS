// SPDX-License-Identifier: MIT OR Apache-2.0
//! Fetches an app or a runtime.
//!
//! The server sends the files under their checksums, and which folder each belongs to is known only when all are there. So
//! they lie beside each other at first, in [`FILES`], and are then moved to their places. That costs no copying.

use crate::kept::Attempt;
use crate::{Disk, Error, Kind, NEW, Node, Packages, Progress, Result, Server, append, version};
use alloc::collections::BTreeMap;
use alloc::format;
use alloc::string::String;
use alloc::vec::Vec;
use toren_flatpak::delta::{Delta, Loose, Object, Part};
use toren_flatpak::tree::{Entry, walk};
use toren_flatpak::{App, Checksum, Commit, LooseFile, path};

pub(crate) const FILES: &str = "files";
pub(crate) const TREE: &str = "tree";
/// The first file of a delta, which can have small parts in it.
pub(crate) const FIRST_MAX: usize = 64 << 20;
/// The size that a delta says of a file by itself is not always right: the server can have packed the file again since, and
/// then it can be longer (one of Wine's is, by 168 bytes). So the limit is what it has unpacked, and this: the header, and 5
/// bytes for every 16 KiB that do not get smaller, up to 3 GB.
const PACKING_MAX: u64 = 1 << 20;
/// As much of `whole` as `done` is of `all`, which a server says and need not be true.
fn part_of(whole: u64, done: u64, all: u64) -> u64 {
    let product = u128::from(whole).saturating_mul(done.min(all).into());
    let part = product.checked_div(all.into());
    part.and_then(|part| part.try_into().ok()).unwrap_or(whole)
}

const MISSING: Error = Error::Repository(toren_flatpak::Error::Malformed("a file is missing"));

/// The file that is fetched after the part `number`, and how long it is at most.
fn after(delta: &Delta<'_>, commit: &Checksum, number: usize) -> Result<Option<(String, u64)>> {
    for (number, part) in delta
        .parts
        .iter()
        .enumerate()
        .skip(number.saturating_add(1))
    {
        let path = path::part(commit, number);
        if delta.enclosed(&path)?.is_none() {
            return Ok(Some((path, part.size)));
        }
    }
    let first = delta.loose.first();
    Ok(first.map(|file| (path::loose(&file.checksum), most_of(file))))
}

fn most_of(file: &Loose) -> u64 {
    file.size.max(file.unpacked).saturating_add(PACKING_MAX)
}

/// What came, besides the files.
#[derive(Default)]
pub(crate) struct Came {
    pub folders: BTreeMap<Checksum, Vec<u8>>,
    pub links: BTreeMap<Checksum, String>,
    bytes: u64,
}

impl<S: Server, D: Disk> Packages<'_, S, D> {
    /// Fetches the version that `app` names, checks it and moves it to `place`.
    pub(crate) fn fetch(
        &mut self,
        app: &App<'_>,
        place: &[&str],
        show: &mut dyn FnMut(Progress<'_>),
    ) -> Result<()> {
        let new = self.fetch_new(app, show)?;
        let new = self.folder(&[NEW, &new])?;
        let to = self.folder(place)?;
        self.disk.rename(new, TREE, to, &version(&app.commit))?;
        self.disk.save()
    }

    /// Fetches the version that `app` names and checks it. All of it is then in [`TREE`], in the folder of [`NEW`] that it gives
    /// back, and on the disk.
    pub(crate) fn fetch_new(
        &mut self,
        app: &App<'_>,
        show: &mut dyn FnMut(Progress<'_>),
    ) -> Result<String> {
        let first = self.whole(&path::delta(&app.commit), FIRST_MAX)?;
        let delta = Delta::parse(&app.commit, &first)?;
        let commit = Commit::parse(&app.commit, delta.commit)?;
        if !commit.is_for(app.name)? || commit.manifest()? != app.manifest {
            return Err(Error::Repository(toren_flatpak::Error::Checksum));
        }
        let sizes = delta.parts.iter().map(|p| p.size);
        let sizes = sizes.chain(delta.loose.iter().map(|l| l.size));
        show(Progress::Begins {
            name: app.name,
            bytes: sizes.fold(0, u64::saturating_add),
        });
        if let Some(why) = app.end_of_life {
            show(Progress::EndOfLife {
                name: app.name,
                why,
            });
        }

        let (mut attempt, mut came) = self.take_up(&version(&app.commit), Checksum::of(&first))?;
        if attempt.done > 0 {
            let sizes = delta.parts.iter().map(|p| p.size);
            let sizes = sizes.chain(delta.loose.iter().map(|l| l.size));
            came.bytes = sizes.take(attempt.done).fold(0, u64::saturating_add);
            show(Progress::Done(came.bytes));
        }
        let fetched = self.fetch_rest(&delta, &app.commit, &mut attempt, &mut came, show);
        if let Err(error) = fetched {
            // Else the next attempt begins after the last time, or at nothing.
            let _ = self.keep(&mut attempt);
            return Err(error);
        }
        let new = attempt.new;
        self.put_in_folders(&new, &commit.root, &came)?;
        let files = self.folder(&[NEW, &new, FILES])?;
        // Files that no folder names, which an honest repository does not send.
        for (name, _) in self.disk.list(files)? {
            self.disk.remove(files, &name)?;
        }
        let folder = self.folder(&[NEW, &new])?;
        self.disk.remove(folder, FILES)?;
        self.drop_records(&new)?;
        self.disk.save()?;
        Ok(new)
    }

    /// Fetches every file of the delta that did not come yet.
    fn fetch_rest(
        &mut self,
        delta: &Delta<'_>,
        commit: &Checksum,
        attempt: &mut Attempt,
        came: &mut Came,
        show: &mut dyn FnMut(Progress<'_>),
    ) -> Result<()> {
        let parts = delta.parts.iter().enumerate();
        for (number, part) in parts.skip(attempt.done) {
            let data = self.fetch_part(delta, commit, number, part, came.bytes, show)?;
            if let Some((path, most)) = after(delta, commit, number)? {
                self.server.ahead(&path, most);
            }
            self.write_part(part, &data, attempt, came, show)?;
            if attempt.came_whole(part.size) {
                self.keep(attempt)?;
            }
        }
        let done = attempt.done.saturating_sub(delta.parts.len());
        for file in delta.loose.iter().skip(done) {
            let most = most_of(file);
            // It can also come while what came before is written.
            self.server.ahead(&path::loose(&file.checksum), most);
            let done = came.bytes.saturating_add(file.size);
            if let Err(error) = self.fetch_loose(&attempt.new, &file.checksum, most, came, show) {
                // It can be most of the app, and is worth nothing.
                if let Ok(files) = self.folder(&[NEW, &attempt.new, FILES]) {
                    let _ = self.disk.remove(files, &format!("{}", file.checksum));
                }
                return Err(error);
            }
            came.bytes = done;
            show(Progress::Done(done));
            match came.links.get(&file.checksum) {
                Some(target) => attempt.has_link(&file.checksum, target)?,
                None => attempt.has_file(&file.checksum)?,
            }
            if attempt.came_whole(file.size) {
                self.keep(attempt)?;
            }
        }
        Ok(())
    }

    fn fetch_part(
        &mut self,
        delta: &Delta<'_>,
        commit: &Checksum,
        number: usize,
        part: &Part<'_>,
        before: u64,
        show: &mut dyn FnMut(Progress<'_>),
    ) -> Result<Vec<u8>> {
        // To write it takes as long as to fetch it, or much longer on a USB stick. So each is half of it for the user.
        self.part(delta, commit, number, part.size, &mut |bytes| {
            show(Progress::Done(before.saturating_add(bytes / 2)));
        })
    }

    fn write_part(
        &mut self,
        part: &Part<'_>,
        data: &[u8],
        attempt: &mut Attempt,
        came: &mut Came,
        show: &mut dyn FnMut(Progress<'_>),
    ) -> Result<()> {
        let before = came.bytes;
        let half = part.size / 2;
        let mut stored = 0u64;
        let files = self.folder(&[NEW, &attempt.new, FILES])?;
        let mut failed = None;
        let opened = part.open(data, |checksum, object| {
            if let Object::File(_, content) = &object {
                stored = stored.saturating_add(content.len() as u64);
            }
            self.store(files, checksum, object, attempt, came)
                .map_err(|error| {
                    failed = Some(error);
                    toren_flatpak::Error::Unsupported("the disk")
                })?;
            let written = part_of(half, stored, part.unpacked);
            show(Progress::Done(
                before.saturating_add(half).saturating_add(written),
            ));
            Ok(())
        });
        if let Some(error) = failed {
            return Err(error);
        }
        opened?;
        came.bytes = before.saturating_add(part.size);
        show(Progress::Done(came.bytes));
        Ok(())
    }

    /// The file with one part of a delta, which can be in the first file.
    pub(crate) fn part(
        &mut self,
        delta: &Delta<'_>,
        commit: &Checksum,
        number: usize,
        size: u64,
        show: &mut dyn FnMut(u64),
    ) -> Result<Vec<u8>> {
        let path = path::part(commit, number);
        if let Some(data) = delta.enclosed(&path)? {
            return Ok(data.into_owned());
        }
        let mut data = Vec::new();
        self.server.get(&path, size, &mut |piece| {
            append(&mut data, piece)?;
            show(data.len() as u64);
            Ok(())
        })?;
        Ok(data)
    }

    fn store(
        &mut self,
        files: Node,
        checksum: Checksum,
        object: Object<'_>,
        attempt: &mut Attempt,
        came: &mut Came,
    ) -> Result<()> {
        match object {
            Object::Metadata(_, data) => {
                attempt.has_folder(&checksum, data)?;
                came.folders.insert(checksum, data.to_vec());
            }
            Object::File(info, content) => {
                if let Some(link) = info.link {
                    attempt.has_link(&checksum, link)?;
                    came.links.insert(checksum, link.into());
                    return Ok(());
                }
                let kind = Kind::File(info.is_executable);
                let file = self.disk.create(files, &format!("{checksum}"), kind)?;
                self.disk.write(file, 0, content)?;
                attempt.has_file(&checksum)?;
            }
        }
        Ok(())
    }

    /// A large file by itself. It goes to the disk as it comes, and is worth nothing until its end is right.
    /// It has at most `most` bytes.
    pub(crate) fn fetch_loose(
        &mut self,
        new: &str,
        checksum: &Checksum,
        most: u64,
        came: &mut Came,
        show: &mut dyn FnMut(Progress<'_>),
    ) -> Result<()> {
        let files = self.folder(&[NEW, new, FILES])?;
        let name = format!("{checksum}");
        let node = self.disk.create(files, &name, Kind::File(false))?;
        let mut file = LooseFile::new(*checksum);
        let mut at = 0u64;
        let disk = &mut self.disk;
        self.server
            .get(&path::loose(checksum), most, &mut |piece| {
                let mut failed = None;
                let pushed = file.push(piece, |data| {
                    let written = disk.write(node, at, data);
                    at = at.saturating_add(data.len() as u64);
                    written.map_err(|error| {
                        failed = Some(error);
                        toren_flatpak::Error::Unsupported("the disk")
                    })
                });
                came.bytes = came.bytes.saturating_add(piece.len() as u64);
                show(Progress::Done(came.bytes));
                match failed {
                    Some(error) => Err(error),
                    None => Ok(pushed?),
                }
            })?;
        let info = file.finish()?;
        if let Some(link) = info.link {
            came.links.insert(*checksum, link.into());
            return self.disk.remove(files, &name);
        }
        if info.is_executable {
            self.disk.make_program(node)?;
        }
        Ok(())
    }

    /// Makes the folders and moves everything into them.
    pub(crate) fn put_in_folders(&mut self, new: &str, root: &Checksum, came: &Came) -> Result<()> {
        let folder = |checksum: &Checksum| came.folders.get(checksum).map(Vec::as_slice);
        // Several files with the same content are one file with several names.
        let mut left: BTreeMap<Checksum, usize> = BTreeMap::new();
        walk(root, folder, |_, entry| {
            if let Entry::File(checksum) = entry {
                let count = left.entry(checksum).or_default();
                *count = count.saturating_add(1);
            }
            Ok(())
        })?;
        self.folder(&[NEW, new, TREE])?;
        // The folder that the last entry was in.
        let mut last = None;
        let mut failed = None;
        let walked = walk(root, folder, |path, entry| {
            self.put(new, path, entry, came, &mut left, &mut last)
                .map_err(|error| {
                    failed = Some(error);
                    toren_flatpak::Error::Unsupported("the disk")
                })
        });
        match failed {
            Some(error) => Err(error),
            None => Ok(walked?),
        }
    }

    fn put(
        &mut self,
        new: &str,
        path: &str,
        entry: Entry,
        came: &Came,
        left: &mut BTreeMap<Checksum, usize>,
        last: &mut Option<(String, Node)>,
    ) -> Result<()> {
        let (above, name) = path.rsplit_once('/').unwrap_or(("", path));
        let folder = match last {
            Some((path, folder)) if path == above => *folder,
            _ => {
                let mut place = Vec::from([NEW, new, TREE]);
                place.extend(above.split('/').filter(|part| !part.is_empty()));
                let folder = self.folder(&place)?;
                *last = Some((above.into(), folder));
                folder
            }
        };
        let Entry::File(checksum) = entry else {
            return self.disk.create(folder, name, Kind::Folder).map(drop);
        };
        if let Some(target) = came.links.get(&checksum) {
            return self.disk.create_link(folder, name, target);
        }
        let from = format!("{checksum}");
        let files = self.folder(&[NEW, new, FILES])?;
        let count = left.entry(checksum).or_default();
        *count = count.saturating_sub(1);
        if *count == 0 {
            return self.disk.rename(files, &from, folder, name);
        }
        let file = self.disk.lookup(files, &from)?.ok_or(MISSING)?;
        self.disk.add_name(file, folder, name)
    }
}
