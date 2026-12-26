// SPDX-License-Identifier: MIT OR Apache-2.0
//! The apps' pictures, all of them. Fetching the picture of what somebody looks at would tell the server what that is.
//!
//! The first time they come in the delta of the whole catalogue: three files (39 MB, with larger pictures and the texts) instead
//! of 3,400. After that only those that are new are fetched, each by itself. Which those are says how old the last ones are,
//! and nothing about the user.

use crate::fetch::FIRST_MAX;
use crate::{Disk, Error, Packages, Result, Server};
use alloc::collections::{BTreeMap, BTreeSet};
use alloc::format;
use alloc::string::String;
use alloc::vec::Vec;
use toren_flatpak::delta::{Delta, Object};
use toren_flatpak::tree::Entry;
use toren_flatpak::{Checksum, LooseFile, path};
use toren_shelf::icons::{FRONT, head, icons, pack};

const KEPT: &str = ".icons-1-";
/// The rest of the name when some could not be fetched. The next time goes on with them.
const PART: &str = "part";
/// 64 x 64 points.
const FOLDERS: [&str; 2] = ["icons", "64x64"];
const END: &str = ".png";
/// Flathub's largest has 20 KB, and all together 12 MB. One that is larger is left out.
const ICON_MAX: u64 = 128 << 10;
/// The window has a place for so much.
pub const ALL_MAX: usize = 48 << 20;
/// So many are fetched one by one at most, each time.
const FEW: usize = 200;

type Icons = BTreeMap<Checksum, Vec<u8>>;

