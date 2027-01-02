// SPDX-License-Identifier: MIT OR Apache-2.0
//! The program's files: a folder of Toren's file service, through the tree ops of
//! `../../tfs-protocol.rs`.
//!
//! The service knows nothing of open files, positions and locks. They are kept here, as this is the
//! only program that uses them.

use crate::protocol::{
    APPEND, ERR_DENIED, ERR_EXISTS, ERR_GRANTS_FULL, ERR_INVALID_NAME, ERR_INVALID_RENAME,
    ERR_IS_A_DIRECTORY, ERR_NO_SPACE, ERR_NOT_A_DIRECTORY, ERR_NOT_EMPTY, ERR_NOT_FOUND, FAILURE,
    KIND_DIR, KIND_FILE, KIND_LINK, KIND_SOCKET, META_SIZE, NO_PERMISSIONS, RIGHT_READ,
    RIGHT_WRITE, SHARED_BYTES, TREE_ADD_NAME, TREE_CLOSE_DOOR, TREE_CREATE, TREE_CREATE_LINK,
    TREE_DOOR_FILE, TREE_HOLD, TREE_LIST, TREE_LOOKUP, TREE_MODIFIED, TREE_PERMISSIONS, TREE_READ,
    TREE_READ_LINK, TREE_RELEASE, TREE_REMOVE, TREE_RENAME, TREE_SIZE, TREE_SPACE, TREE_STAT,
    TREE_SYNC, TREE_WALK, TREE_WRITE,
};
use alloc::boxed::Box;
use alloc::collections::BTreeMap;
use alloc::vec::Vec;
use libtoren::wire::{HEADER_SIZE, MAX_MESSAGE};
use toren_linux::ram::OpenFiles;
use toren_linux::shared::HasOpenFiles;
use toren_linux::{
    Entry, Files, HostError, Kind, Lock, LockOwner, Metadata, Node, OpenFile, OpenState, Opened,
    Walk, walk_one,
};

#[path = "told.rs"]
pub mod told;
use told::{AHEAD, Counts, Since, Told};

/// The most that a request or a reply holds.
const PAYLOAD: usize = MAX_MESSAGE - HEADER_SIZE;
/// Reads from this size go through shared memory. Smaller ones cost less as messages.
pub const SHARED_FROM: usize = 4 * PAYLOAD;
/// File contents in one request, after the node and the offset.
pub const PIECE: usize = PAYLOAD - 16;
/// For files that came from somewhere without permissions, such as another program of Toren. They
/// may be run: that is up to the user, and a program can do nothing that this one cannot.
const NEVER_SET: u16 = 0o755;
/// This program, among the owners of locks.
const SELF: u32 = 1;

/// How requests reach the service.
pub trait Service {
    /// Send `op` with the payload in `message[..len]`, and get the reply's op and payload.
    fn call(
        &mut self,
        op: u32,
        message: &mut [u8; PAYLOAD],
        len: usize,
    ) -> Result<(u32, usize), HostError>;

    /// Read from `offset` to `buf`, at most [`SHARED_BYTES`], through shared memory. Fewer only at the
    /// end of the file. Also whether that may be kept (`TREE_READ_SHARED`). `None`: it did not work out, and messages have to do.
    fn read_shared(&mut self, _file: Node, _offset: u64, _buf: &mut [u8]) -> Option<(usize, bool)> {
        None
    }

    /// Write `data`, at most [`SHARED_BYTES`], through shared memory, as `TREE_WRITE` does. Returns where what was written
    /// ends, and how much that is. `None`: this way does not work, and messages have to do from now on.
    fn write_shared(
        &mut self,
        _file: Node,
        _offset: u64,
        _data: &[u8],
    ) -> Option<Result<(u64, usize), HostError>> {
        None
    }

    /// The counts of what changes in the tree (`TREE_COUNTS`), which is the program's `place`. `None`: everything has to be asked.
    fn counts(&mut self, _place: usize) -> Option<Box<dyn Counts>> {
        None
    }
}

/// A node's number has the place that it is in above these bits, and below bit 62, which marks what is not on a disk
/// (`toren_linux::shared`). So the numbers of the first place are the service's own.
const PLACE_BITS: u32 = 56;

