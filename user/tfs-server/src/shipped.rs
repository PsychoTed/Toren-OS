// SPDX-License-Identifier: MIT OR Apache-2.0
//! `/system/assets`: pictures that come with Toren, shown among the files to look at (ADR-0045
//! section 10). They are not on the volume: they lie in this program or in a boot module, so they are the
//! ones of the running system, take no room on the disk, and nothing can change them
//! ([`crate::access`] refuses it by path, `objects.rs` by object). What the user has instead of one of
//! them is a file of its own, shown in its place (`changes.rs`).

use super::*;
use crate::access::Shipped;

/// A file in `/system/assets`.
#[derive(Clone, Copy)]
pub struct Asset {
    pub name: &'static [u8],
    pub data: &'static [u8],
}

/// Object numbers from here on are not on the volume. TFS counts up from 1 and never gets here.
const FIRST: u64 = u64::MAX - 0xffff;
/// `/system`, as long as the volume has none.
const SYSTEM: u64 = FIRST;
const ASSETS: u64 = FIRST + 1;
/// The first file; the others follow it.
const FILES: u64 = FIRST + 2;

/// Not on the volume: nothing may be made, changed or removed there.
pub(super) fn is_shipped(obj: u64) -> bool {
    obj >= FIRST
}

/// What a reply says about an object.
pub(super) struct Info {
    pub kind: ObjKind,
    pub size: u64,
    pub mtime_ns: u64,
}

fn folder(name: &[u8], obj: u64) -> DirEntry {
    DirEntry {
        name: name.to_vec(),
        obj,
        kind: ObjKind::Dir,
    }
}

impl<D: BlockDevice> Service<D> {
    /// Show `assets` in `/system/assets`, or what the user has instead of them. Without any the folder is not there.
    pub fn show_assets(&mut self, assets: Vec<Asset>) {
        self.assets = assets;
        self.load_changed();
        self.load_starts();
    }

    /// Where `obj` is in `assets`, if it is one of the files.
    pub(super) fn asset_index(obj: u64) -> Option<usize> {
        usize::try_from(obj.checked_sub(FILES)?).ok()
    }

    fn asset(&self, obj: u64) -> Result<&Asset, Code> {
        let index = Self::asset_index(obj).ok_or(ERR_NOT_FOUND)?;
        self.assets.get(index).ok_or(ERR_NOT_FOUND)
    }

