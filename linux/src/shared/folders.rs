// SPDX-License-Identifier: MIT OR Apache-2.0

//! Folders that are only memory, as `tmpfs` has them on Linux: `/run`, `/dev/shm` and Wine's in `/tmp`. Their files are those of
//! [`Memories`], with names.
//!
//! With a graphics card there is also `/sys`, with what libdrm reads there to find it.

use super::memory::{MARK, Memories, Memory, is_in_memory};
use crate::{Entry, HostError, Kind, Metadata, Node};
use alloc::collections::BTreeMap;
use alloc::format;
use alloc::vec::Vec;

/// In the number of everything here that is not a file, and in no other node in memory.
const NOT_A_FILE: Node = 1 << 61;
const DEVICES: Node = MARK | NOT_A_FILE;
const RUN: Node = DEVICES + 1;
const SHARED: Node = DEVICES + 2;
const WINE: Node = DEVICES + 3;
/// The graphics card, `/dev/dri/renderD128`.
const CARD: Node = DEVICES + 4;
const SYSTEM: Node = DEVICES + 5;
/// The first number of what programs make.
const FIRST: Node = DEVICES + 6;
/// What there is in the root folder instead of the host's files with these names.
const IN_ROOT: [(&[u8], Node); 3] = [(b"dev", DEVICES), (b"run", RUN), (b"sys", SYSTEM)];
/// What Linux says about the card in its folder in `/sys`: a virtual one, for which Mesa has a driver.
const ABOUT_CARD: [(&[u8], &str); 6] = [
    (b"vendor", "0x1af4\n"),
    (b"device", "0x1050\n"),
    (b"subsystem_vendor", "0x1af4\n"),
    (b"subsystem_device", "0x1100\n"),
    (b"revision", "0x01\n"),
    (
        b"uevent",
        "DRIVER=virtio-pci\nPCI_ID=1AF4:1050\nPCI_SLOT_NAME=0000:00:01.0\n",
    ),
];
/// The most names in all folders together, so that programs cannot fill the group's memory with them.
const MOST_NAMES: usize = 4096;

/// Whether this is the graphics card, which programs open as a device.
pub fn is_card(node: Node) -> bool {
    node == CARD
}

/// `/run`, `/dev` or `/sys`, if `name` in `folder` means that. `root` is the root folder. The last one is there only with a graphics
/// card ([`Folders::has`]).
pub fn enter(root: Node, folder: Node, name: &[u8]) -> Option<Node> {
    let found = IN_ROOT.iter().find(|(known, _)| *known == name);
    found.filter(|_| folder == root).map(|(_, node)| *node)
}

/// The folder that is there instead of the host's folder `name`, whose path is `folder`. A program makes the host's first, so only
/// the way in is another.
///
/// Wine's processes share all memory that has no file of its own through files in `/tmp/.wine-<user>`, also the pictures of their
/// windows, and it has no setting for another place. `/tmp` is otherwise on the disk (ADR-0054, point 7).
pub fn over(folder: &[&[u8]], name: &[u8], user: u32) -> Option<Node> {
    let owner = name
        .strip_prefix(b".wine-")
        .filter(|_| folder == [b"tmp"])?;
    (owner == format!("{user}").as_bytes()).then_some(WINE)
}

/// Add them to what is in `folder`, instead of files with those names.
pub fn add_entries(root: Node, folder: Node, entries: &mut Vec<Entry>) {
    if folder != root {
        return;
    }
    // Those that are always there.
    for (name, node) in IN_ROOT.into_iter().filter(|(_, node)| *node != SYSTEM) {
        entries.retain(|entry| entry.name != name);
        entries.push(Entry {
            node,
            kind: Kind::Folder,
            name: name.into(),
        });
    }
}