/// A folder of the file service, somewhere in what the program sees as one.
struct Place<S> {
    service: S,
    /// The service's number for it.
    root: Node,
    /// What it is called in the first place, which itself is `/`.
    name: Vec<u8>,
    /// The program changes nothing there. The service sees to that; here it gets the right answers.
    to_read: bool,
    /// See [`Disk::hide_times`].
    hides_times: bool,
    told: Told,
    /// Large writes go through shared memory.
    shares_writes: bool,
}

pub struct Disk<S> {
    places: Vec<Place<S>>,
    message: [u8; PAYLOAD],
    /// How often each node is held here. The service only knows that it is.
    held: BTreeMap<Node, u32>,
    opens: OpenFiles,
}

pub fn host_error(code: u32) -> HostError {
    match code {
        ERR_NOT_FOUND => HostError::NotFound,
        ERR_DENIED => HostError::Denied,
        ERR_EXISTS => HostError::Exists,
        ERR_NOT_A_DIRECTORY => HostError::NotFolder,
        ERR_IS_A_DIRECTORY => HostError::IsFolder,
        ERR_NOT_EMPTY => HostError::NotEmpty,
        ERR_NO_SPACE => HostError::NoSpace,
        ERR_INVALID_NAME | ERR_INVALID_RENAME => HostError::BadName,
        ERR_GRANTS_FULL => HostError::NoMemory,
        _ => HostError::Io,
    }
}

fn kind(byte: u8) -> Result<Kind, HostError> {
    match byte {
        KIND_FILE => Ok(Kind::File),
        KIND_DIR => Ok(Kind::Folder),
        KIND_LINK => Ok(Kind::Link),
        KIND_SOCKET => Ok(Kind::Socket),
        _ => Err(HostError::Io),
    }
}

/// Numbers and text from the front of a reply.
struct Fields<'a>(&'a [u8]);

impl<'a> Fields<'a> {
    fn bytes(&mut self, len: usize) -> Result<&'a [u8], HostError> {
        let (first, rest) = self.0.split_at_checked(len).ok_or(HostError::Io)?;
        self.0 = rest;
        Ok(first)
    }

    fn take<const N: usize>(&mut self) -> Result<[u8; N], HostError> {
        let first = self.bytes(N)?.first_chunk().copied();
        first.ok_or(HostError::Io)
    }

    fn u64(&mut self) -> Result<u64, HostError> {
        self.take().map(u64::from_le_bytes)
    }
}

/// The place that `node` is in, and the service's number for it.
fn split(node: Node) -> (usize, Node) {
    (
        (node >> PLACE_BITS) as usize,
        node & ((1 << PLACE_BITS) - 1),
    )
}

/// The other way.
fn join(place: usize, node: Node) -> Result<Node, HostError> {
    if split(node).0 != 0 {
        return Err(HostError::Io);
    }
    Ok((place as u64) << PLACE_BITS | node)
}

fn metadata(reply: &[u8]) -> Result<(Node, Metadata), HostError> {
    if reply.len() != META_SIZE {
        return Err(HostError::Io);
    }
    let mut fields = Fields(reply);
    let (node, size, modified) = (fields.u64()?, fields.u64()?, fields.u64()?);
    let links = u32::from_le_bytes(fields.take()?);
    let permissions = u16::from_le_bytes(fields.take()?);
    let [kind_byte, _] = fields.take()?;
    let kind = kind(kind_byte)?;
    Ok((
        node,
        Metadata {
            kind,
            size: if kind == Kind::Folder { 0 } else { size },
            permissions: match (kind, permissions) {
                (Kind::Link, _) => 0o777,
                (_, NO_PERMISSIONS) => NEVER_SET,
                (_, permissions) => permissions & 0o7777,
            },
            // A folder is also in itself, as `.`.
            links: match (kind, links) {
                (Kind::Folder, 1..) => 2,
                (_, links) => links,
            },
            modified,
            to_read: false,
        },
    ))
}

impl<S: Service> Disk<S> {
    /// `root` came with the capability.
    pub fn new(service: S, root: Node) -> Disk<S> {
        let first = Place {
            service,
            root,
            name: Vec::new(),
            to_read: false,
            hides_times: false,
            told: Told::new(),
            shares_writes: true,
        };
        Disk {
            places: Vec::from([first]),
            message: [0; PAYLOAD],
            held: BTreeMap::new(),
            opens: OpenFiles::default(),
        }
    }

    /// Show the folder `root` of another capability as `name` in `/`, instead of what may be there.
    pub fn add_place(&mut self, name: &[u8], service: S, root: Node, to_read: bool) {
        self.places.push(Place {
            service,
            root,
            name: name.into(),
            to_read,
            hides_times: false,
            told: Told::new(),
            shares_writes: true,
        });
    }

