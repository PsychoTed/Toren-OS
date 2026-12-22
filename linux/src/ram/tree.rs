// SPDX-License-Identifier: MIT OR Apache-2.0

//! Files in memory. It panics when the library breaks the contract of [`Files`].

use super::LockTable;
use crate::{Entry, Files, HostError, Kind, Lock, LockOwner, Metadata, Node, OpenFile, OpenState};
use alloc::collections::BTreeMap;
use alloc::format;
use alloc::string::String;
use alloc::vec::Vec;

const ROOT: Node = 1;
const SPACE: u64 = 1 << 30;
const MAX_FILE: u64 = 1 << 26;

#[derive(Clone)]
struct Item {
    metadata: Metadata,
    /// A file's bytes or a link's target.
    data: Vec<u8>,
    entries: BTreeMap<Vec<u8>, Node>,
    held: u32,
}

#[derive(Clone)]
pub struct Tree {
    items: BTreeMap<Node, Item>,
    next: Node,
    /// Open files and how many hold each.
    opens: BTreeMap<OpenFile, (OpenState, u32)>,
    next_open: OpenFile,
    pub locks: LockTable,
    clock: fn() -> u64,
}

#[cfg(test)]
impl Default for Tree {
    fn default() -> Self {
        Tree::new(|| 0)
    }
}

impl Tree {
    /// Only an empty root. `clock` gives the time for changes, in nanoseconds since 1970.
    pub fn new(clock: fn() -> u64) -> Tree {
        let mut tree = Tree {
            items: BTreeMap::new(),
            next: ROOT,
            opens: BTreeMap::new(),
            next_open: 1,
            locks: LockTable::default(),
            clock,
        };
        tree.add(Kind::Folder, 0o755, Vec::new());
        tree
    }

    fn add(&mut self, kind: Kind, permissions: u16, data: Vec<u8>) -> Node {
        let node = self.next;
        self.next += 1;
        let size = data.len() as u64;
        let links = if kind == Kind::Folder { 2 } else { 1 };
        let metadata = Metadata {
            kind,
            size,
            permissions,
            links,
            modified: (self.clock)(),
        };
        self.items.insert(
            node,
            Item {
                metadata,
                data,
                entries: BTreeMap::new(),
                held: 0,
            },
        );
        node
    }

    fn item(&mut self, node: Node) -> &mut Item {
        self.items.get_mut(&node).expect("a node that exists")
    }

    fn of_kind(&mut self, node: Node, kind: Kind) -> &mut Item {
        let item = self.item(node);
        assert_eq!(item.metadata.kind, kind);
        item
    }

    fn insert(&mut self, folder: Node, name: &[u8], node: Node) {
        assert!(!name.is_empty() && name != b"." && name != b".." && !name.contains(&b'/'));
        let now = (self.clock)();
        let folder = self.of_kind(folder, Kind::Folder);
        assert_eq!(
            folder.entries.insert(name.into(), node),
            None,
            "the name is taken"
        );
        folder.metadata.modified = now;
    }

    fn check_alive(&mut self, folder: Node) -> Result<(), HostError> {
        if self.of_kind(folder, Kind::Folder).metadata.links == 0 {
            Err(HostError::NotFound)
        } else {
            Ok(())
        }
    }

    fn drop_unused(&mut self, node: Node) {
        let item = self.item(node);
        if item.metadata.links == 0 && item.held == 0 {
            self.items.remove(&node);
        }
    }

    /// Create every folder on an absolute path that is missing. Returns the last.
    pub fn create_folders(&mut self, path: &str) -> Node {
        path.split('/')
            .filter(|n| !n.is_empty())
            .fold(ROOT, |folder, name| {
                self.lookup(folder, name.as_bytes())
                    .or_else(|_| self.create(folder, name.as_bytes(), Kind::Folder, 0o755))
                    .unwrap()
            })
    }

    /// Everything below a folder: path, kind and permissions, contents.
    pub fn contents(
        &mut self,
        folder: Node,
        path: &str,
        out: &mut BTreeMap<String, (String, Vec<u8>)>,
    ) {
        for (name, node) in self.of_kind(folder, Kind::Folder).entries.clone() {
            let path = format!("{path}/{}", String::from_utf8_lossy(&name));
            let Item { metadata, data, .. } = self.item(node);
            let what = format!("{:?} {:o}", metadata.kind, metadata.permissions);
            let folder = metadata.kind == Kind::Folder;
            out.insert(path.clone(), (what, data.clone()));
            if folder {
                self.contents(node, &path, out);
            }
        }
    }