enum What {
    Folder {
        entries: BTreeMap<Vec<u8>, Node>,
        /// Itself for one that nobody can remove.
        parent: Node,
    },
    Link(Vec<u8>),
    Socket,
    Card,
    /// A file that says this.
    Text(&'static str),
}

struct Item {
    what: What,
    permissions: u16,
    modified: u64,
    /// How many names it has. A folder has one, or none after it was removed.
    names: u32,
    holds: u32,
}

pub struct Folders {
    items: BTreeMap<Node, Item>,
    next: Node,
    names: usize,
    clock: fn() -> u64,
}

impl Folders {
    /// `/run` has the folder that Linux has there for `user`.
    pub fn new(user: u32) -> Folders {
        let mut folders = Folders {
            items: BTreeMap::new(),
            next: FIRST,
            names: 0,
            clock: || 0,
        };
        for (node, permissions) in [
            (DEVICES, 0o755),
            (RUN, 0o700),
            (SHARED, 0o1777),
            (WINE, 0o700),
        ] {
            folders.items.insert(node, Item::folder(node, permissions));
        }
        folders.fix(DEVICES, b"shm", SHARED);
        let [users, own] = [FIRST, FIRST + 1];
        for (node, permissions) in [(users, 0o755), (own, 0o700)] {
            folders.items.insert(node, Item::folder(node, permissions));
        }
        folders.next = FIRST + 2;
        folders.fix(RUN, b"user", users);
        folders.fix(users, format!("{user}").as_bytes(), own);
        folders
    }

    /// A name that stays.
    fn fix(&mut self, folder: Node, name: &[u8], node: Node) {
        if let Ok((entries, _)) = self.folder(folder) {
            entries.insert(name.into(), node);
        }
    }

    /// `clock` gives the time for changes, in nanoseconds since 1970.
    pub fn set_clock(&mut self, clock: fn() -> u64) {
        self.clock = clock;
        let now = clock();
        self.items.values_mut().for_each(|item| item.modified = now);
    }

    /// Whether this one from [`enter`] is there.
    pub fn has(&self, node: Node) -> bool {
        self.items.contains_key(&node)
    }

    /// The graphics card, and what there is about it.
    pub fn add_card(&mut self) {
        if self.has(CARD) {
            return;
        }
        let now = (self.clock)();
        self.items.insert(CARD, Item::new(What::Card, 0o666, now));
        let devices = self.fixed_folder(DEVICES, b"dri");
        self.fix(devices, b"renderD128", CARD);
        self.items.insert(SYSTEM, Item::folder(SYSTEM, 0o555));
        let numbers = self.fixed_folder(SYSTEM, b"dev");
        let numbers = self.fixed_folder(numbers, b"char");
        let card = self.fixed_folder(numbers, b"226:128");
        let device = self.fixed_folder(card, b"device");
        for (name, text) in ABOUT_CARD {
            self.fixed_item(device, name, Item::new(What::Text(text), 0o444, now));
        }
        let bus = What::Link(b"../../../../bus/pci".into());
        self.fixed_item(device, b"subsystem", Item::new(bus, 0o777, now));
        let names = self.fixed_folder(device, b"drm");
        self.fixed_folder(names, b"renderD128");
    }

    /// One that nobody can remove or write in.
    fn fixed_folder(&mut self, outer: Node, name: &[u8]) -> Node {
        let node = self.next;
        self.fixed_item(outer, name, Item::folder(node, 0o555))
    }

    fn fixed_item(&mut self, folder: Node, name: &[u8], item: Item) -> Node {
        let node = self.next;
        self.next = node.wrapping_add(1);
        self.items.insert(node, item);
        self.fix(folder, name, node);
        node
    }

    /// A link in `/run` that stays, to something in the host's files.
    pub fn link_from_run(&mut self, name: &[u8], target: &[u8]) {
        let node = self.next;
        self.next = self.next.wrapping_add(1);
        let link = Item::new(What::Link(target.into()), 0o777, (self.clock)());
        self.items.insert(node, link);
        self.fix(RUN, name, node);
    }

    /// The folder `name` in the folder `outer` in `/run`, for programs to write in. Both stay.
    pub fn folder_in_run(&mut self, outer: &[u8], name: &[u8]) {
        let [parent, own] = [self.next, self.next.wrapping_add(1)];
        self.next = self.next.wrapping_add(2);
        for (node, permissions) in [(parent, 0o755), (own, 0o700)] {
            self.items.insert(node, Item::folder(node, permissions));
        }
        self.fix(RUN, outer, parent);
        self.fix(parent, name, own);
    }