    /// From now on everything in the place `name` was last changed in 1970, as with Flatpak, whose repositories have no times.
    /// What an app brings along was made for that: a list of a folder's icons counts only if it is not older than the folder.
    pub fn hide_times(&mut self, name: &[u8]) {
        for place in self.places.iter_mut().filter(|place| place.name == name) {
            place.hides_times = true;
            // What was heard before has them.
            place.told = Told::new();
        }
    }

    /// The services take no memory from this program.
    #[allow(dead_code)] // tfs-server's tests, which share this file, have no such program
    pub fn write_in_messages(&mut self) {
        self.places
            .iter_mut()
            .for_each(|place| place.shares_writes = false);
    }

    /// Go on with other capabilities for the same places.
    #[allow(dead_code)] // as below
    pub fn set_services(&mut self, services: impl IntoIterator<Item = S>) {
        for (place, service) in self.places.iter_mut().zip(services) {
            place.service = service;
            // Another capability may not lead to everything that the last one did.
            place.told = Told::new();
        }
    }

    #[allow(dead_code)] // as below
    pub fn has_one_place(&self) -> bool {
        self.places.len() == 1
    }

    /// Whether a place has this name, also if nobody may go there now.
    #[allow(dead_code)] // as below
    pub fn has_place(&self, name: &[u8]) -> bool {
        self.places.iter().any(|place| place.name == name)
    }

    /// Forget the last request and its answer, which can hold what is in a file.
    #[allow(dead_code)] // as below
    pub fn wipe(&mut self) {
        self.message.fill(0);
    }

    /// The services of all places, in their order.
    #[allow(dead_code)] // tfs-server's tests, which share this file, know their service
    pub fn services(&self) -> impl ExactSizeIterator<Item = &S> {
        self.places.iter().map(|place| &place.service)
    }

    /// Who has `node`, and its number there.
    #[allow(dead_code)] // as above
    pub fn service_of(&self, node: Node) -> Result<(&S, Node), HostError> {
        let (place, node) = split(node);
        let place = self.places.get(place).ok_or(HostError::NotFound)?;
        Ok((&place.service, node))
    }

    /// Whether large writes to `node` go through shared memory. An error if the program may not change it.
    #[allow(dead_code)] // as above
    pub fn shares_writes(&self, node: Node) -> Result<bool, HostError> {
        self.may_change(node)?;
        let place = self.places.get(split(node).0);
        Ok(place.is_some_and(|place| place.shares_writes))
    }

    /// What the place that `node` is in is called.
    #[allow(dead_code)] // as above
    pub fn place_name(&self, node: Node) -> Option<&[u8]> {
        Some(&self.places.get(split(node).0)?.name)
    }

    /// The path of `node` below the place that it is in, which is empty for the place itself. Only what is open has no name here, so
    /// it is looked for: not further than in this many folders.
    #[allow(dead_code)] // as above
    pub fn path_in_place(&mut self, node: Node) -> Option<Vec<u8>> {
        const FOLDERS: usize = 64;
        let at = split(node).0;
        let root = join(at, self.places.get(at)?.root).ok()?;
        if node == root {
            return Some(Vec::new());
        }
        let mut folders = Vec::from([(root, Vec::new())]);
        let mut next = 0;
        while let Some((folder, path)) = folders.get(next).cloned() {
            next += 1;
            for entry in self.list_place(folder).ok()? {
                let between: &[u8] = if path.is_empty() { b"" } else { b"/" };
                let path = [&path[..], between, &entry.name].concat();
                if entry.node == node {
                    return Some(path);
                }
                if entry.kind == Kind::Folder && folders.len() < FOLDERS {
                    folders.push((entry.node, path));
                }
            }
        }
        None
    }

    /// The place that has this name in `folder`.
    fn place_at(&self, folder: Node, name: &[u8]) -> Option<usize> {
        if folder != self.places[0].root {
            return None;
        }
        let named = |place: &Place<S>| !place.name.is_empty() && place.name == name;
        self.places.iter().position(named)
    }

    /// Whether the program may change anything where `node` is.
    fn may_change(&self, node: Node) -> Result<(), HostError> {
        match self.places.get(split(node).0) {
            Some(place) if place.to_read => Err(HostError::ReadOnly),
            Some(_) => Ok(()),
            None => Err(HostError::NotFound),
        }
    }

