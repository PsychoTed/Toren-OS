// SPDX-License-Identifier: MIT OR Apache-2.0

//! From a path to a node: `path_resolution(7)`.

use crate::shared::over;
use crate::system_files::NOWHERE;
use crate::{Errno, Files, Host, Kind, Metadata, Node, Place};
use alloc::vec::Vec;
use linux_raw_sys::general as raw;

/// Links followed in one path before `ELOOP`.
const MAX_LINKS: u32 = 40;

/// A folder, with the names that lead to it from the root. The way back (`..`) follows these
/// names, so it is the one that was taken when the folder was opened.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct Location {
    pub(crate) root: Node,
    pub(crate) steps: Vec<(Node, Vec<u8>)>,
}

impl Location {
    pub fn root(root: Node) -> Location {
        Location {
            root,
            steps: Vec::new(),
        }
    }

    pub fn node(&self) -> Node {
        self.steps.last().map_or(self.root, |(node, _)| *node)
    }

    /// The folder itself or one above it.
    pub fn contains(&self, node: Node) -> bool {
        self.root == node || self.steps.iter().any(|(n, _)| *n == node)
    }

    /// `node` was moved: if the way here goes through it, that part of the way is new.
    pub fn moved(&mut self, node: Node, folder: &Location, name: &[u8]) {
        if let Some(at) = self.steps.iter().position(|(n, _)| *n == node) {
            let mut steps = folder.steps.clone();
            steps.push((node, name.into()));
            steps.extend(self.steps.drain(at..).skip(1));
            self.steps = steps;
        }
    }

    /// The folder above and its name there, unless it is the root.
    pub fn place(&self) -> Option<Place<'_>> {
        let (last, above) = self.steps.split_last()?;
        let folder = above.last().map_or(self.root, |(node, _)| *node);
        Some((folder, &last.1))
    }

    /// To the folder above; the root is above itself.
    pub fn steps_up(&mut self) {
        self.steps.pop();
    }

    fn enter(&mut self, node: Node, name: Vec<u8>) {
        self.steps.push((node, name));
    }

    /// The absolute path, without a slash at the end except for the root.
    pub fn path(&self) -> Vec<u8> {
        if self.steps.is_empty() {
            return b"/".into();
        }
        self.steps
            .iter()
            .flat_map(|(_, name)| [b"/", name.as_slice()].concat())
            .collect()
    }
}

/// What a path leads to.
#[derive(Debug)]
pub struct Found {
    /// The folder with the last name, or the folder itself when the path ends in `.`, `..` or is
    /// the root.
    pub folder: Location,
    /// The last name. Empty when the path names `folder` itself.
    pub name: Vec<u8>,
    /// `None` when nothing has that name.
    pub node: Option<(Node, Metadata)>,
    /// The path ends in a slash or a dot, so it can only mean a folder.
    pub must_be_folder: bool,
}

impl Found {
    /// The node, or `ENOENT`.
    pub fn existing(&self) -> Result<(Node, Metadata), Errno> {
        self.node.ok_or(Errno::ENOENT)
    }

    /// Where it has its name, or would have it.
    pub fn place(&self) -> Option<Place<'_>> {
        if self.name.is_empty() {
            self.folder.place()
        } else {
            Some((self.folder.node(), &self.name))
        }
    }

    /// As a folder to look further in.
    pub fn into_folder(self) -> Result<Location, Errno> {
        let (node, metadata) = self.existing()?;
        if metadata.kind != Kind::Folder {
            return Err(Errno::ENOTDIR);
        }
        let mut folder = self.folder;
        if !self.name.is_empty() {
            folder.enter(node, self.name);
        }
        Ok(folder)
    }

    /// The absolute path that was found.
    pub fn path(&self) -> Vec<u8> {
        let mut path = self.folder.path();
        if !self.name.is_empty() {
            if path.len() > 1 {
                path.push(b'/');
            }
            path.extend_from_slice(&self.name);
        }
        path
    }
}

/// May the program do this (`R_OK`, `W_OK`, `X_OK`) to the node? The program owns all its files.
/// User 0 is not held back by permissions, as on Linux.
pub fn allowed(metadata: &Metadata, user: u32, wanted: u32) -> Result<(), Errno> {
    // As on Linux, before the permissions, which programs copy together with the file.
    if metadata.to_read && wanted & raw::W_OK != 0 {
        return Err(Errno::EROFS);
    }
    let owner = u32::from(metadata.permissions >> 6) & 7;
    let any_execute = metadata.permissions & 0o111 != 0 || metadata.kind == Kind::Folder;
    let granted = match user {
        0 if any_execute => 7,
        0 => raw::R_OK | raw::W_OK,
        _ => owner,
    };
    if wanted & !granted == 0 {
        Ok(())
    } else {
        Err(Errno::EACCES)
    }
}

/// Split into names, last first, onto `names`.
fn push_names(names: &mut Vec<Vec<u8>>, path: &[u8]) {
    names.extend(
        path.rsplit(|b| *b == b'/')
            .filter(|n| !n.is_empty())
            .map(Vec::from),
    );
}