    fn item(&mut self, node: Node) -> Result<&mut Item, HostError> {
        self.items.get_mut(&node).ok_or(HostError::NotFound)
    }

    /// What is in it, and when that was changed.
    fn folder(
        &mut self,
        node: Node,
    ) -> Result<(&mut BTreeMap<Vec<u8>, Node>, &mut u64), HostError> {
        let item = match self.items.get_mut(&node) {
            Some(item) => item,
            None if is_file(node) => return Err(HostError::NotFolder),
            None => return Err(HostError::NotFound),
        };
        match &mut item.what {
            What::Folder { entries, .. } => Ok((entries, &mut item.modified)),
            _ => Err(HostError::NotFolder),
        }
    }

    fn find(&mut self, folder: Node, name: &[u8]) -> Result<Node, HostError> {
        let (entries, _) = self.folder(folder)?;
        entries.get(name).copied().ok_or(HostError::NotFound)
    }

    /// Whether one more name can be made there.
    fn check_new(&mut self, folder: Node, name: &[u8]) -> Result<(), HostError> {
        if name.is_empty() || name == b"." || name == b".." || name.contains(&b'/') {
            return Err(HostError::BadName);
        }
        if self.names >= MOST_NAMES {
            return Err(HostError::NoSpace);
        }
        let (entries, _) = self.folder(folder)?;
        if entries.contains_key(name) {
            return Err(HostError::Exists);
        }
        if self.item(folder)?.names == 0 {
            // It was removed.
            return Err(HostError::NotFound);
        }
        Ok(())
    }

    fn insert(&mut self, folder: Node, name: &[u8], node: Node) -> Result<(), HostError> {
        let now = (self.clock)();
        let (entries, modified) = self.folder(folder)?;
        entries.insert(name.into(), node);
        *modified = now;
        self.names = self.names.saturating_add(1);
        Ok(())
    }

    fn take(&mut self, folder: Node, name: &[u8]) -> Result<(), HostError> {
        let now = (self.clock)();
        let (entries, modified) = self.folder(folder)?;
        entries.remove(name).ok_or(HostError::NotFound)?;
        *modified = now;
        self.names = self.names.saturating_sub(1);
        Ok(())
    }

    /// Whether `node` can lose its name.
    fn check_free(&self, node: Node) -> Result<(), HostError> {
        match self.items.get(&node).map(|item| &item.what) {
            Some(What::Folder { parent, .. }) if *parent == node => Err(HostError::Denied),
            _ => Ok(()),
        }
    }

    /// Whether `folder` is `node` or somewhere in it.
    fn is_inside(&self, mut folder: Node, node: Node) -> bool {
        // No way up is longer than there are names.
        for _ in 0..=MOST_NAMES {
            if folder == node {
                return true;
            }
            match self.items.get(&folder).map(|item| &item.what) {
                Some(What::Folder { parent, .. }) if *parent != folder => folder = *parent,
                _ => return false,
            }
        }
        true
    }

    fn drop_unused(&mut self, node: Node) {
        if self
            .items
            .get(&node)
            .is_some_and(|item| item.names == 0 && item.holds == 0)
        {
            self.items.remove(&node);
        }
    }

    #[cfg(test)]
    fn is_new(&self) -> bool {
        self.items.len() == 6
    }
}

impl Item {
    fn folder(parent: Node, permissions: u16) -> Item {
        Item::new(
            What::Folder {
                entries: BTreeMap::new(),
                parent,
            },
            permissions,
            0,
        )
    }

    fn new(what: What, permissions: u16, modified: u64) -> Item {
        Item {
            what,
            permissions,
            modified,
            names: 1,
            holds: 0,
        }
    }
}

fn is_file(node: Node) -> bool {
    is_in_memory(node) && node & NOT_A_FILE == 0
}

/// What programs do with names in folders in memory, and with the nodes there: files are in `memories`.
pub struct Tree<'a, M> {
    pub folders: &'a mut Folders,
    pub memories: &'a mut Memories<M>,
}