    /// The service's number for `other`, which has to be in the same place as `node`.
    fn beside(&self, node: Node, other: Node) -> Result<Node, HostError> {
        let ((place, _), (other_place, other)) = (split(node), split(other));
        match place == other_place {
            true => Ok(other),
            false if place.max(other_place) < self.places.len() => Err(HostError::OtherPlace),
            false => Err(HostError::NotFound),
        }
    }

    /// Whether `folder` can have something new called `name`.
    fn may_create(&self, folder: Node, name: &[u8]) -> Result<(), HostError> {
        if self.place_at(folder, name).is_some() {
            return Err(HostError::Exists);
        }
        self.may_change(folder)
    }

    /// Whether `name` can go from `folder`.
    fn may_remove(&self, folder: Node, name: &[u8]) -> Result<(), HostError> {
        if self.place_at(folder, name).is_some() {
            return Err(HostError::Busy);
        }
        self.may_change(folder)
    }

    /// What the service says about a node, as the program sees it.
    fn seen(&self, place: usize, reply: (Node, Metadata)) -> Result<(Node, Metadata), HostError> {
        let (node, mut metadata) = reply;
        if self.places[place].to_read && metadata.kind != Kind::Link {
            metadata.to_read = true;
        }
        if self.places[place].hides_times {
            metadata.modified = 0;
        }
        Ok((join(place, node)?, metadata))
    }

    /// `doors` has one for each place. From now on the one where `file` is, which is held here, leads to it, for no more
    /// than this. For neither: not any more.
    pub fn set_door_file(
        &mut self,
        doors: &[u64],
        file: Node,
        read: bool,
        write: bool,
    ) -> Result<(), HostError> {
        let rights = if read { RIGHT_READ } else { 0 } | if write { RIGHT_WRITE } else { 0 };
        let (place, file) = split(file);
        let door = doors.get(place).ok_or(HostError::NotFound)?;
        let parts: [&[u8]; 2] = [&file.to_le_bytes(), &[rights]];
        self.send(place, TREE_DOOR_FILE, &door.to_le_bytes(), &parts)
            .map(drop)
    }

    /// Whoever is behind the door at `place` has no files there from now on.
    pub fn close_door(&mut self, place: usize, door: u64) -> Result<(), HostError> {
        self.send(place, TREE_CLOSE_DOOR, &door.to_le_bytes(), &[])
            .map(drop)
    }

    /// Before a question whose answer may be kept.
    fn before(&mut self, node: Node) {
        let at = split(node).0;
        if let Some(place) = self.places.get_mut(at)
            && place.told.asks()
        {
            let counts = place.service.counts(at);
            place.told.count_with(counts);
        }
    }

    fn told(&mut self, node: Node) -> Option<(&mut Told, Node)> {
        let (place, node) = split(node);
        Some((&mut self.places.get_mut(place)?.told, node))
    }

    fn keep_node(&mut self, node: Node, metadata: Metadata) {
        if let Some((told, node)) = self.told(node) {
            told.keep_node(node, metadata);
        }
    }

    fn keep_name(&mut self, folder: Node, name: &[u8], node: Option<Node>) {
        if let Some((told, folder)) = self.told(folder) {
            told.keep_name(folder, name, node);
        }
    }

    /// What a folder contains, without the other places.
    fn list_place(&mut self, folder: Node) -> Result<Vec<Entry>, HostError> {
        if let Some((told, node)) = self.told(folder)
            && let Some(entries) = told.list(node)
        {
            return Ok(entries.into());
        }
        self.before(folder);
        let place = split(folder).0;
        let mut entries = Vec::new();
        loop {
            let start = u32::try_from(entries.len()).map_err(|_| HostError::NoMemory)?;
            let reply = self.call(folder, TREE_LIST, &[&start.to_le_bytes()])?;
            let mut fields = Fields(reply);
            let total = u32::from_le_bytes(fields.take()?);
            let before = entries.len();
            while !fields.0.is_empty() {
                let node = fields.u64()?;
                let [kind_byte, len] = fields.take()?;
                entries.push(Entry {
                    node: join(place, node)?,
                    kind: kind(kind_byte)?,
                    name: fields.bytes(len.into())?.into(),
                });
            }
            if entries.len() >= total as usize || entries.len() == before {
                break;
            }
        }
        if let Some((told, node)) = self.told(folder) {
            told.keep_list(node, &entries);
        }
        Ok(entries)
    }

