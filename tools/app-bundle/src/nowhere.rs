// SPDX-License-Identifier: MIT OR Apache-2.0
//! A disk in memory that keeps the folders, and of the files only what is read again.

use std::collections::BTreeMap;
use toren_packages::{Disk, Error, Kind, Node, Result};

/// The content of longer files is dropped. The lists, whose names begin with a dot, are kept.
const KEPT: usize = 8 << 20;

enum Thing {
    Folder(BTreeMap<String, Node>),
    /// With whether all of it is kept.
    File {
        data: Vec<u8>,
        is_list: bool,
        is_whole: bool,
    },
    Link,
}

pub struct Nowhere(Vec<Thing>);

impl Default for Nowhere {
    fn default() -> Self {
        Nowhere(vec![Thing::Folder(BTreeMap::new())])
    }
}

const NOT_FOUND: Error = Error::Disk(1);
const EXISTS: Error = Error::Disk(2);
const WRONG_KIND: Error = Error::Disk(3);
const NOT_KEPT: Error = Error::Disk(4);

impl Nowhere {
    /// Every file with this name: where it is, and what is in it if that is kept.
    pub fn named(&self, name: &str) -> Vec<(String, Option<&[u8]>)> {
        let mut found = Vec::new();
        let mut folders = vec![(String::new(), 0)];
        while let Some((path, node)) = folders.pop() {
            let Some(Thing::Folder(names)) = self.0.get(node) else {
                continue;
            };
            for (own, &node) in names {
                let path = format!("{path}/{own}");
                match self.0.get(node as usize) {
                    Some(Thing::Folder(_)) => folders.push((path, node as usize)),
                    Some(Thing::File { data, is_whole, .. }) if own == name => {
                        found.push((path, is_whole.then_some(data.as_slice())));
                    }
                    _ => {}
                }
            }
        }
        found
    }

    fn thing(&mut self, node: Node) -> Result<&mut Thing> {
        usize::try_from(node)
            .ok()
            .and_then(|at| self.0.get_mut(at))
            .ok_or(NOT_FOUND)
    }

    fn folder(&mut self, node: Node) -> Result<&mut BTreeMap<String, Node>> {
        match self.thing(node)? {
            Thing::Folder(names) => Ok(names),
            _ => Err(WRONG_KIND),
        }
    }

    fn add(&mut self, folder: Node, name: &str, thing: Thing) -> Result<Node> {
        let node = self.0.len() as Node;
        self.add_name(node, folder, name)?;
        self.0.push(thing);
        Ok(node)
    }
}

impl Disk for Nowhere {
    fn root(&self) -> Node {
        0
    }

    fn lookup(&mut self, folder: Node, name: &str) -> Result<Option<Node>> {
        Ok(self.folder(folder)?.get(name).copied())
    }

    fn list(&mut self, folder: Node) -> Result<Vec<(String, bool)>> {
        let names = self.folder(folder)?.clone();
        let is_folder = |node: Node| matches!(self.0.get(node as usize), Some(Thing::Folder(_)));
        Ok(names
            .into_iter()
            .map(|(name, node)| (name, is_folder(node)))
            .collect())
    }

    fn create(&mut self, folder: Node, name: &str, kind: Kind) -> Result<Node> {
        let thing = match kind {
            Kind::Folder => Thing::Folder(BTreeMap::new()),
            Kind::File(_) => Thing::File {
                data: Vec::new(),
                is_list: name.starts_with('.'),
                is_whole: true,
            },
        };
        self.add(folder, name, thing)
    }

    fn create_link(&mut self, folder: Node, name: &str, _: &str) -> Result<()> {
        self.add(folder, name, Thing::Link).map(drop)
    }

    fn write(&mut self, file: Node, offset: u64, new: &[u8]) -> Result<()> {
        let Thing::File {
            data,
            is_list,
            is_whole,
        } = self.thing(file)?
        else {
            return Err(WRONG_KIND);
        };
        // Files are written from the beginning to the end.
        *is_whole &= offset == data.len() as u64 && (*is_list || data.len() + new.len() <= KEPT);
        match is_whole {
            true => data.extend_from_slice(new),
            false => *data = Vec::new(),
        }
        Ok(())
    }

    fn read(&mut self, file: Node, most: usize) -> Result<Vec<u8>> {
        match self.thing(file)? {
            Thing::File { data, is_whole, .. } if *is_whole && data.len() <= most => {
                Ok(data.clone())
            }
            Thing::File { .. } => Err(NOT_KEPT),
            _ => Err(WRONG_KIND),
        }
    }

    fn make_program(&mut self, _: Node) -> Result<()> {
        Ok(())
    }

    fn add_name(&mut self, file: Node, folder: Node, name: &str) -> Result<()> {
        let names = self.folder(folder)?;
        if names.contains_key(name) {
            return Err(EXISTS);
        }
        names.insert(name.into(), file);
        Ok(())
    }

    fn rename(&mut self, from: Node, name: &str, to: Node, new: &str) -> Result<()> {
        let node = self.folder(from)?.remove(name).ok_or(NOT_FOUND)?;
        self.folder(to)?.insert(new.into(), node);
        Ok(())
    }

    fn remove(&mut self, folder: Node, name: &str) -> Result<()> {
        self.folder(folder)?.remove(name).map(drop).ok_or(NOT_FOUND)
    }

    fn is_used(&mut self, _: Node) -> Result<bool> {
        Ok(false)
    }

    fn save(&mut self) -> Result<()> {
        Ok(())
    }

    fn free(&mut self) -> Result<u64> {
        Ok(u64::MAX)
    }

    fn make_room(&mut self) -> Result<bool> {
        Ok(false)
    }
}