impl<M: Memory> Tree<'_, M> {
    pub fn lookup(&mut self, folder: Node, name: &[u8]) -> Result<(Node, Metadata), HostError> {
        let node = self.folders.find(folder, name)?;
        Ok((node, self.metadata(node)?))
    }

    pub fn metadata(&mut self, node: Node) -> Result<Metadata, HostError> {
        if is_file(node) {
            return self.memories.metadata(node);
        }
        let item = self.folders.item(node)?;
        let (kind, size) = match &item.what {
            What::Folder { .. } => (Kind::Folder, 0),
            What::Link(target) => (Kind::Link, target.len() as u64),
            What::Socket => (Kind::Socket, 0),
            What::Card => (Kind::File, 0),
            What::Text(text) => (Kind::File, text.len() as u64),
        };
        let (names, permissions, modified) = (item.names, item.permissions, item.modified);
        let inside: Vec<Node> = match &item.what {
            What::Folder { entries, .. } => entries.values().copied().collect(),
            _ => Vec::new(),
        };
        // Each folder in it has a link to it, as on Linux.
        let below = inside.iter().filter(|node| {
            let item = self.folders.items.get(node);
            matches!(item.map(|item| &item.what), Some(What::Folder { .. }))
        });
        let links = match kind {
            Kind::Folder if names > 0 => u32::try_from(below.count())
                .unwrap_or(u32::MAX)
                .saturating_add(2),
            _ => names,
        };
        Ok(Metadata {
            kind,
            size,
            permissions,
            links,
            modified,
            to_read: false,
        })
    }

    pub fn list(&mut self, folder: Node) -> Result<Vec<Entry>, HostError> {
        let (entries, _) = self.folders.folder(folder)?;
        let entries = entries.clone().into_iter();
        let entry = |(name, node)| {
            let kind = match self.folders.items.get(&node).map(|item| &item.what) {
                Some(What::Folder { .. }) => Kind::Folder,
                Some(What::Link(_)) => Kind::Link,
                Some(What::Socket) => Kind::Socket,
                Some(What::Card | What::Text(_)) | None => Kind::File,
            };
            Entry { node, kind, name }
        };
        Ok(entries.map(entry).collect())
    }

    pub fn read_link(&mut self, link: Node) -> Result<Vec<u8>, HostError> {
        match self.folders.items.get(&link).map(|item| &item.what) {
            Some(What::Link(target)) => Ok(target.clone()),
            _ => Err(HostError::BadName),
        }
    }

    fn add(&mut self, folder: Node, name: &[u8], item: Item) -> Result<Node, HostError> {
        let node = self.folders.next;
        self.folders.insert(folder, name, node)?;
        self.folders.next = node.saturating_add(1);
        self.folders.items.insert(node, item);
        Ok(node)
    }

    /// `maker` is the process that a file counts for.
    pub fn create(
        &mut self,
        maker: u32,
        folder: Node,
        name: &[u8],
        kind: Kind,
        permissions: u16,
    ) -> Result<Node, HostError> {
        self.folders.check_new(folder, name)?;
        let now = (self.folders.clock)();
        let what = match kind {
            Kind::File => {
                let node = self.memories.create_named(maker, permissions, now);
                self.folders.insert(folder, name, node)?;
                return Ok(node);
            }
            Kind::Folder => What::Folder {
                entries: BTreeMap::new(),
                parent: folder,
            },
            Kind::Socket => What::Socket,
            Kind::Link => return Err(HostError::NotSupported),
        };
        self.add(folder, name, Item::new(what, permissions, now))
    }

    pub fn create_link(
        &mut self,
        folder: Node,
        name: &[u8],
        target: &[u8],
    ) -> Result<(), HostError> {
        self.folders.check_new(folder, name)?;
        let now = (self.folders.clock)();
        let link = Item::new(What::Link(target.into()), 0o777, now);
        self.add(folder, name, link).map(drop)
    }

    pub fn add_name(&mut self, node: Node, folder: Node, name: &[u8]) -> Result<(), HostError> {
        self.folders.check_new(folder, name)?;
        if is_file(node) {
            self.memories.add_name(node)?;
        } else {
            let item = self.folders.item(node)?;
            if matches!(item.what, What::Folder { .. }) {
                return Err(HostError::IsFolder);
            }
            if item.names == 0 {
                return Err(HostError::NotFound);
            }
            item.names = item.names.saturating_add(1);
        }
        self.folders.insert(folder, name, node)
    }

    pub fn remove(&mut self, folder: Node, name: &[u8]) -> Result<(), HostError> {
        let node = self.folders.find(folder, name)?;
        self.folders.check_free(node)?;
        if let Ok((entries, _)) = self.folders.folder(node)
            && !entries.is_empty()
        {
            return Err(HostError::NotEmpty);
        }
        self.folders.take(folder, name)?;
        self.lose_name(node);
        Ok(())
    }

    fn lose_name(&mut self, node: Node) {
        if is_file(node) {
            self.memories.lose_name(node);
        } else if let Ok(item) = self.folders.item(node) {
            item.names = item.names.saturating_sub(1);
            self.folders.drop_unused(node);
        }
    }

    pub fn rename(
        &mut self,
        folder: Node,
        name: &[u8],
        to: Node,
        new: &[u8],
    ) -> Result<(), HostError> {
        let node = self.folders.find(folder, name)?;
        self.folders.check_free(node)?;
        if self.folders.is_inside(to, node) {
            return Err(HostError::BadName);
        }
        match self.folders.find(to, new) {
            Ok(old) if old == node => return Ok(()),
            Ok(old) => {
                let is_folder = |node| self.folders.folder(node).is_ok();
                match [node, old].map(is_folder) {
                    [true, false] => return Err(HostError::NotFolder),
                    [false, true] => return Err(HostError::IsFolder),
                    _ => self.remove(to, new)?,
                }
            }
            Err(HostError::NotFound) => {}
            Err(e) => return Err(e),
        }
        // The old name goes first, so there is room for the new one.
        self.folders.take(folder, name)?;
        if let Err(e) = self.folders.check_new(to, new) {
            self.folders.insert(folder, name, node)?;
            return Err(e);
        }
        self.folders.insert(to, new, node)?;
        if let Ok(item) = self.folders.item(node)
            && let What::Folder { parent, .. } = &mut item.what
        {
            *parent = to;
        }
        Ok(())
    }

    pub fn set_permissions(&mut self, node: Node, permissions: u16) -> Result<(), HostError> {
        if is_file(node) {
            return self.memories.set_permissions(node, permissions);
        }
        self.folders.item(node)?.permissions = permissions;
        Ok(())
    }

    pub fn set_modified(&mut self, node: Node, time: u64) -> Result<(), HostError> {
        if is_file(node) {
            return self.memories.set_modified(node, time);
        }
        self.folders.item(node)?.modified = time;
        Ok(())
    }

    pub fn hold(&mut self, node: Node) {
        if is_file(node) {
            self.memories.hold(node);
        } else if let Ok(item) = self.folders.item(node) {
            item.holds = item.holds.saturating_add(1);
        }
    }

    pub fn release(&mut self, node: Node) {
        if is_file(node) {
            self.memories.release(node);
        } else if let Ok(item) = self.folders.item(node) {
            item.holds = item.holds.saturating_sub(1);
            self.folders.drop_unused(node);
        }
    }

    pub fn read(&mut self, file: Node, offset: u64, out: &mut [u8]) -> Result<usize, HostError> {
        if is_file(file) {
            return self.memories.read(file, offset, out);
        }
        let What::Text(text) = self.folders.item(file)?.what else {
            return Err(HostError::NotSupported);
        };
        let from = usize::try_from(offset).unwrap_or(usize::MAX);
        let rest = text.as_bytes().get(from..).unwrap_or_default();
        let bytes = out.iter_mut().zip(rest);
        Ok(bytes.map(|(to, from)| *to = *from).count())
    }

    pub fn write(&mut self, file: Node, offset: u64, data: &[u8]) -> Result<usize, HostError> {
        let written = self.memories.write(file, offset, data)?;
        self.memories.set_modified(file, (self.folders.clock)())?;
        Ok(written)
    }

    pub fn set_size(&mut self, file: Node, size: u64) -> Result<(), HostError> {
        self.memories.set_size(file, size)?;
        self.memories.set_modified(file, (self.folders.clock)())
    }

    /// Only what was there from the start.
    #[cfg(test)]
    pub fn is_new(&self) -> bool {
        self.folders.is_new() && self.memories.is_empty()
    }
}