    /// What the service said about `node`, if it would say the same now.
    fn known(&mut self, node: Node) -> Option<Metadata> {
        let (told, node) = self.told(node)?;
        told.node(node)
    }

    fn known_name(&mut self, folder: Node, name: &[u8]) -> Option<Option<(Node, Metadata)>> {
        let (told, folder) = self.told(folder)?;
        match told.name(folder, name)? {
            Some(node) => Some(Some((node, self.known(node)?))),
            None => Some(None),
        }
    }

    /// [`Files::walk`] as far as it is known. `None`: not even the first name is.
    fn known_walk(
        &mut self,
        folder: Node,
        known: Option<Metadata>,
        names: &[&[u8]],
    ) -> Option<Walk> {
        let mut walk = Walk {
            folder: match known {
                Some(metadata) => metadata,
                None => self.known(folder)?,
            },
            found: Vec::new(),
            missing: false,
        };
        let mut at = folder;
        for name in names {
            match self.known_name(at, name) {
                Some(Some((node, metadata))) => {
                    walk.found.push((node, metadata));
                    if metadata.kind != Kind::Folder {
                        break;
                    }
                    at = node;
                }
                Some(None) => {
                    walk.missing = true;
                    break;
                }
                None => break,
            }
        }
        (walk.missing || !walk.found.is_empty()).then_some(walk)
    }

    /// Send a request about `node`, which goes first, to who has it, and get the reply's payload.
    fn call(&mut self, node: Node, op: u32, parts: &[&[u8]]) -> Result<&[u8], HostError> {
        let (place, node) = split(node);
        self.send(place, op, &node.to_le_bytes(), parts)
    }

    fn send(
        &mut self,
        place: usize,
        op: u32,
        first: &[u8],
        parts: &[&[u8]],
    ) -> Result<&[u8], HostError> {
        let place = self.places.get_mut(place).ok_or(HostError::NotFound)?;
        let mut len = 0;
        for part in [&[first], parts].into_iter().flatten() {
            let end = len + part.len();
            // Only names and targets can be too long.
            let room = self.message.get_mut(len..end).ok_or(HostError::BadName)?;
            room.copy_from_slice(part);
            len = end;
        }
        let (answer, len) = place.service.call(op, &mut self.message, len)?;
        let reply = self.message.get(..len).ok_or(HostError::Io)?;
        if answer == op {
            return Ok(reply);
        }
        match (answer, reply.first_chunk()) {
            (FAILURE, Some(code)) => Err(host_error(u32::from_le_bytes(*code))),
            _ => Err(HostError::Io),
        }
    }

    fn change(&mut self, node: Node, op: u32, parts: &[&[u8]]) -> Result<(), HostError> {
        self.call(node, op, parts).map(drop)
    }

    fn read_shared(&mut self, file: Node, offset: u64, buf: &mut [u8]) -> Option<(usize, bool)> {
        let (place, file) = split(file);
        let service = &mut self.places.get_mut(place)?.service;
        service.read_shared(file, offset, buf)
    }

    /// Read from `at` what was read ahead. `None`: the service has to be asked.
    pub fn read_kept(&mut self, file: Node, at: u64, buf: &mut [u8]) -> Option<usize> {
        let (told, file) = self.told(file)?;
        told.read(file, at, buf)
    }

    /// Whether to read [`AHEAD`] bytes from `at`, and not only `len`, and give them to [`Self::keep_part`].
    pub fn reads_on(&mut self, file: Node, at: u64, len: usize) -> Option<Since> {
        self.before(file);
        let (told, file) = self.told(file)?;
        told.reads_on(file, at, len)
    }

    pub fn keep_part(&mut self, file: Node, start: u64, since: Since, value: Vec<u8>) {
        if let Some((told, file)) = self.told(file) {
            told.keep_part(file, start, since, value);
        }
    }

    /// Read from `at`, and more than that for the next time. `None`: it has to be read in the usual way.
    fn read_ahead(&mut self, file: Node, at: u64, buf: &mut [u8]) -> Option<usize> {
        let since = self.reads_on(file, at, buf.len())?;
        let mut value = alloc::vec![0; AHEAD];
        let (there, can_be_kept) = self.read_shared(file, at, &mut value)?;
        value.truncate(there);
        let n = there.min(buf.len());
        buf[..n].copy_from_slice(&value[..n]);
        if can_be_kept {
            self.keep_part(file, at, since, value);
        }
        Some(n)
    }