    /// The bytes of `obj` if it is one of the shipped files.
    pub(super) fn shipped_file(&self, obj: u64) -> Option<&'static [u8]> {
        self.asset(obj).ok().map(|asset| asset.data)
    }

    fn asset_entries(&self) -> Vec<DirEntry> {
        (FILES..)
            .zip(&self.assets)
            .map(|(obj, asset)| DirEntry {
                name: asset.name.to_vec(),
                obj,
                kind: ObjKind::File,
            })
            .collect()
    }

    /// The object at `path`, on the volume or shipped.
    pub(super) fn look(&mut self, path: &[u8]) -> Result<u64, Code> {
        let shipped = match self.assets.is_empty() {
            true => None,
            false => access::shipped(path),
        };
        let (fs, vol) = self.fs()?;
        match shipped {
            None => fs.resolve(vol, path).map_err(code),
            Some(Shipped::System) => match fs.resolve(vol, path) {
                Err(FsError::NoSuchName) => Ok(SYSTEM),
                found => found.map_err(code),
            },
            Some(Shipped::Assets) => Ok(ASSETS),
            Some(Shipped::File(name)) => Ok(self.find(ASSETS, name)?.ok_or(ERR_NOT_FOUND)?.obj),
        }
    }

    pub(super) fn info(&mut self, obj: u64) -> Result<Info, Code> {
        if let Some(changed) = self.changed_file(obj) {
            return Ok(Info {
                kind: ObjKind::File,
                size: changed.size,
                mtime_ns: changed.mtime_ns,
            });
        }
        if is_shipped(obj) {
            let size = match obj {
                SYSTEM | ASSETS => None,
                file => Some(self.asset(file)?.data.len() as u64),
            };
            return Ok(Info {
                kind: size.map_or(ObjKind::Dir, |_| ObjKind::File),
                size: size.unwrap_or(0),
                mtime_ns: 0,
            });
        }
        let (fs, vol) = self.fs()?;
        let inode = fs.stat(vol, obj).map_err(code)?;
        Ok(Info {
            kind: inode.kind,
            size: inode.size,
            mtime_ns: inode.mtime_ns,
        })
    }

    /// Everything in the folder `dir`, in no order.
    pub(super) fn entries(&mut self, dir: u64) -> Result<Vec<DirEntry>, Code> {
        let assets = access::ASSETS_NAME;
        match dir {
            SYSTEM => return Ok(vec![folder(assets, ASSETS)]),
            ASSETS => return Ok(self.asset_entries()),
            _ => {}
        }
        let shown = !self.assets.is_empty();
        let (fs, vol) = self.fs()?;
        let mut entries = fs.read_dir(vol, dir).map_err(code)?;
        if !shown {
            return Ok(entries);
        }
        let system = fs.lookup(vol, ROOT_OBJ, access::SYSTEM_NAME);
        match system.map_err(code)? {
            None if dir == ROOT_OBJ => entries.push(folder(access::SYSTEM_NAME, SYSTEM)),
            Some(system) if dir == system.obj => {
                entries.retain(|e| e.name != assets);
                entries.push(folder(assets, ASSETS));
            }
            _ => {}
        }
        Ok(entries)
    }

    /// What `name` is in the folder `dir`.
    pub(super) fn find(&mut self, dir: u64, name: &[u8]) -> Result<Option<DirEntry>, Code> {
        if is_shipped(dir) || (!self.assets.is_empty() && access::maybe_shipped(name)) {
            return Ok(self.entries(dir)?.into_iter().find(|e| e.name == name));
        }
        let (fs, vol) = self.fs()?;
        fs.lookup(vol, dir, name).map_err(code)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const LOGO: &[u8] = &[7; 40_000];

    fn service() -> Service {
        let mut s = Service::new(POOL_BLOCKS, [7; 32], 1).unwrap();
        s.show_assets(vec![
            Asset {
                name: b"logo.png",
                data: LOGO,
            },
            Asset {
                name: b"wallpaper.png",
                data: b"w",
            },
        ]);
        s
    }

    fn ask(s: &mut Service, op: u32, payload: &[u8]) -> Result<Vec<u8>, u32> {
        let mut out = vec![0; MAX_REPLY];
        let (reply, len) = s.handle(Access::General, op, payload, &mut out, 2);
        out.truncate(len);
        match reply == FAILURE {
            true => Err(u32_at(&out, 0).unwrap()),
            false => Ok(out),
        }
    }

    fn list(s: &mut Service, path: &[u8]) -> Result<Vec<(u8, u64, Vec<u8>)>, u32> {
        let reply = ask(s, LIST, &[&[0; 4], path].concat())?;
        let mut rest = &reply[4..];
        let mut all = Vec::new();
        while !rest.is_empty() {
            let end = ENTRY_HEADER + rest[1] as usize;
            all.push((
                rest[0],
                u64_at(rest, 2).unwrap(),
                rest[ENTRY_HEADER..end].to_vec(),
            ));
            rest = &rest[end..];
        }
        Ok(all)
    }

    fn names(s: &mut Service, path: &[u8]) -> Vec<Vec<u8>> {
        list(s, path).unwrap().into_iter().map(|e| e.2).collect()
    }

    #[test]
    fn the_assets_are_listed_and_read_like_files() {
        let mut s = service();
        assert_eq!(names(&mut s, b"/"), [&b"readme.txt"[..], b"system"]);
        // Before and after the volume has a `/system` of its own.
        for system in [&[&b"assets"[..]][..], &[b"assets", b"mine"]] {
            assert_eq!(names(&mut s, b"/system"), system);
            let files = [
                (KIND_FILE, 40_000, b"logo.png".to_vec()),
                (KIND_FILE, 1, b"wallpaper.png".to_vec()),
            ];
            assert_eq!(list(&mut s, b"/x/../system/./assets/").unwrap(), files);
            let _ = ask(&mut s, MKDIR, b"/system");
            let _ = ask(&mut s, MKDIR, b"/system/mine");
        }
        let mut read = Vec::new();
        while read.len() < LOGO.len() {
            let offset = (read.len() as u64).to_le_bytes();
            let part = ask(
                &mut s,
                READ,
                &[&offset, &b"/system/assets/logo.png"[..]].concat(),
            )
            .unwrap();
            assert_eq!(u64_at(&part, 0), Some(LOGO.len() as u64));
            assert!(part.len() > 8);
            read.extend_from_slice(&part[8..]);
        }
        assert_eq!(read, LOGO);
        let past = [&u64::MAX.to_le_bytes()[..], b"/system/assets/logo.png"].concat();
        assert_eq!(ask(&mut s, READ, &past).unwrap().len(), 8);
        for (path, want) in [
            (&b"/system/assets"[..], ERR_IS_A_DIRECTORY),
            (b"/system/assets/gone", ERR_NOT_FOUND),
            (b"/system/assets/logo.png/x", ERR_NOT_FOUND),
        ] {
            assert_eq!(ask(&mut s, READ, &[&[0; 8], path].concat()), Err(want));
        }
        assert_eq!(
            list(&mut s, b"/system/assets/logo.png"),
            Err(ERR_NOT_A_DIRECTORY)
        );
    }

    #[test]
    fn nothing_changes_the_assets_by_path() {
        let mut s = service();
        let two =
            |from: &[u8], to: &[u8]| [&(from.len() as u16).to_le_bytes()[..], from, to].concat();
        for path in [
            &b"/system/assets"[..],
            b"/system/assets/logo.png",
            b"/readme.txt/../system/assets/new",
        ] {
            let write = [&[0; 8][..], &(path.len() as u16).to_le_bytes(), path, b"x"].concat();
            for (op, payload) in [
                (WRITE, write),
                (MKDIR, path.to_vec()),
                (REMOVE, path.to_vec()),
                (RENAME, two(path, b"/mine")),
                (RENAME, two(b"/readme.txt", path)),
            ] {
                let denied = Err(crate::protocol::ERR_DENIED);
                assert_eq!(ask(&mut s, op, &payload), denied, "{op} {path:?}");
            }
        }
        assert_eq!(names(&mut s, b"/system/assets").len(), 2);
    }

    #[test]
    fn without_assets_there_is_no_folder() {
        let mut s = Service::new(POOL_BLOCKS, [7; 32], 1).unwrap();
        assert_eq!(names(&mut s, b"/"), [b"readme.txt"]);
        assert_eq!(list(&mut s, b"/system"), Err(ERR_NOT_FOUND));
        assert_eq!(list(&mut s, b"/system/assets"), Err(ERR_NOT_FOUND));
    }
}