    pub fn opens_are_empty(&self) -> bool {
        self.opens.is_empty()
    }

    fn open_file(&mut self, open: OpenFile) -> &mut (OpenState, u32) {
        self.opens.get_mut(&open).expect("an open file")
    }

    pub fn exists(&self, node: Node) -> bool {
        self.items.contains_key(&node)
    }

    /// Nodes that a program still holds.
    pub fn held(&self) -> u32 {
        self.items.values().map(|item| item.held).sum()
    }
}

impl Files for Tree {
    fn root(&mut self) -> Node {
        ROOT
    }

    fn lookup(&mut self, folder: Node, name: &[u8]) -> Result<Node, HostError> {
        self.of_kind(folder, Kind::Folder)
            .entries
            .get(name)
            .copied()
            .ok_or(HostError::NotFound)
    }

    fn metadata(&mut self, node: Node) -> Result<Metadata, HostError> {
        Ok(self.item(node).metadata)
    }

    fn list(&mut self, folder: Node) -> Result<Vec<Entry>, HostError> {
        let entries = self.of_kind(folder, Kind::Folder).entries.clone();
        let entry = |(name, node)| Entry {
            node,
            kind: self.item(node).metadata.kind,
            name,
        };
        Ok(entries.into_iter().map(entry).collect())
    }

    fn read_file(&mut self, file: Node, offset: u64, buf: &mut [u8]) -> Result<usize, HostError> {
        let data = &self.of_kind(file, Kind::File).data;
        let rest = usize::try_from(offset)
            .ok()
            .and_then(|o| data.get(o..))
            .unwrap_or_default();
        let n = rest.len().min(buf.len());
        buf[..n].copy_from_slice(&rest[..n]);
        Ok(n)
    }

    fn write_file(&mut self, file: Node, offset: u64, data: &[u8]) -> Result<usize, HostError> {
        assert!(!data.is_empty());
        let end = offset
            .checked_add(data.len() as u64)
            .filter(|end| *end <= MAX_FILE)
            .ok_or(HostError::TooLarge)?;
        if end > self.of_kind(file, Kind::File).metadata.size {
            self.set_size(file, end)?;
        }
        let now = (self.clock)();
        let item = self.item(file);
        item.data[offset as usize..end as usize].copy_from_slice(data);
        item.metadata.modified = now;
        Ok(data.len())
    }

    fn set_size(&mut self, file: Node, size: u64) -> Result<(), HostError> {
        if size > MAX_FILE {
            return Err(HostError::TooLarge);
        }
        let now = (self.clock)();
        let item = self.of_kind(file, Kind::File);
        item.data.resize(size as usize, 0);
        item.metadata.size = size;
        item.metadata.modified = now;
        Ok(())
    }

    fn read_link(&mut self, link: Node) -> Result<Vec<u8>, HostError> {
        Ok(self.of_kind(link, Kind::Link).data.clone())
    }

    fn create(
        &mut self,
        folder: Node,
        name: &[u8],
        kind: Kind,
        permissions: u16,
    ) -> Result<Node, HostError> {
        assert_ne!(kind, Kind::Link);
        self.check_alive(folder)?;
        let node = self.add(kind, permissions, Vec::new());
        self.insert(folder, name, node);
        Ok(node)
    }

    fn create_link(&mut self, folder: Node, name: &[u8], target: &[u8]) -> Result<(), HostError> {
        self.check_alive(folder)?;
        let node = self.add(Kind::Link, 0o777, target.into());
        self.insert(folder, name, node);
        Ok(())
    }

    fn add_name(&mut self, file: Node, folder: Node, name: &[u8]) -> Result<(), HostError> {
        self.check_alive(folder)?;
        let item = self.item(file);
        assert_ne!(item.metadata.kind, Kind::Folder);
        if item.metadata.links == 0 {
            return Err(HostError::NotFound);
        }
        item.metadata.links += 1;
        self.insert(folder, name, file);
        Ok(())
    }