    fn write_shared(&mut self, file: Node, offset: u64, data: &[u8]) -> Option<(u64, usize)> {
        let (place, file) = split(file);
        let place = self.places.get_mut(place)?;
        if !place.shares_writes {
            return None;
        }
        let written = place.service.write_shared(file, offset, data);
        place.shares_writes = written.is_some();
        // After an error messages tell how much there was room for.
        written?.ok()
    }

    /// Write at `offset`, or with [`APPEND`] at the end. Returns how much, and where that ends.
    fn write_at(
        &mut self,
        file: Node,
        offset: u64,
        data: &[u8],
    ) -> Result<(usize, u64), HostError> {
        self.may_change(file)?;
        let mut done = 0;
        let mut end = offset;
        while done < data.len() {
            let at = if offset == APPEND { APPEND } else { end };
            let rest = &data[done..];
            if rest.len() >= SHARED_FROM {
                let piece = &rest[..rest.len().min(SHARED_BYTES)];
                // Of a piece that did not fit there can be less.
                if let Some((now, written @ 1..)) = self.write_shared(file, at, piece) {
                    end = now;
                    done += written;
                    continue;
                }
            }
            let piece = &rest[..rest.len().min(PIECE)];
            let reply = self.call(file, TREE_WRITE, &[&at.to_le_bytes(), piece]);
            end = match reply.and_then(|r| Fields(r).u64()) {
                Ok(end) => end,
                // The program tries again with the rest, and gets the error then.
                Err(_) if done > 0 => break,
                Err(e) => return Err(e),
            };
            done += piece.len();
        }
        Ok((done, end))
    }
}

/// A name with its length in front.
fn counted(name: &[u8]) -> Result<[u8; 1], HostError> {
    let len = u8::try_from(name.len()).map_err(|_| HostError::BadName)?;
    Ok([len])
}

impl<S: Service> HasOpenFiles for Disk<S> {
    fn open_files(&mut self) -> &mut OpenFiles {
        &mut self.opens
    }
}

impl<S: Service> Files for Disk<S> {
    fn root(&mut self) -> Node {
        self.places[0].root
    }

    fn lookup(&mut self, folder: Node, name: &[u8]) -> Result<(Node, Metadata), HostError> {
        if let Some(place) = self.place_at(folder, name) {
            let node = join(place, self.places[place].root)?;
            return Ok((node, self.metadata(node)?));
        }
        if let Some(found) = self.known_name(folder, name) {
            return found.ok_or(HostError::NotFound);
        }
        self.before(folder);
        // That nothing has the name is not kept: the answer is the same if the folder is gone.
        let found = metadata(self.call(folder, TREE_LOOKUP, &[name])?)?;
        let (node, metadata) = self.seen(split(folder).0, found)?;
        self.keep_node(node, metadata);
        self.keep_name(folder, name, Some(node));
        Ok((node, metadata))
    }

    fn walk(
        &mut self,
        folder: Node,
        known: Option<Metadata>,
        names: &[&[u8]],
    ) -> Result<Walk, HostError> {
        let first = names.first().ok_or(HostError::NotFound)?;
        if self.place_at(folder, first).is_some() {
            return walk_one(self, folder, known, names);
        }
        if let Some(mut walk) = self.known_walk(folder, known, names) {
            // The rest has to be asked for.
            if !walk.missing
                && let Some((last, metadata)) = walk.found.last().copied()
                && metadata.kind == Kind::Folder
                && let Some(rest @ [_, ..]) = names.get(walk.found.len()..)
                && let Ok(more) = self.walk(last, Some(metadata), rest)
            {
                walk.found.extend(more.found);
                walk.missing = more.missing;
            }
            return Ok(walk);
        }
        self.before(folder);
        let from = folder;
        let place = split(folder).0;
        // As many as fit. The library asks for the others after these.
        let mut len = size_of::<Node>();
        let names = names.iter().take_while(|name| {
            len += name.len() + 1;
            len <= PAYLOAD
        });
        let names: Vec<&[u8]> = names.copied().collect();
        let path = names.join(&b'/');
        let reply = self.call(folder, TREE_WALK, &[&path])?;
        let (parts, end) = reply.as_chunks::<META_SIZE>();
        let missing = !end.is_empty();
        let found: Result<Vec<_>, _> = parts.iter().map(|part| metadata(part)).collect();
        let mut found = found?.into_iter().map(|found| self.seen(place, found));
        let (_, folder) = found.next().ok_or(HostError::Io)??;
        let found = found.collect::<Result<Vec<_>, _>>()?;
        self.keep_node(from, folder);
        let mut at = from;
        for ((node, metadata), name) in found.iter().zip(&names) {
            self.keep_node(*node, *metadata);
            self.keep_name(at, name, Some(*node));
            at = *node;
        }
        if missing && let Some(name) = names.get(found.len()) {
            self.keep_name(at, name, None);
        }
        Ok(Walk {
            folder,
            found,
            missing,
        })
    }