fn ends_as_folder(path: &[u8]) -> bool {
    matches!(path.rsplit(|b| *b == b'/').next(), Some(b"" | b"." | b".."))
}

/// Follow `path` from `start`, or from `root` if it is absolute. A link as the last name is followed only if `follow`.
pub fn resolve(
    host: &mut impl Host,
    root: Node,
    start: &Location,
    path: &[u8],
    follow: bool,
    user: u32,
) -> Result<Found, Errno> {
    if path.is_empty() {
        return Err(Errno::ENOENT);
    }
    let mut folder = if path.starts_with(b"/") {
        Location::root(root)
    } else {
        start.clone()
    };
    let mut names = Vec::new();
    push_names(&mut names, path);
    let mut must_be_folder = ends_as_folder(path);
    let mut links = 0u32;
    // What the host has just said about `folder`. Each question to it costs far more than the rest here.
    let mut known: Option<Metadata> = None;
    // And about the names after it.
    let mut ahead = Vec::new().into_iter();
    let mut missing = false;

    while let Some(name) = names.pop() {
        match name.as_slice() {
            // As Linux says about names in the folder of a program that has ended.
            _ if folder.node() == NOWHERE => return Err(Errno::ESRCH),
            b"." => continue,
            b".." => {
                folder.steps_up();
                known = None;
                continue;
            }
            _ if name.len() > raw::NAME_MAX as usize => return Err(Errno::ENAMETOOLONG),
            _ => {}
        }
        let mut next = ahead.next();
        let of_folder = match known {
            Some(metadata) if next.is_some() || missing => metadata,
            _ => {
                let is_name = |name: &&Vec<u8>| {
                    !matches!(name.as_slice(), b"." | b"..") && name.len() <= raw::NAME_MAX as usize
                };
                let run = names.iter().rev().take_while(is_name);
                let run: Vec<&[u8]> = [&name].into_iter().chain(run).map(Vec::as_slice).collect();
                let walk = host.files().walk(folder.node(), known, &run)?;
                (ahead, missing) = (walk.found.into_iter(), walk.missing);
                next = ahead.next();
                walk.folder
            }
        };
        allowed(&of_folder, user, raw::X_OK)?;
        known = Some(of_folder);
        let last = names.is_empty();
        let folder_path = || folder.steps.iter().map(|(_, name)| name.as_slice());
        if matches!(&next, Some((_, there)) if there.kind == Kind::Folder)
            && name.starts_with(b".")
            && let Some(over) = over(&folder_path().collect::<Vec<_>>(), &name, user)
            && let Ok(metadata) = host.files().metadata(over)
        {
            next = Some((over, metadata));
            // The host looked in its own folder.
            (ahead, missing) = (Vec::new().into_iter(), false);
        }
        let Some((node, metadata)) = next else {
            if !missing {
                return Err(Errno::EIO);
            }
            if !last {
                return Err(Errno::ENOENT);
            }
            return Ok(Found {
                folder,
                name,
                node: None,
                must_be_folder,
            });
        };
        match metadata.kind {
            Kind::Link if !last || follow || must_be_folder => {
                links = links.saturating_add(1);
                if links > MAX_LINKS {
                    return Err(Errno::ELOOP);
                }
                let target = host.files().read_link(node)?;
                if target.starts_with(b"/") {
                    folder = Location::root(root);
                    known = None;
                }
                must_be_folder |= last && ends_as_folder(&target);
                push_names(&mut names, &target);
            }
            Kind::Folder if !last => {
                folder.enter(node, name);
                known = Some(metadata);
            }
            _ if !last || (must_be_folder && metadata.kind != Kind::Folder) => {
                return Err(Errno::ENOTDIR);
            }
            _ => {
                return Ok(Found {
                    folder,
                    name,
                    node: Some((node, metadata)),
                    must_be_folder,
                });
            }
        }
    }
    let node = folder.node();
    let metadata = match known {
        Some(metadata) => metadata,
        None => host.files().metadata(node)?,
    };
    Ok(Found {
        folder,
        name: Vec::new(),
        node: Some((node, metadata)),
        must_be_folder: true,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_place_to_read_says_so_before_the_permissions() {
        let mut metadata = Metadata {
            kind: Kind::File,
            size: 0,
            permissions: 0o644,
            links: 1,
            modified: 0,
            to_read: true,
        };
        for permissions in [0o644, 0o444] {
            metadata.permissions = permissions;
            for user in [0, 1000] {
                assert_eq!(allowed(&metadata, user, raw::R_OK), Ok(()));
                assert_eq!(allowed(&metadata, user, raw::W_OK), Err(Errno::EROFS));
                assert_eq!(allowed(&metadata, user, raw::X_OK), Err(Errno::EACCES));
            }
        }
        metadata.to_read = false;
        assert_eq!(allowed(&metadata, 1000, raw::W_OK), Err(Errno::EACCES));
    }
}