impl<S: Server, D: Disk> Packages<'_, S, D> {
    /// The pictures as they were fetched last ([`toren_shelf::icons`]). It asks nobody.
    pub fn kept_icons(&mut self) -> Result<Option<Vec<u8>>> {
        Ok(self.last_icons()?.map(|(_, icons)| icons))
    }

    /// Whether the last ones belong to the kept catalogue. It does not read them.
    pub fn has_all_icons(&mut self) -> Result<bool> {
        let Some(commit) = self.catalogue_kept()? else {
            return Ok(true);
        };
        let root = self.disk.root();
        let name = format!("{KEPT}{commit}");
        Ok(self.disk.lookup(root, &name)?.is_some())
    }

    /// Those that belong to the kept catalogue, if there are others than [`Self::kept_icons`]. `show` hears how many bytes have
    /// come, of how many.
    pub fn icons(&mut self, show: &mut dyn FnMut(u64, u64)) -> Result<Option<Vec<u8>>> {
        self.fetch_icons(FEW, show)
    }

    pub(crate) fn fetch_icons(
        &mut self,
        few: usize,
        show: &mut dyn FnMut(u64, u64),
    ) -> Result<Option<Vec<u8>>> {
        let Some(commit) = self.catalogue_kept()? else {
            return Ok(None);
        };
        let (name, kept) = self.last_icons()?.unwrap_or_default();
        let whole = format!("{commit}");
        if name == whole {
            return Ok(None);
        }
        let wanted = self.wanted(&commit)?;
        let last = parse(&kept).unwrap_or_default();
        let mut have: BTreeMap<_, _> = last
            .iter()
            .filter_map(|icon| Some((icon.checksum.clone(), kept.get(icon.place.clone())?)))
            .collect();
        let mut missing: BTreeSet<Checksum> = wanted
            .values()
            .filter(|checksum| !have.contains_key(&format!("{checksum}")))
            .copied()
            .collect();

        let mut new = Icons::new();
        if missing.len() > few {
            let result = self.take_from_delta(&commit, &mut missing, &mut new, show);
            if result == Err(Error::Stopped) {
                return Err(Error::Stopped);
            }
            // After another error, those that did not come are still missing.
        }
        for checksum in missing.iter().copied().take(few).collect::<Vec<_>>() {
            match self.one(&checksum) {
                Ok(icon) => new.insert(checksum, icon),
                Err(Error::Stopped) => return Err(Error::Stopped),
                // This one is wrong. The others need not be.
                Err(Error::Repository(_)) => continue,
                Err(_) => break,
            };
            missing.remove(&checksum);
        }
        if new.is_empty() && !missing.is_empty() {
            return Ok(None);
        }
        let new: Vec<_> = new.iter().map(|(c, icon)| (format!("{c}"), icon)).collect();
        for (checksum, icon) in &new {
            have.insert(checksum.clone(), icon);
        }
        let mut left = ALL_MAX;
        let all = wanted.iter().filter_map(|(id, checksum)| {
            let checksum = format!("{checksum}");
            let mut icon = *have.get(&checksum)?;
            match left.checked_sub(icon.len()) {
                Some(rest) => left = rest,
                None => icon = &[],
            }
            Some((id.as_str(), checksum, icon))
        });
        let mut all = pack(all);
        let sum = Checksum::of(&all).0;
        all.extend_from_slice(&sum);
        let is_whole = missing.is_empty();
        let name = if is_whole { &whole } else { PART };
        self.replace(KEPT, &format!("{KEPT}{name}"), &all)?;
        all.truncate(all.len().saturating_sub(sum.len()));
        Ok(Some(all))
    }

    /// The last ones, and what the rest of their name is.
    fn last_icons(&mut self) -> Result<Option<(String, Vec<u8>)>> {
        let root = self.disk.root();
        let names = self.disk.list(root)?;
        let Some((name, _)) = names.iter().find(|(name, _)| name.starts_with(KEPT)) else {
            return Ok(None);
        };
        let Some(file) = self.disk.lookup(root, name)? else {
            return Ok(None);
        };
        // The lines come on top of the pictures.
        let mut all = self.disk.read(file, ALL_MAX.saturating_mul(2))?;
        let Some((rest, sum)) = all.split_last_chunk::<32>() else {
            return Ok(None);
        };
        // Else they were not written whole, and are fetched again.
        if Checksum::of(rest).0 != *sum {
            return Ok(None);
        }
        all.truncate(rest.len());
        let name = name.strip_prefix(KEPT).unwrap_or_default();
        Ok(Some((name.into(), all)))
    }

    /// Which picture each app has.
    pub(crate) fn wanted(&mut self, commit: &Checksum) -> Result<BTreeMap<String, Checksum>> {
        let mut entries = self.top(commit)?;
        for name in FOLDERS {
            let folder = entries.into_iter().find(|(entry, _)| entry == name);
            let Some((_, Entry::Folder(folder))) = folder else {
                return Ok(BTreeMap::new());
            };
            entries = self.names(&folder)?;
        }
        let icons = entries.into_iter().filter_map(|(name, entry)| {
            let id = name.strip_suffix(END)?;
            match entry {
                Entry::File(checksum) if toren_flatpak::is_name(id) => Some((id.into(), checksum)),
                _ => None,
            }
        });
        Ok(icons.collect())
    }

    /// Takes those that are missing out of the delta of the whole catalogue.
    fn take_from_delta(
        &mut self,
        commit: &Checksum,
        missing: &mut BTreeSet<Checksum>,
        new: &mut Icons,
        show: &mut dyn FnMut(u64, u64),
    ) -> Result<()> {
        let first = self.whole(&path::delta(commit), FIRST_MAX)?;
        let delta = Delta::parse(commit, &first)?;
        let of = delta.parts.iter().map(|part| part.size);
        let of = of.fold(0, u64::saturating_add);
        let mut before = 0u64;
        for (number, part) in delta.parts.iter().enumerate() {
            let data = self.part(&delta, commit, number, part.size, &mut |bytes| {
                show(before.saturating_add(bytes), of);
            })?;
            before = before.saturating_add(part.size);
            part.open(&data, |checksum, object| {
                if let Object::File(_, content) = object
                    && missing.remove(&checksum)
                {
                    let fits = content.len() as u64 <= ICON_MAX;
                    new.insert(checksum, if fits { content.into() } else { Vec::new() });
                }
                Ok(())
            })?;
        }
        Ok(())
    }

    /// One picture by itself. One that is too large is empty.
    fn one(&mut self, checksum: &Checksum) -> Result<Vec<u8>> {
        let mut file = LooseFile::new(*checksum);
        let mut icon = Vec::new();
        let mut is_large = false;
        // Pictures do not get smaller when they are packed.
        let most = ICON_MAX.saturating_mul(2);
        self.server
            .get(&path::loose(checksum), most, &mut |piece| {
                Ok(file.push(piece, |data| {
                    is_large |= icon.len().saturating_add(data.len()) as u64 > ICON_MAX;
                    if !is_large {
                        icon.extend_from_slice(data);
                    }
                    Ok(())
                })?)
            })?;
        file.finish()?;
        Ok(if is_large { Vec::new() } else { icon })
    }
}

fn parse(file: &[u8]) -> Option<Vec<toren_shelf::icons::Icon>> {
    let end = FRONT.checked_add(head(file)?)?;
    icons(file.get(FRONT..end)?, file.len())
}