    fn metadata(&mut self, node: Node) -> Result<Metadata, HostError> {
        if let Some(metadata) = self.known(node) {
            return Ok(metadata);
        }
        self.before(node);
        let found = metadata(self.call(node, TREE_STAT, &[])?)?;
        let metadata = self.seen(split(node).0, found)?.1;
        self.keep_node(node, metadata);
        Ok(metadata)
    }

    fn list(&mut self, folder: Node) -> Result<Vec<Entry>, HostError> {
        let mut entries = self.list_place(folder)?;
        if folder == self.root() {
            entries.retain(|entry| self.place_at(folder, &entry.name).is_none());
            for (at, place) in self.places.iter().enumerate().skip(1) {
                entries.push(Entry {
                    node: join(at, place.root)?,
                    kind: Kind::Folder,
                    name: place.name.clone(),
                });
            }
        }
        Ok(entries)
    }

    fn read_file(&mut self, file: Node, offset: u64, buf: &mut [u8]) -> Result<usize, HostError> {
        let known = self.read_kept(file, offset, buf);
        if let Some(n) = known.or_else(|| self.read_ahead(file, offset, buf)) {
            return Ok(n);
        }
        let mut done = 0;
        while done < buf.len() {
            let Some(at) = offset.checked_add(done as u64) else {
                break;
            };
            let rest = &mut buf[done..];
            if rest.len() >= SHARED_FROM {
                let len = rest.len().min(SHARED_BYTES);
                if let Some((n, _)) = self.read_shared(file, at, &mut rest[..len]) {
                    done += n;
                    if n < len {
                        break;
                    }
                    continue;
                }
            }
            let len = rest.len().min(PAYLOAD);
            let piece = &mut rest[..len];
            let len = len as u32;
            let parts: [&[u8]; 2] = [&at.to_le_bytes(), &len.to_le_bytes()];
            let reply = match self.call(file, TREE_READ, &parts) {
                Ok(reply) => reply,
                Err(_) if done > 0 => break,
                Err(e) => return Err(e),
            };
            let room = piece.get_mut(..reply.len()).ok_or(HostError::Io)?;
            room.copy_from_slice(reply);
            done += reply.len();
            if reply.len() < len as usize {
                break;
            }
        }
        Ok(done)
    }

    fn write_file(&mut self, file: Node, offset: u64, data: &[u8]) -> Result<usize, HostError> {
        if offset == APPEND {
            return Err(HostError::TooLarge);
        }
        Ok(self.write_at(file, offset, data)?.0)
    }

    fn set_size(&mut self, file: Node, size: u64) -> Result<(), HostError> {
        self.may_change(file)?;
        self.change(file, TREE_SIZE, &[&size.to_le_bytes()])
    }

    fn read_link(&mut self, link: Node) -> Result<Vec<u8>, HostError> {
        if let Some((told, node)) = self.told(link)
            && let Some(target) = told.link(node)
        {
            return Ok(target.into());
        }
        self.before(link);
        let target = Vec::from(self.call(link, TREE_READ_LINK, &[])?);
        if let Some((told, node)) = self.told(link) {
            told.keep_link(node, &target);
        }
        Ok(target)
    }

    fn create(
        &mut self,
        folder: Node,
        name: &[u8],
        kind: Kind,
        permissions: u16,
    ) -> Result<Node, HostError> {
        let kind = match kind {
            Kind::File => KIND_FILE,
            Kind::Folder => KIND_DIR,
            Kind::Socket => KIND_SOCKET,
            Kind::Link => return Err(HostError::NotSupported),
        };
        self.may_create(folder, name)?;
        let permissions = permissions.to_le_bytes();
        let reply = self.call(folder, TREE_CREATE, &[&[kind], &permissions, name])?;
        join(split(folder).0, metadata(reply)?.0)
    }