    fn remove(&mut self, folder: Node, name: &[u8]) -> Result<(), HostError> {
        let node = self.lookup(folder, name)?;
        let item = self.item(node);
        if !item.entries.is_empty() {
            return Err(HostError::NotEmpty);
        }
        let folder_removed = item.metadata.kind == Kind::Folder;
        item.metadata.links = if folder_removed {
            0
        } else {
            item.metadata.links - 1
        };
        let now = (self.clock)();
        let parent = self.item(folder);
        parent.entries.remove(name);
        parent.metadata.modified = now;
        self.drop_unused(node);
        Ok(())
    }

    fn rename(&mut self, folder: Node, name: &[u8], to: Node, new: &[u8]) -> Result<(), HostError> {
        self.check_alive(to)?;
        let node = self.lookup(folder, name)?;
        if let Ok(old) = self.lookup(to, new) {
            assert_ne!(old, node, "two names of one file");
            let folders = [old, node].map(|n| self.item(n).metadata.kind == Kind::Folder);
            assert_eq!(folders[0], folders[1]);
            self.remove(to, new)?;
        }
        self.item(folder).entries.remove(name);
        self.insert(to, new, node);
        Ok(())
    }

    fn set_permissions(&mut self, node: Node, permissions: u16) -> Result<(), HostError> {
        assert_eq!(permissions & !0o7777, 0);
        self.item(node).metadata.permissions = permissions;
        Ok(())
    }

    fn set_modified(&mut self, node: Node, time: u64) -> Result<(), HostError> {
        self.item(node).metadata.modified = time;
        Ok(())
    }

    fn hold(&mut self, node: Node) {
        self.item(node).held += 1;
    }

    fn release(&mut self, node: Node) {
        let item = self.item(node);
        item.held = item.held.checked_sub(1).expect("a node that is held");
        self.drop_unused(node);
    }

    fn open(&mut self, flags: u32) -> OpenFile {
        let open = self.next_open;
        self.next_open += 1;
        self.opens
            .insert(open, (OpenState { position: 0, flags }, 1));
        open
    }

    fn open_state(&mut self, open: OpenFile) -> OpenState {
        self.open_file(open).0
    }

    fn set_open_state(&mut self, open: OpenFile, state: OpenState) {
        self.open_file(open).0 = state;
    }

    fn hold_open(&mut self, open: OpenFile) {
        self.open_file(open).1 += 1;
    }

    fn release_open(&mut self, open: OpenFile) {
        let held = &mut self.open_file(open).1;
        *held -= 1;
        if *held == 0 {
            self.opens.remove(&open);
            self.locks.release(|_, owner| {
                owner == LockOwner::Open(open) || owner == LockOwner::Whole(open)
            });
        }
    }

    fn read_next(
        &mut self,
        open: OpenFile,
        file: Node,
        buf: &mut [u8],
    ) -> Result<usize, HostError> {
        let position = self.open_state(open).position;
        let n = self.read_file(file, position, buf)?;
        self.open_file(open).0.position += n as u64;
        Ok(n)
    }

    fn write_next(&mut self, open: OpenFile, file: Node, data: &[u8]) -> Result<usize, HostError> {
        let position = self.open_state(open).position;
        let n = self.write_file(file, position, data)?;
        self.open_file(open).0.position += n as u64;
        Ok(n)
    }

    fn append(&mut self, file: Node, data: &[u8]) -> Result<(usize, u64), HostError> {
        let end = self.of_kind(file, Kind::File).metadata.size;
        let n = self.write_file(file, end, data)?;
        Ok((n, end + n as u64))
    }

    // For a host with one program.
    fn lock(&mut self, file: Node, lock: Lock) -> Result<bool, HostError> {
        Ok(self.locks.lock(1, file, lock))
    }

    fn unlock(
        &mut self,
        file: Node,
        owner: LockOwner,
        start: u64,
        end: u64,
    ) -> Result<(), HostError> {
        self.locks.unlock(1, file, owner, start, end);
        Ok(())
    }

    fn find_lock(&mut self, file: Node, lock: Lock) -> Option<(Lock, u32)> {
        self.locks.find(1, file, lock)
    }

    fn sync(&mut self) -> Result<(), HostError> {
        Ok(())
    }

    fn space(&mut self) -> (u64, u64) {
        let used: u64 = self.items.values().map(|item| item.metadata.size).sum();
        (SPACE, SPACE.saturating_sub(used))
    }
}