    fn create_link(&mut self, folder: Node, name: &[u8], target: &[u8]) -> Result<(), HostError> {
        self.may_create(folder, name)?;
        self.change(folder, TREE_CREATE_LINK, &[&counted(name)?, name, target])
    }

    fn add_name(&mut self, file: Node, folder: Node, name: &[u8]) -> Result<(), HostError> {
        self.may_create(folder, name)?;
        let to = self.beside(file, folder)?;
        self.change(file, TREE_ADD_NAME, &[&to.to_le_bytes(), name])
    }

    fn remove(&mut self, folder: Node, name: &[u8]) -> Result<(), HostError> {
        self.may_remove(folder, name)?;
        self.change(folder, TREE_REMOVE, &[name])
    }

    fn rename(&mut self, folder: Node, name: &[u8], to: Node, new: &[u8]) -> Result<(), HostError> {
        let there = self.beside(folder, to)?;
        self.may_remove(folder, name)?;
        self.may_remove(to, new)?;
        let parts: [&[u8]; 4] = [&there.to_le_bytes(), &counted(name)?, name, new];
        self.change(folder, TREE_RENAME, &parts)
    }

    fn set_permissions(&mut self, node: Node, permissions: u16) -> Result<(), HostError> {
        self.may_change(node)?;
        self.change(node, TREE_PERMISSIONS, &[&permissions.to_le_bytes()])
    }

    fn set_modified(&mut self, node: Node, time: u64) -> Result<(), HostError> {
        self.may_change(node)?;
        self.change(node, TREE_MODIFIED, &[&time.to_le_bytes()])
    }

    /// If the service cannot hold it, or it is gone, the program finds out when it uses the node.
    fn hold(&mut self, node: Node) {
        let count = self.held.entry(node).or_default();
        *count += 1;
        if *count == 1 {
            let _ = self.change(node, TREE_HOLD, &[]);
        }
    }

    fn release(&mut self, node: Node) {
        let count = self.held.get_mut(&node).expect("a node that is held");
        *count -= 1;
        if *count == 0 {
            self.held.remove(&node);
            let _ = self.change(node, TREE_RELEASE, &[]);
        }
    }

    fn open(&mut self, flags: u32, file: Option<Opened>) -> OpenFile {
        self.opens.open(flags, file)
    }

    fn open_state(&mut self, open: OpenFile) -> OpenState {
        *self.opens.state(open)
    }

    fn set_open_state(&mut self, open: OpenFile, state: OpenState) {
        *self.opens.state(open) = state;
    }

    fn hold_open(&mut self, open: OpenFile) {
        self.opens.hold(open);
    }

    fn release_open(&mut self, open: OpenFile) {
        self.opens.release(open);
    }

    fn read_next(
        &mut self,
        open: OpenFile,
        file: Node,
        buf: &mut [u8],
    ) -> Result<usize, HostError> {
        let position = self.open_state(open).position;
        let n = self.read_file(file, position, buf)?;
        self.opens.state(open).position += n as u64;
        Ok(n)
    }

    fn write_next(&mut self, open: OpenFile, file: Node, data: &[u8]) -> Result<usize, HostError> {
        let position = self.open_state(open).position;
        let n = self.write_file(file, position, data)?;
        self.opens.state(open).position += n as u64;
        Ok(n)
    }

    fn append(&mut self, file: Node, data: &[u8]) -> Result<(usize, u64), HostError> {
        self.write_at(file, APPEND, data)
    }

    fn lock(&mut self, file: Node, lock: Lock) -> Result<bool, HostError> {
        Ok(self.opens.locks.lock(SELF, file, lock))
    }

    fn unlock(
        &mut self,
        file: Node,
        owner: LockOwner,
        start: u64,
        end: u64,
    ) -> Result<(), HostError> {
        self.opens.locks.unlock(SELF, file, owner, start, end);
        Ok(())
    }

    fn find_lock(&mut self, file: Node, lock: Lock) -> Option<(Lock, u32)> {
        self.opens.locks.find(SELF, file, lock)
    }

    fn sync(&mut self) -> Result<(), HostError> {
        // The places are all of one disk.
        self.send(0, TREE_SYNC, &[], &[]).map(drop)
    }

    fn space(&mut self) -> (u64, u64) {
        let both = |reply| {
            let mut fields = Fields(reply);
            Ok((fields.u64()?, fields.u64()?))
        };
        self.send(0, TREE_SPACE, &[], &[])
            .and_then(both)
            .unwrap_or_default()
    }
}
