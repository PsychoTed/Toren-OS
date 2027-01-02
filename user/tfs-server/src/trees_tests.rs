// SPDX-License-Identifier: MIT OR Apache-2.0
//! The file trees, through the client that Linux programs use (`../../linux-runtime/src/files.rs`):
//! the same operations as on the library's own files in memory must give the same.

use super::*;
use crate::files::told::Counts;
use crate::files::{Disk, Service as Channel};
use crate::protocol::{
    COUNTS, ERR_BUSY, ERR_DENIED, ERR_GRANTS_FULL, ERR_LOST, ERR_MALFORMED, ERR_REVOKED, FAILURE,
    GRANT, KIND_FILE, MAP_IF_WRITTEN, MAP_OR_COPY, PICKED, PICKED_FILE, RIGHT_READ, RIGHT_WRITE,
    SHARED_BYTES, TREE_ADD_NAME, TREE_CLOSE_DOOR, TREE_COUNTS, TREE_CREATE, TREE_CREATE_LINK,
    TREE_DOOR, TREE_DOOR_FILE, TREE_HOLD, TREE_IN_USE, TREE_LIST, TREE_LOOKUP, TREE_MAKE_ROOM,
    TREE_MAP, TREE_MODIFIED, TREE_PAGES, TREE_PERMISSIONS, TREE_PICKS, TREE_READ, TREE_READ_SHARED,
    TREE_RELEASE, TREE_REMOVE, TREE_RENAME, TREE_SIZE, TREE_SPACE, TREE_STAT, TREE_SYNC, TREE_WALK,
    TREE_WRITE, TREE_WRITE_SHARED, count_of,
};
use crate::service::doors::{MAX_DOOR_FILES, MAX_DOORS};
use crate::service::kept::{Lent, Look};
use crate::service::mapped::{PARTS, PARTS_FOR_COPIES, Pages};
use crate::service::trees::REMOVE_STEP;
use alloc::rc::Rc;
use alloc::vec::Vec;
use core::cell::{Cell, RefCell};
use proptest::prelude::*;
use std::format;
use tfs::dev::{BlockDevice, IoError, MemDevice};
use tfs::format::BLOCK_SIZE;
use tfs::fs::ROOT_OBJ;
use toren_linux::ram::Tree;
use toren_linux::{Files, HostError, Kind, Node};

const SECOND: u64 = 1_000_000_000;

type Shared = Rc<RefCell<(Service, u64)>>;

/// Tree `id` of a service, whose clock is beside it.
struct Client(Shared, usize);

impl Channel for Client {
    fn call(
        &mut self,
        op: u32,
        message: &mut [u8; 4080],
        len: usize,
    ) -> Result<(u32, usize), HostError> {
        let (service, now) = &mut *self.0.borrow_mut();
        let request = message[..len].to_vec();
        let answer = service.handle_tree(self.1, op, &request, message, *now);
        service.tell_changes();
        Ok(answer)
    }

    fn counts(&mut self, _place: usize) -> Option<Box<dyn Counts>> {
        counts(&self.0, self.1)
    }
}

struct CountsPage([Cell<u64>; COUNTS]);

impl told::Counts for CountsPage {
    fn raise(&self, at: usize) {
        self.0[at].update(|count| count + 1);
    }
    fn share(&self) -> Result<libtoren::OwnedHandle, libtoren::Error> {
        Err(libtoren::Error::NotSupported)
    }
    fn read(&self, at: usize) -> u64 {
        self.0[at].get()
    }
}

/// The page of tree `.1`, as its clients see it.
struct ReadCounts(Shared, usize);

impl Counts for ReadCounts {
    fn read(&self, at: usize) -> u64 {
        let service = &self.0.borrow().0;
        let tree = service.trees.list.get(&self.1);
        let counts = tree.and_then(|tree| tree.counts.as_ref());
        counts.map_or(0, |counts| counts.read(at))
    }
}

/// `TREE_COUNTS`, checked as the server does it.
fn counts(shared: &Shared, id: usize) -> Option<Box<dyn Counts>> {
    let service = &mut shared.borrow_mut().0;
    service.check(id, None, TREE_COUNTS, b"").ok()?;
    let make = || Some(Box::new(CountsPage([const { Cell::new(0) }; COUNTS])) as Box<_>);
    service.lend_counts(id, b"", make).ok()?;
    Some(Box::new(ReadCounts(shared.clone(), id)))
}

fn service() -> Shared {
    let mut service = Service::new(2048, [7; 32], 1).unwrap();
    service
        .mutate(b"/linux", |fs, vol, dir, name| {
            fs.mkdir(vol, dir, name).map(drop)
        })
        .unwrap();
    service.keep_reads(|data| {
        MADE.set(MADE.get() + 1);
        Some(Box::new(Page(data.to_vec(), Seen::default())))
    });
    Rc::new(RefCell::new((service, 5)))
}

std::thread_local! {
    /// How many parts were kept for those who read.
    static MADE: core::cell::Cell<usize> = const { core::cell::Cell::new(0) };
}

fn open(shared: &Shared, id: usize) -> Disk<Client> {
    let root = shared
        .borrow_mut()
        .0
        .open_tree(id, b"/linux", 5, false)
        .unwrap();
    Disk::new(Client(shared.clone(), id), root)
}

fn request(shared: &Shared, id: usize, op: u32, parts: &[&[u8]]) -> (u32, Vec<u8>) {
    let (service, now) = &mut *shared.borrow_mut();
    let mut out = [0; MAX_REPLY];
    let (op, len) = service.handle_tree(id, op, &parts.concat(), &mut out, *now);
    service.tell_changes();
    (op, out[..len].to_vec())
}

fn refused(code: u32) -> (u32, Vec<u8>) {
    (FAILURE, code.to_le_bytes().to_vec())
}

/// The state after a crash now: a new mount of what is on the disk.
fn after_crash(shared: &Shared) -> Service {
    let (service, _) = &mut *shared.borrow_mut();
    let (fs, _) = service.fs().unwrap();
    let device = fs.tree().pool().device_mut().unwrap().clone();
    Service::mount(device, 9).unwrap()
}

fn read(service: &mut Service, path: &[u8]) -> Result<Vec<u8>, Code> {
    let mut out = [0; MAX_REPLY];
    let len = service.read(0, path, &mut out)?;
    Ok(out[8..len].to_vec())
}

fn unlinked(service: &mut Service) -> usize {
    let (fs, vol) = service.fs().unwrap();
    let folder = fs.resolve(vol, access::UNLINKED_ROOT).unwrap();
    fs.read_dir(vol, folder).unwrap().len()
}

#[test]
fn a_tree_ends_at_its_folder() {
    let shared = service();
    let mut files = open(&shared, 0);
    let root = files.root();
    let secret = {
        let (service, _) = &mut *shared.borrow_mut();
        service.write(b"/secret", 0, b"text").unwrap();
        let (fs, vol) = service.fs().unwrap();
        fs.resolve(vol, b"/secret").unwrap()
    };
    let inside = files.create(root, b"f", Kind::File, 0o644).unwrap();
    // A guessed number does not help, not even that of an object in another client's use.
    for node in [ROOT_OBJ, secret, 0, u64::MAX] {
        assert_eq!(files.metadata(node), Err(HostError::NotFound));
        assert_eq!(files.lookup(node, b"secret"), Err(HostError::NotFound));
        assert_eq!(files.add_name(node, root, b"n"), Err(HostError::NotFound));
        assert_eq!(files.add_name(inside, node, b"n"), Err(HostError::NotFound));
        assert_eq!(
            files.rename(root, b"f", node, b"n"),
            Err(HostError::NotFound)
        );
        let hold = request(&shared, 0, TREE_HOLD, &[&node.to_le_bytes()]);
        assert_eq!(hold, refused(ERR_NOT_FOUND));
    }
    let mut other = open(&shared, 1);
    assert_eq!(other.metadata(inside), Err(HostError::NotFound));
    assert_eq!(other.lookup(root, b"f").map(|found| found.0), Ok(inside));
    // Names cannot lead out, and a link is only text.
    for name in [&b".."[..], b".", b"", b"a/b", b"../secret"] {
        assert_eq!(files.lookup(root, name), Err(HostError::BadName));
    }
    files.create_link(root, b"l", b"/secret").unwrap();
    let (link, _) = files.lookup(root, b"l").unwrap();
    assert_eq!(files.read_link(link).unwrap(), b"/secret");
    assert!(files.lookup(link, b"x").is_err());
    assert!(files.read_file(link, 0, &mut [0; 4]).is_err());
}

#[test]
fn trees_are_refused_where_they_could_show_too_much() {
    let shared = service();
    let (service, _) = &mut *shared.borrow_mut();
    for path in [&b"/"[..], b"/config", b"/config/powerbox", b"/linux/.."] {
        assert_eq!(
            service.open_tree(0, path, 5, false),
            Err(crate::protocol::ERR_DENIED)
        );
    }
    assert_eq!(service.open_tree(0, b"/none", 5, false), Err(ERR_NOT_FOUND));
    assert_eq!(
        service.open_tree(0, b"/readme.txt", 5, false),
        Err(ERR_NOT_A_DIRECTORY)
    );
    for id in 0..trees::MAX_TREES {
        service.open_tree(id, b"/linux", 5, false).unwrap();
    }
    let more = service.open_tree(trees::MAX_TREES, b"/linux", 5, false);
    assert_eq!(more, Err(ERR_GRANTS_FULL));
}

#[test]
fn one_at_a_time_installs() {
    let shared = service();
    let (service, _) = &mut *shared.borrow_mut();
    let make =
        |fs: &mut tfs::fs::Fs<MemDevice>, vol, dir, name: &[u8]| fs.mkdir(vol, dir, name).map(drop);
    service.mutate(b"/apps", make).unwrap();
    service.mutate(b"/apps/linux", make).unwrap();
    service.open_tree(0, b"/apps", 5, false).unwrap();
    assert_eq!(service.open_tree(1, b"/apps/", 5, false), Err(ERR_BUSY));
    // Who only runs a program has a folder further down.
    service.open_tree(1, b"/apps/linux", 5, false).unwrap();
    service.close_tree(0);
    service.open_tree(0, b"/apps", 5, false).unwrap();
}

/// What installs apps does not take away the files of one that runs.
#[test]
fn a_folder_that_a_program_has_is_in_use_wherever_it_is_moved() {
    let shared = service();
    let mut files = open(&shared, 0);
    let root = files.root();
    let folder = |files: &mut Disk<Client>, above, name| {
        files.create(above, name, Kind::Folder, 0o755).unwrap()
    };
    let app = folder(&mut files, root, b"app");
    let inner = folder(&mut files, app, b"files");
    let other = folder(&mut files, root, b"other");
    let is_used = |id, node: u64| request(&shared, id, TREE_IN_USE, &[&node.to_le_bytes()]);
    let answer = |used| (TREE_IN_USE, Vec::from([u8::from(used)]));
    // One's own tree does not count.
    assert_eq!(is_used(0, app), answer(false));
    shared
        .borrow_mut()
        .0
        .open_tree(1, b"/linux/app/files", 5, true)
        .unwrap();
    files.rename(root, b"app", other, b"old").unwrap();
    for (node, used) in [(app, true), (inner, true), (other, true), (root, true)] {
        assert_eq!(is_used(0, node), answer(used));
    }
    let empty = folder(&mut files, app, b"empty");
    assert_eq!(is_used(0, empty), answer(false));
    // It learns nothing of what it does not know.
    assert_eq!(is_used(1, root), refused(ERR_NOT_FOUND));
    shared.borrow_mut().0.close_tree(1);
    assert_eq!(is_used(0, app), answer(false));
}

/// What was removed stays for those who hold it, whoever removed it, and leaves nothing behind.
#[test]
fn open_files_outlive_their_names() {
    let shared = service();
    let mut files = open(&shared, 0);
    let mut other = open(&shared, 1);
    let root = files.root();
    let mut nodes = Vec::new();
    for name in [b"a", b"b", b"c", b"d"] {
        let node = files.create(root, name, Kind::File, 0o600).unwrap();
        files.write_file(node, 0, name).unwrap();
        files.hold(node);
        nodes.push(node);
    }
    assert_eq!(other.lookup(root, b"a").map(|found| found.0), Ok(nodes[0]));
    other.hold(nodes[0]);
    // Removed here, there, by the shell, and replaced.
    files.remove(root, b"a").unwrap();
    other.remove(root, b"b").unwrap();
    shared.borrow_mut().0.remove(b"/linux/c").unwrap();
    files.create(root, b"new", Kind::File, 0o600).unwrap();
    files.rename(root, b"new", root, b"d").unwrap();
    assert_eq!(unlinked(&mut shared.borrow_mut().0), 4);
    for (node, name) in nodes.iter().zip([b"a", b"b", b"c", b"d"]) {
        let mut buf = [0; 4];
        assert_eq!(files.read_file(*node, 0, &mut buf), Ok(1));
        assert_eq!(&buf[..1], name);
        assert_eq!(files.metadata(*node).unwrap().links, 0);
        assert_eq!(files.write_file(*node, 1, b"more"), Ok(4));
        let named = files.add_name(*node, root, b"again");
        assert_eq!(named, Err(HostError::NotFound));
    }
    // The last one to let go decides.
    files.release(nodes[0]);
    assert_eq!(other.metadata(nodes[0]).unwrap().size, 5);
    other.release(nodes[0]);
    files.release(nodes[1]);
    assert_eq!(unlinked(&mut shared.borrow_mut().0), 2);
    assert_eq!(files.metadata(nodes[1]), Err(HostError::NotFound));
    // After a crash the mount does it, and otherwise the end of the client.
    files.sync().unwrap();
    assert_eq!(unlinked(&mut after_crash(&shared)), 0);
    shared.borrow_mut().0.close_tree(0);
    assert_eq!(unlinked(&mut shared.borrow_mut().0), 0);

    // A folder that is held is empty and takes nothing new.
    let folder = other.create(root, b"dir", Kind::Folder, 0o700).unwrap();
    other.hold(folder);
    other.remove(root, b"dir").unwrap();
    let metadata = other.metadata(folder).unwrap();
    assert_eq!((metadata.kind, metadata.links), (Kind::Folder, 0));
    assert_eq!(other.list(folder), Ok(Vec::new()));
    let made = other.create(folder, b"f", Kind::File, 0o600);
    assert_eq!(made, Err(HostError::NotFound));
    other.release(folder);
    assert_eq!(other.metadata(folder), Err(HostError::NotFound));
}

#[test]
fn changes_are_saved_together_and_soon() {
    let shared = service();
    let mut files = open(&shared, 0);
    let root = files.root();
    let commits = |shared: &Shared| shared.borrow_mut().0.fs().unwrap().0.tree().pool().txg();
    let before = commits(&shared);
    let file = files.create(root, b"f", Kind::File, 0o600).unwrap();
    for _ in 0..50 {
        files.append(file, b"line\n").unwrap();
    }
    assert_eq!(commits(&shared), before);
    assert_eq!(
        read(&mut after_crash(&shared), b"/linux/f"),
        Err(ERR_NOT_FOUND)
    );
    files.sync().unwrap();
    assert_eq!(commits(&shared), before + 1);
    let saved = read(&mut after_crash(&shared), b"/linux/f").unwrap();
    assert_eq!(saved, b"line\n".repeat(50));
    // Nothing to save.
    files.sync().unwrap();
    files.hold(file);
    files.release(file);
    files.metadata(file).unwrap();
    assert_eq!(commits(&shared), before + 1);
    // A second later the next change takes the others along.
    files.append(file, b"a").unwrap();
    shared.borrow_mut().1 += SECOND;
    files.append(file, b"b").unwrap();
    assert_eq!(commits(&shared), before + 2);
    // Much data does not wait.
    files.write_file(file, 0, &[1; 2 << 20]).unwrap();
    assert!(commits(&shared) > before + 2);
}

/// One client's failure leaves the changes of the others alone.
#[test]
fn others_cannot_lose_what_waits() {
    let shared = service();
    let mut files = open(&shared, 0);
    let root = files.root();
    let file = files.create(root, b"f", Kind::File, 0o600).unwrap();
    files.write_file(file, 0, b"text").unwrap();
    {
        let (service, _) = &mut *shared.borrow_mut();
        let mut out = [0; MAX_REPLY];
        let answer = service.handle(Access::General, REMOVE, b"/none", &mut out, 6);
        assert_eq!(answer.0, FAILURE);
        // Drops everything that is not saved.
        assert!(service.finish(Err(FsError::PoolFull)).is_err());
    }
    let mut buf = [0; 8];
    assert_eq!(files.read_file(file, 0, &mut buf), Ok(4));
    // Requests here that are refused change nothing either.
    files.write_file(file, 4, b"!").unwrap();
    assert_eq!(files.remove(root, b"none"), Err(HostError::NotFound));
    assert_eq!(files.remove(file, b"f"), Err(HostError::NotFolder));
    let again = files.create(root, b"f", Kind::File, 0o600);
    assert_eq!(again, Err(HostError::Exists));
    assert_eq!(files.read_file(file, 0, &mut buf), Ok(5));
}

/// A whole path in one question is as its names one by one, up to the first that is not a folder.
#[test]
fn a_walk_is_as_its_steps() {
    let shared = service();
    let mut files = open(&shared, 0);
    let root = files.root();
    let a = files.create(root, b"a", Kind::Folder, 0o700).unwrap();
    let b = files.create(a, b"b", Kind::Folder, 0o755).unwrap();
    files.create(b, b"file", Kind::File, 0o600).unwrap();
    files.create_link(a, b"link", b"b").unwrap();
    let long = [b'x'; 255];
    files.create(b, &long, Kind::Folder, 0o755).unwrap();
    let many: Vec<&[u8]> = [b"a".as_slice(), b"b"]
        .into_iter()
        .chain([long.as_slice(); 20])
        .collect();
    let paths: [&[&[u8]]; 8] = [
        &[b"a"],
        &[b"a", b"b", b"file"],
        &[b"a", b"b", b"file", b"more"],
        &[b"a", b"link", b"file"],
        &[b"none", b"b"],
        &[b"a", b"b", b"none"],
        &[b"a", b"none", b"b"],
        &many,
    ];
    for path in paths {
        let walk = files.walk(root, None, path).unwrap();
        assert_eq!(walk.folder, files.metadata(root).unwrap());
        let (mut folder, mut kind) = (root, Kind::Folder);
        for (name, found) in path.iter().zip(&walk.found) {
            assert_eq!(kind, Kind::Folder);
            assert_eq!(files.lookup(folder, name), Ok(*found));
            (folder, kind) = (found.0, found.1.kind);
        }
        let next = path.get(walk.found.len());
        let gone = next.is_some_and(|name| {
            kind == Kind::Folder && files.lookup(folder, name) == Err(HostError::NotFound)
        });
        assert_eq!(walk.missing, gone, "{path:?}");
        let is_whole = walk.found.len() == path.len();
        assert!(is_whole || gone || kind != Kind::Folder);
    }
    let file = files.lookup(b, b"file").unwrap().0;
    let through = files.walk(file, None, &[b"x"]);
    assert_eq!(through.unwrap_err(), HostError::NotFolder);
}

/// When changes are lost after they were answered, the client gets errors from then on, not old data
/// or, under the same numbers, other files.
#[test]
fn lost_changes_end_the_tree() {
    let shared = service();
    let mut files = open(&shared, 0);
    let root = files.root();
    let file = files.create(root, b"f", Kind::File, 0o600).unwrap();
    // As after a read error in the middle of a change.
    shared.borrow_mut().0.lose();
    assert_eq!(files.sync(), Err(HostError::Io));
    for op in [TREE_STAT, TREE_SYNC, TREE_LOOKUP] {
        let answer = request(&shared, 0, op, &[&file.to_le_bytes()]);
        assert_eq!(answer, refused(ERR_LOST));
    }
}

#[test]
fn what_was_read_is_lost_with_the_change() {
    let shared = service();
    let mut files = open(&shared, 0);
    let root = files.root();
    let file = files.create(root, b"f", Kind::File, 0o600).unwrap();
    files.write_file(file, 0, b"old").unwrap();
    files.sync().unwrap();
    files.write_file(file, 0, b"new").unwrap();
    let service = &mut shared.borrow_mut().0;
    assert_eq!(read(service, b"/linux/f").unwrap(), b"new");
    service.lose();
    assert_eq!(read(service, b"/linux/f").unwrap(), b"old");
}

#[test]
fn malformed_requests() {
    let shared = service();
    let mut files = open(&shared, 0);
    let root = files.root().to_le_bytes();
    let malformed = refused(ERR_MALFORMED);
    assert_eq!(request(&shared, 0, TREE_STAT, &[&root[..7]]), malformed);
    assert_eq!(request(&shared, 0, TREE_STAT, &[&root, b"x"]), malformed);
    assert_eq!(request(&shared, 0, TREE_READ, &[&root, &root]), malformed);
    assert_eq!(request(&shared, 0, TREE_WRITE, &[&root]), malformed);
    assert_eq!(request(&shared, 0, 99, &[&root]), malformed);
    // The path ops have no place here.
    assert_eq!(request(&shared, 0, READ, &[&root, b"/"]), malformed);
    let node = files.create(files_root(&root), b"f", Kind::File, 0o600);
    let node = node.unwrap().to_le_bytes();
    // Just before the largest offset, which means the end of the file.
    let far = (u64::MAX - 1).to_le_bytes();
    assert_eq!(
        request(&shared, 0, TREE_WRITE, &[&node, &far, b"xyz"]),
        malformed
    );
    assert_eq!(
        request(&shared, 0, TREE_WRITE, &[&node, &far, b"x"]),
        refused(ERR_NO_SPACE)
    );
}

fn files_root(bytes: &[u8; 8]) -> Node {
    u64::from_le_bytes(*bytes)
}

#[test]
fn long_lists_and_names() {
    let shared = service();
    let mut files = open(&shared, 0);
    let root = files.root();
    let mut names: Vec<Vec<u8>> = (0..60).map(|i| format!("{i:0>200}").into_bytes()).collect();
    names.push(alloc::vec![b'z'; 255]);
    for name in &names {
        files.create(root, name, Kind::File, 0o600).unwrap();
    }
    let listed = files.list(root).unwrap();
    assert!(listed.iter().map(|e| &e.name).eq(&names));
    let long = [b'x'; 3800];
    files.create_link(root, b"link", &long).unwrap();
    let (link, _) = files.lookup(root, b"link").unwrap();
    assert_eq!(files.read_link(link).unwrap(), long);
    let longest = files.create_link(root, b"longer", &[b'x'; 4095]);
    assert_eq!(longest, Err(HostError::BadName));
    let (all, free) = files.space();
    assert!(free > 1 << 20 && free < all);
}

#[derive(Clone, Copy, Debug)]
enum Op {
    Create(u8, u8, bool),
    Link(u8, u8, u16),
    AddName(u8, u8, u8),
    Remove(u8, u8),
    Rename(u8, u8, u8, u8),
    Write(u8, u16, u16),
    Append(u8, u16),
    Size(u8, u16),
    Permissions(u8, u16),
    Modified(u8, u32),
    Hold(u8),
    Release(u8),
    Sync,
    Shell,
}

fn arb_op() -> impl Strategy<Value = Op> {
    let b = any::<u8>;
    prop_oneof![
        4 => (b(), b(), any::<bool>()).prop_map(|(d, n, f)| Op::Create(d, n, f)),
        1 => (b(), b(), 1..3000_u16).prop_map(|(d, n, l)| Op::Link(d, n, l)),
        1 => (b(), b(), b()).prop_map(|(f, d, n)| Op::AddName(f, d, n)),
        3 => (b(), b()).prop_map(|(d, n)| Op::Remove(d, n)),
        3 => (b(), b(), b(), b()).prop_map(|(d, n, e, m)| Op::Rename(d, n, e, m)),
        2 => (b(), 0..20_000_u16, 1..20_000_u16).prop_map(|(f, at, l)| Op::Write(f, at, l)),
        1 => (b(), 1..9000_u16).prop_map(|(f, l)| Op::Append(f, l)),
        1 => (b(), any::<u16>()).prop_map(|(f, l)| Op::Size(f, l)),
        1 => (b(), 0..0o10000_u16).prop_map(|(f, p)| Op::Permissions(f, p)),
        1 => (b(), any::<u32>()).prop_map(|(f, t)| Op::Modified(f, t)),
        3 => b().prop_map(Op::Hold),
        2 => b().prop_map(Op::Release),
        1 => Just(Op::Sync),
        1 => Just(Op::Shell),
    ]
}

/// The same files in both, by their numbers there.
#[derive(Default)]
struct Pairs {
    all: Vec<(Node, Node, Kind)>,
    held: Vec<(Node, Node)>,
}

impl Pairs {
    /// Everything that has a name.
    fn find(&mut self, ram: &mut Tree, disk: &mut Disk<Client>) {
        self.all.clear();
        let mut folders = alloc::vec![(ram.root(), disk.root())];
        while let Some((a, b)) = folders.pop() {
            self.all.push((a, b, Kind::Folder));
            let mut listed = disk.list(b).unwrap();
            listed.sort_by(|x, y| x.name.cmp(&y.name));
            let expected = ram.list(a).unwrap();
            let names = |list: &[toren_linux::Entry]| -> Vec<_> {
                list.iter().map(|e| (e.name.clone(), e.kind)).collect()
            };
            assert_eq!(names(&listed), names(&expected));
            for (x, y) in expected.iter().zip(&listed) {
                let (node, metadata) = disk.lookup(b, &y.name).unwrap();
                assert_eq!(node, y.node);
                assert_eq!(disk.metadata(node), Ok(metadata));
                same(ram, disk, x.node, y.node);
                if x.kind == Kind::Folder {
                    folders.push((x.node, y.node));
                } else {
                    self.all.push((x.node, y.node, x.kind));
                }
            }
        }
        for (a, b) in &self.held {
            same(ram, disk, *a, *b);
        }
    }

    fn pick(&self, n: u8, kind: Kind) -> Option<(Node, Node)> {
        let of_kind: Vec<_> = self.all.iter().filter(|p| p.2 == kind).collect();
        let (a, b, _) = of_kind.get(usize::from(n) % of_kind.len().max(1))?;
        Some((*a, *b))
    }
}

fn same(ram: &mut Tree, disk: &mut Disk<Client>, a: Node, b: Node) {
    let (x, y) = (ram.metadata(a).unwrap(), disk.metadata(b).unwrap());
    assert_eq!((x.kind, x.size, x.links), (y.kind, y.size, y.links));
    assert_eq!(x.permissions, y.permissions);
    match x.kind {
        Kind::File => {
            let mut bufs = [(); 2].map(|()| alloc::vec![0; x.size as usize + 1]);
            assert_eq!(ram.read_file(a, 0, &mut bufs[0]), Ok(x.size as usize));
            assert_eq!(disk.read_file(b, 0, &mut bufs[1]), Ok(x.size as usize));
            assert!(bufs[0] == bufs[1]);
        }
        Kind::Link => assert_eq!(ram.read_link(a), disk.read_link(b)),
        _ => {}
    }
}

fn apply(op: Op, ram: &mut Tree, disk: &mut Disk<Client>, pairs: &mut Pairs, shared: &Shared) {
    let name = |n: u8| [b'a' + n % 4];
    let folder = |n| pairs.pick(n, Kind::Folder).unwrap();
    let data = |len: u16| -> Vec<u8> { (0..len).map(|i| (i % 251) as u8 + 1).collect() };
    match op {
        Op::Create(d, n, file) => {
            let (a, b) = folder(d);
            if ram.lookup(a, &name(n)).is_ok() {
                let kind = Kind::File;
                assert_eq!(disk.create(b, &name(n), kind, 0), Err(HostError::Exists));
                return;
            }
            let kind = if file { Kind::File } else { Kind::Folder };
            ram.create(a, &name(n), kind, 0o640).unwrap();
            disk.create(b, &name(n), kind, 0o640).unwrap();
        }
        Op::Link(d, n, len) => {
            let (a, b) = folder(d);
            if ram.lookup(a, &name(n)).is_err() {
                ram.create_link(a, &name(n), &data(len)).unwrap();
                disk.create_link(b, &name(n), &data(len)).unwrap();
            }
        }
        Op::AddName(f, d, n) => {
            let (a, b) = folder(d);
            let Some(file) = pairs.pick(f, Kind::File) else {
                return;
            };
            if ram.lookup(a, &name(n)).is_err() {
                ram.add_name(file.0, a, &name(n)).unwrap();
                disk.add_name(file.1, b, &name(n)).unwrap();
            }
        }
        Op::Remove(d, n) => {
            let (a, b) = folder(d);
            assert_eq!(ram.remove(a, &name(n)), disk.remove(b, &name(n)));
        }
        Op::Rename(d, n, e, m) => {
            let ((a, b), (c, d)) = (folder(d), folder(e));
            let Ok((source, _)) = ram.lookup(a, &name(n)) else {
                return;
            };
            // What the library sees to before it asks: no folder goes into itself, only things of
            // the same kind replace each other, and two names of one file stay.
            if ram.metadata(source).unwrap().kind == Kind::Folder {
                let mut below = std::collections::BTreeMap::new();
                ram.contents(source, "", &mut below);
                let mut inside = alloc::vec![source];
                while let Some(at) = inside.pop() {
                    if at == c {
                        return;
                    }
                    let list = ram.list(at).unwrap().into_iter();
                    inside.extend(list.filter(|e| e.kind == Kind::Folder).map(|e| e.node));
                }
            }
            if let Ok((old, _)) = ram.lookup(c, &name(m)) {
                let kinds = [old, source].map(|n| ram.metadata(n).unwrap().kind == Kind::Folder);
                if old == source || kinds[0] != kinds[1] {
                    return;
                }
            }
            let expected = ram.rename(a, &name(n), c, &name(m));
            assert_eq!(disk.rename(b, &name(n), d, &name(m)), expected);
        }
        Op::Write(f, at, len) => {
            if let Some((a, b)) = pairs.pick(f, Kind::File) {
                let n = ram.write_file(a, at.into(), &data(len));
                assert_eq!(disk.write_file(b, at.into(), &data(len)), n);
            }
        }
        Op::Append(f, len) => {
            if let Some((a, b)) = pairs.pick(f, Kind::File) {
                let n = ram.append(a, &data(len));
                assert_eq!(disk.append(b, &data(len)), n);
            }
        }
        Op::Size(f, len) => {
            if let Some((a, b)) = pairs.pick(f, Kind::File) {
                ram.set_size(a, len.into()).unwrap();
                disk.set_size(b, len.into()).unwrap();
            }
        }
        Op::Permissions(f, bits) => {
            if let Some((a, b)) = pairs.pick(f, Kind::File) {
                ram.set_permissions(a, bits).unwrap();
                disk.set_permissions(b, bits).unwrap();
            }
        }
        Op::Modified(f, time) => {
            if let Some((a, b)) = pairs.pick(f, Kind::File) {
                ram.set_modified(a, time.into()).unwrap();
                disk.set_modified(b, time.into()).unwrap();
                assert_eq!(disk.metadata(b).unwrap().modified, u64::from(time));
            }
        }
        Op::Hold(n) => {
            let (a, b, _) = pairs.all[usize::from(n) % pairs.all.len()];
            ram.hold(a);
            disk.hold(b);
            pairs.held.push((a, b));
        }
        Op::Release(n) => {
            if !pairs.held.is_empty() {
                let (a, b) = pairs.held.remove(usize::from(n) % pairs.held.len());
                ram.release(a);
                disk.release(b);
            }
        }
        Op::Sync => disk.sync().unwrap(),
        // Something else saves its own change in between.
        Op::Shell => {
            let (service, now) = &mut *shared.borrow_mut();
            let mut out = [0; MAX_REPLY];
            let request = [&0_u64.to_le_bytes()[..], &[2, 0], b"/xtext"].concat();
            let answer = service.handle(Access::General, WRITE, &request, &mut out, *now);
            assert_eq!(answer.0, WRITE);
        }
    }
}

proptest! {
    #![proptest_config(ProptestConfig::with_cases(64))]
    /// Files on TFS behave as the library's files in memory, against which real programs are compared
    /// with Linux.
    #[test]
    fn the_same_as_in_memory(ops in prop::collection::vec(arb_op(), 1..60)) {
        let shared = service();
        let mut disk = open(&shared, 0);
        let mut ram = Tree::new(|| 0);
        let mut pairs = Pairs::default();
        let seen = Seen::default();
        pairs.find(&mut ram, &mut disk);
        for op in ops {
            apply(op, &mut ram, &mut disk, &mut pairs, &shared);
            pairs.find(&mut ram, &mut disk);
            // The pages that programs get instead of reading are never old.
            for (_, file) in &pairs.held {
                if disk.metadata(*file).unwrap().kind == Kind::File {
                    let there = all(&mut disk, *file);
                    // One part more than the file has, which must not be there.
                    for start in (0..=there.len()).step_by(MAPPED_BYTES) {
                        // The first time the server may only have dropped a part that was kept for a read. Those
                        // are not of `seen`, so that makes no room for it.
                        let kept = || seen.pages(&shared, 0, *file, start as u64, 3);
                        let kept = kept().or_else(|_| kept());
                        let kept = kept.map(|(data, _)| data).unwrap_or_default();
                        let end = there.len().min(start + MAPPED_BYTES);
                        prop_assert_eq!(&kept, &there[start..end]);
                    }
                }
            }
        }
        for (a, b) in core::mem::take(&mut pairs.held) {
            ram.release(a);
            disk.release(b);
        }
        // What is on the disk at the end is the same, with nothing left over.
        shared.borrow_mut().0.close_tree(0);
        let crashed = Rc::new(RefCell::new((after_crash(&shared), 5)));
        prop_assert_eq!(unlinked(&mut crashed.borrow_mut().0), 0);
        pairs.find(&mut ram, &mut open(&crashed, 0));
    }
}

/// Counts the blocks that are read.
struct Counted(MemDevice, Rc<core::cell::Cell<usize>>);

impl BlockDevice for Counted {
    fn block_count(&self) -> u64 {
        self.0.block_count()
    }
    fn read(&mut self, block: u64, buf: &mut [u8]) -> Result<(), IoError> {
        self.1.set(self.1.get() + buf.len() / BLOCK_SIZE);
        self.0.read(block, buf)
    }
    fn write(&mut self, block: u64, buf: &[u8]) -> Result<(), IoError> {
        self.0.write(block, buf)
    }
    fn flush(&mut self) -> Result<(), IoError> {
        self.0.flush()
    }
    fn discard(&mut self, block: u64, count: u64) -> Result<(), IoError> {
        self.0.discard(block, count)
    }
}

/// Counts the requests that write, and the flushes.
struct Written(MemDevice, Rc<core::cell::Cell<[usize; 2]>>);

impl crate::together::Background for Written {}

impl BlockDevice for Written {
    fn block_count(&self) -> u64 {
        self.0.block_count()
    }
    fn read(&mut self, block: u64, buf: &mut [u8]) -> Result<(), IoError> {
        self.0.read(block, buf)
    }
    fn write(&mut self, block: u64, buf: &[u8]) -> Result<(), IoError> {
        let [writes, flushes] = self.1.get();
        self.1.set([writes + 1, flushes]);
        self.0.write(block, buf)
    }
    fn flush(&mut self) -> Result<(), IoError> {
        let [writes, flushes] = self.1.get();
        self.1.set([writes, flushes + 1]);
        self.0.flush()
    }
    fn discard(&mut self, block: u64, count: u64) -> Result<(), IoError> {
        self.0.discard(block, count)
    }
}

/// An app that is installed: many small files. A USB stick takes one request at a time, and
/// a flush can cost much more. Before the writes were put together this took 277 requests and 5 flushes for each MiB.
#[test]
fn many_small_files_are_few_requests() {
    const FILES: usize = 1000;
    const SIZE: usize = 12_000;
    let count = Rc::new(core::cell::Cell::new([0; 2]));
    let device = Written(MemDevice::new(16384), count.clone());
    let device = crate::together::WritesTogether::new(device, 64 << 10);
    let mut service = Service::create(device, [7; 32], 1).unwrap();
    service
        .mutate(b"/linux", |fs, vol, dir, name| {
            fs.mkdir(vol, dir, name).map(drop)
        })
        .unwrap();
    let root = service.open_tree(0, b"/linux", 5, false).unwrap();
    count.set([0; 2]);
    let mut out = [0; MAX_REPLY];
    for number in 0..FILES {
        let name = format!("{number:064}");
        let made = [
            &root.to_le_bytes()[..],
            &[KIND_FILE],
            &0o644u16.to_le_bytes(),
            name.as_bytes(),
        ]
        .concat();
        assert_eq!(
            service.handle_tree(0, TREE_CREATE, &made, &mut out, 5).0,
            TREE_CREATE
        );
        let file = *out.first_chunk::<8>().unwrap();
        for at in (0..SIZE).step_by(4000) {
            let data = [number as u8; 4000];
            let write = [&file[..], &(at as u64).to_le_bytes(), &data].concat();
            let answer = service.handle_tree(0, TREE_WRITE, &write, &mut out, 5);
            assert_eq!(answer.0, TREE_WRITE);
        }
    }
    service.handle_tree(0, TREE_SYNC, &[], &mut out, 5);
    let [writes, flushes] = count.get();
    let size = (FILES * SIZE) >> 20;
    assert!(writes < 40 * size, "{writes} requests for {size} MiB");
    assert!(flushes < 2 * size, "{flushes} flushes for {size} MiB");
}

/// The package service's changes may wait longer, until somebody else changes something.
#[test]
fn an_app_that_is_installed_is_saved_less_often() {
    let count = Rc::new(core::cell::Cell::new([0; 2]));
    let device = Written(MemDevice::new(16384), count.clone());
    let mut service = Service::create(device, [7; 32], 1).unwrap();
    for folder in [&b"/apps"[..], b"/linux"] {
        service
            .mutate(folder, |fs, vol, dir, name| {
                fs.mkdir(vol, dir, name).map(drop)
            })
            .unwrap();
    }
    let apps = service.open_tree(0, b"/apps", SECOND, false).unwrap();
    let other = service.open_tree(1, b"/linux", SECOND, false).unwrap();
    let mut out = [0; MAX_REPLY];
    let mut make = |service: &mut Service<Written>, id, root: u64, name: &str, now| {
        let before = count.get()[1];
        let root = root.to_le_bytes();
        let made = [&root[..], &[KIND_FILE], &[0o44, 1], name.as_bytes()].concat();
        let answer = service.handle_tree(id, TREE_CREATE, &made, &mut out, now);
        assert_eq!(answer.0, TREE_CREATE);
        count.get()[1] > before
    };
    assert!(!make(&mut service, 0, apps, "a", 10 * SECOND));
    assert_eq!(service.may_wait_ns(), Some(10 * SECOND));
    assert!(!make(&mut service, 0, apps, "b", 19 * SECOND));
    assert!(make(&mut service, 0, apps, "c", 20 * SECOND));
    assert_eq!(service.may_wait_ns(), None);
    // The other's change is saved after a second, with what waits.
    assert!(!make(&mut service, 1, other, "d", 30 * SECOND));
    assert!(!make(&mut service, 0, apps, "e", 30 * SECOND));
    assert_eq!(service.may_wait_ns(), Some(SECOND));
    assert!(make(&mut service, 0, apps, "f", 31 * SECOND));
    // Also if it comes last.
    assert!(!make(&mut service, 0, apps, "g", 40 * SECOND));
    assert!(make(&mut service, 1, other, "h", 42 * SECOND));
}

#[test]
fn a_file_read_in_order_is_read_once() {
    const SIZE: usize = 512 << 10;
    let blocks = Rc::new(core::cell::Cell::new(0));
    let device = Counted(MemDevice::new(2048), blocks.clone());
    let mut service = Service::create(device, [7; 32], 1).unwrap();
    service
        .mutate(b"/linux", |fs, vol, dir, name| {
            fs.mkdir(vol, dir, name).map(drop)
        })
        .unwrap();
    let root = service
        .open_tree(0, b"/linux", 5, false)
        .unwrap()
        .to_le_bytes();
    let mut out = [0; MAX_REPLY];
    let mut ask = |op, parts: &[&[u8]]| {
        let (answer, len) = service.handle_tree(0, op, &parts.concat(), &mut out, 5);
        assert_eq!(answer, op);
        out[..len].to_vec()
    };
    let made = ask(
        TREE_CREATE,
        &[&root, &[KIND_FILE], &0o644_u16.to_le_bytes(), b"big"],
    );
    let node = &made[..8];
    let data: Vec<u8> = (0..SIZE).map(|i| (i / 7) as u8).collect();
    for (i, piece) in data.chunks(4000).enumerate() {
        ask(TREE_WRITE, &[node, &(i as u64 * 4000).to_le_bytes(), piece]);
    }
    ask(TREE_SYNC, &[]);
    blocks.set(0);
    let mut back = Vec::new();
    while back.len() < SIZE {
        let at = (back.len() as u64).to_le_bytes();
        back.extend(ask(TREE_READ, &[node, &at, &4080_u32.to_le_bytes()]));
    }
    assert!(back == data);
    let read = blocks.get();
    std::println!("{read} blocks read for {}", SIZE / BLOCK_SIZE);
    // The data, and for each of the 32 chunks the few blocks that lead to it.
    assert!(read <= SIZE / BLOCK_SIZE + 32 * 8, "{read} blocks read");
}

/// Shared memory that works only every third time, and what was read through it.
struct Sharing(Client, usize, Rc<RefCell<Vec<(u64, usize)>>>);

impl Channel for Sharing {
    fn call(
        &mut self,
        op: u32,
        message: &mut [u8; 4080],
        len: usize,
    ) -> Result<(u32, usize), HostError> {
        self.0.call(op, message, len)
    }

    fn counts(&mut self, place: usize) -> Option<Box<dyn Counts>> {
        self.0.counts(place)
    }

    fn read_shared(&mut self, file: Node, offset: u64, buf: &mut [u8]) -> Option<(usize, bool)> {
        assert!(buf.len() <= SHARED_BYTES);
        self.1 += 1;
        if !self.1.is_multiple_of(3) {
            // What a reader finds that lost the memory to another.
            buf.fill(0xaa);
            return None;
        }
        let Client(shared, _) = &self.0;
        let n = shared.borrow_mut().0.read_file(file, offset, buf).unwrap();
        self.2.borrow_mut().push((offset, n));
        Some((n, shared.borrow().0.can_be_kept(file)))
    }
}

#[test]
fn large_reads_use_shared_memory_when_it_works() {
    const SIZE: usize = 300_001;
    let shared = service();
    let root = shared
        .borrow_mut()
        .0
        .open_tree(0, b"/linux", 5, false)
        .unwrap();
    let reads = Rc::new(RefCell::new(Vec::new()));
    let client = Sharing(Client(shared.clone(), 0), 0, reads.clone());
    let mut files = Disk::new(client, root);
    let file = files.create(root, b"big", Kind::File, 0o644).unwrap();
    let data: Vec<u8> = (0..SIZE).map(|i| (i / 7) as u8).collect();
    assert_eq!(files.write_file(file, 0, &data), Ok(SIZE));

    // Two attempts that fail cost a message each, for 4080 bytes.
    let mut buf = std::vec![1; SIZE + 50_000];
    assert_eq!(files.read_file(file, 0, &mut buf), Ok(SIZE));
    assert!(buf[..SIZE] == data);
    let second = 8160 + SHARED_BYTES as u64;
    let expected = [
        (8160, SHARED_BYTES),
        (second + 8160, SHARED_BYTES),
        (second + 8160 + SHARED_BYTES as u64 + 8160, 13_377),
    ];
    assert_eq!(*reads.borrow(), expected);

    // A small one does not ask for it.
    reads.borrow_mut().clear();
    assert_eq!(files.read_file(file, 5, &mut buf[..16_000]), Ok(16_000));
    assert!(buf[..16_000] == data[5..16_005]);
    assert!(reads.borrow().is_empty());

    // The copy of a process goes on with another capability for the same folder.
    files.set_services([Sharing(Client(shared, 0), 2, reads.clone())]);
    assert_eq!(files.read_file(file, 7, &mut buf[..20_000]), Ok(20_000));
    assert!(buf[..20_000] == data[7..20_007]);
    assert_eq!(*reads.borrow(), [(7, 20_000)]);
}

/// Whoever reads a file a little at a time asks the service once for many of these, and always gets what is in the file.
#[test]
fn small_reads_ask_once_for_many() {
    const AHEAD: usize = crate::files::told::AHEAD;
    const PIECE: usize = 1000;
    /// Reads through shared memory always work, and are counted.
    struct Reads(Client, Rc<Cell<usize>>, Rc<Cell<usize>>);
    impl Channel for Reads {
        fn call(
            &mut self,
            op: u32,
            message: &mut [u8; 4080],
            len: usize,
        ) -> Result<(u32, usize), HostError> {
            self.1.update(|asked| asked + usize::from(op == TREE_READ));
            self.0.call(op, message, len)
        }
        fn counts(&mut self, place: usize) -> Option<Box<dyn Counts>> {
            self.0.counts(place)
        }
        fn read_shared(
            &mut self,
            file: Node,
            offset: u64,
            buf: &mut [u8],
        ) -> Option<(usize, bool)> {
            self.1.update(|asked| asked + 1);
            self.2.update(|ahead| ahead + 1);
            let service = &mut self.0.0.borrow_mut().0;
            let n = service.read_file(file, offset, buf).unwrap();
            Some((n, service.can_be_kept(file)))
        }
    }

    let shared = service();
    let mut writer = open(&shared, 0);
    let (asked, ahead) = (Rc::new(Cell::new(0)), Rc::new(Cell::new(0)));
    let client = Reads(Client(shared.clone(), 0), asked.clone(), ahead.clone());
    let root = writer.root();
    let mut reader = Disk::new(client, root);
    let mut data: Vec<u8> = (0..3 * AHEAD + 500).map(|i| (i / 7) as u8).collect();
    let file = writer.create(root, b"film", Kind::File, 0o644).unwrap();
    assert_eq!(writer.write_file(file, 0, &data), Ok(data.len()));
    let mut read = |at: usize, data: &[u8]| {
        asked.set(0);
        let mut buf = [1; PIECE];
        let n = reader.read_file(file, at as u64, &mut buf).unwrap();
        let there = data.get(at..).unwrap_or_default();
        assert_eq!(buf[..n], there[..there.len().min(PIECE)], "{at}");
        asked.get()
    };

    // The first one is read alone. All of the file, and what is after its end.
    assert_eq!(read(0, &data), 1);
    let pieces = data.len().div_ceil(PIECE) + 3;
    let questions: usize = (1..pieces).map(|i| read(i * PIECE, &data)).sum();
    assert!(questions <= 5, "{questions}");
    // Back to where it has just been, and somewhere else, for which nothing more is read.
    assert_eq!(read(3 * AHEAD - 2 * PIECE, &data), 0);
    assert_eq!(read(10, &data), 1);

    // Each change of somebody else is seen.
    assert_eq!(read(10 + PIECE, &data), 1);
    assert_eq!(read(10 + 2 * PIECE, &data), 0);
    data[5000..5003].copy_from_slice(b"new");
    assert_eq!(writer.write_file(file, 5000, b"new"), Ok(3));
    assert_eq!(read(4500, &data), 1);
    assert_eq!(read(4600, &data), 0);
    data.truncate(5001);
    writer.set_size(file, 5001).unwrap();
    assert!(read(4600, &data) > 0);

    // Not if it changes so often that this was of no use.
    let before = ahead.get();
    for i in 0..30 {
        data[4700] = i;
        assert_eq!(writer.write_file(file, 4700, &[i]), Ok(1));
        assert_eq!(read(4600, &data), 1);
    }
    assert!(ahead.get() - before < 10);

    // Nobody hears what programs change in memory that they share. So nothing is kept from when one can.
    for _ in 0..10 {
        read(4600, &data);
    }
    assert_eq!(read(4600, &data), 0);
    writer.hold(file);
    let memory = map(&shared, 0, file, 0, 1).unwrap().unwrap();
    assert!(read(4600, &data) > 0);
    memory.write(4650, b"!");
    data[4650] = b'!';
    assert!(read(4600, &data) > 0);
    assert!(read(4600, &data) > 0);
}

/// Shared memory for writes that works every second time, and how often it did.
struct SharingWrites {
    client: Client,
    tries: usize,
    /// Otherwise each does.
    every_second_works: bool,
    worked: Rc<Cell<usize>>,
}

impl Channel for SharingWrites {
    fn call(
        &mut self,
        op: u32,
        message: &mut [u8; 4080],
        len: usize,
    ) -> Result<(u32, usize), HostError> {
        self.client.call(op, message, len)
    }

    fn write_shared(
        &mut self,
        file: Node,
        offset: u64,
        data: &[u8],
    ) -> Option<Result<(u64, usize), HostError>> {
        assert!((16_320..=SHARED_BYTES).contains(&data.len()));
        self.tries += 1;
        if self.every_second_works && !self.tries.is_multiple_of(2) {
            return Some(Err(HostError::Io));
        }
        let Client(shared, id) = &self.client;
        let mut out = [0; 64];
        // As the server does it.
        let write = |request: &[u8], out: &mut [u8]| {
            let (service, now) = &mut *shared.borrow_mut();
            let answer = service.handle_tree(*id, TREE_WRITE, request, out, *now);
            Ok::<_, HostError>(answer)
        };
        let answer = trees::write_pieces(file, offset, data, &mut out, write);
        let Ok((TREE_WRITE_SHARED, 12)) = answer else {
            assert!(!self.every_second_works);
            return Some(Err(HostError::Io));
        };
        self.worked.set(self.worked.get() + 1);
        let written = u32::from_le_bytes(out[8..12].try_into().unwrap());
        let end = u64::from_le_bytes(*out.first_chunk().unwrap());
        Some(Ok((end, written as usize)))
    }
}

#[test]
fn large_writes_through_shared_memory_are_the_same() {
    let shared = service();
    let opened = shared.borrow_mut().0.open_tree(0, b"/linux", 5, false);
    let root = opened.unwrap();
    let times = Rc::new(Cell::new(0));
    let client = SharingWrites {
        client: Client(shared.clone(), 0),
        tries: 0,
        every_second_works: true,
        worked: times.clone(),
    };
    let mut files = Disk::new(client, root);
    let file = files.create(root, b"big", Kind::File, 0o644).unwrap();
    let mut model = Vec::new();
    let mut rng = tfs::dev::sim::SimRng::new(7);
    for turn in 0..40_u8 {
        let len = rng.below(200_000) as usize + 1;
        let data: Vec<u8> = (0..len).map(|i| (i / 5) as u8 ^ turn).collect();
        let at = if turn % 4 == 0 {
            let end = model.len();
            assert_eq!(files.append(file, &data), Ok((len, (end + len) as u64)));
            end
        } else {
            let at = rng.below(400_000) as usize;
            assert_eq!(files.write_file(file, at as u64, &data), Ok(len));
            at
        };
        model.resize(model.len().max(at + len), 0);
        model[at..at + len].copy_from_slice(&data);
    }
    let mut back = std::vec![1; model.len() + 1];
    assert_eq!(files.read_file(file, 0, &mut back), Ok(model.len()));
    assert!(back[..model.len()] == model);
    assert!(times.get() > 20);
}

/// A program is told of all that it appended, and nothing is there twice, also when the disk gets full in the middle (DOS-354).
#[test]
fn a_large_append_that_does_not_fit_is_counted() {
    let shared = service();
    let opened = shared.borrow_mut().0.open_tree(0, b"/linux", 5, false);
    let client = SharingWrites {
        client: Client(shared.clone(), 0),
        tries: 0,
        every_second_works: false,
        worked: Rc::default(),
    };
    let mut files = Disk::new(client, opened.unwrap());
    let root = files.root();
    let file = files.create(root, b"log", Kind::File, 0o644).unwrap();
    let mut model = Vec::new();
    let mut rng = tfs::dev::sim::SimRng::new(11);
    let mut short = 0;
    let error = loop {
        // Nothing that packs well.
        let data: Vec<u8> = (0..128 << 10).map(|_| rng.below(256) as u8).collect();
        match files.append(file, &data) {
            Ok((len, end)) => {
                short += usize::from(len < data.len());
                model.extend_from_slice(&data[..len]);
                assert_eq!(end, model.len() as u64);
            }
            Err(error) => break error,
        }
    };
    assert_eq!(error, HostError::NoSpace);
    assert!(short > 0);
    let mut back = std::vec![1; model.len() + (1 << 20)];
    assert_eq!(files.read_file(file, 0, &mut back), Ok(model.len()));
    assert!(back[..model.len()] == model);
}

/// Another program appends between two pieces. Nobody's data is lost.
#[test]
fn appends_beside_a_large_one_stay() {
    let shared = service();
    let mut files = open(&shared, 0);
    let root = files.root();
    let file = files.create(root, b"log", Kind::File, 0o644).unwrap();
    let data = std::vec![1; 100_000];
    let mut pieces = 0;
    let mut out = [0; 64];
    let write = |request: &[u8], out: &mut [u8]| {
        let (service, now) = &mut *shared.borrow_mut();
        let answer = service.handle_tree(0, TREE_WRITE, request, out, *now);
        let other = [
            &file.to_le_bytes()[..],
            &crate::protocol::APPEND.to_le_bytes(),
            &[2; 100],
        ]
        .concat();
        let appended = service.handle_tree(0, TREE_WRITE, &other, &mut [0; 64], *now);
        assert_eq!(appended.0, TREE_WRITE);
        pieces += 1;
        Ok::<_, HostError>(answer)
    };
    let answer = trees::write_pieces(file, crate::protocol::APPEND, &data, &mut out, write);
    assert_eq!(answer, Ok((TREE_WRITE_SHARED, 12)));
    assert!(pieces > 1 && out[8..12] == 100_000_u32.to_le_bytes());
    let mut files = Disk::new(Client(shared.clone(), 0), root);
    let held = all(&mut files, file);
    let count = |value: u8| held.iter().filter(|byte| **byte == value).count();
    assert_eq!((count(1), count(2)), (100_000, pieces * 100));
}

/// The caller chooses how long its answer may be. One that is too short changes nothing.
#[test]
fn a_large_write_without_room_for_the_answer_is_refused() {
    let shared = service();
    let mut files = open(&shared, 0);
    let root = files.root();
    let file = files.create(root, b"log", Kind::File, 0o644).unwrap();
    files.append(file, b"before").unwrap();
    for room in [0, 3, 4, 7, 8, 11] {
        let write = |request: &[u8], out: &mut [u8]| {
            let (service, now) = &mut *shared.borrow_mut();
            Ok::<_, HostError>(service.handle_tree(0, TREE_WRITE, request, out, *now))
        };
        let mut out = std::vec![0; room];
        let data = [1; 20_000];
        let answer = trees::write_pieces(file, crate::protocol::APPEND, &data, &mut out, write);
        assert_eq!(answer, Ok((FAILURE, if room < 4 { 0 } else { 4 })));
    }
    assert_eq!(all(&mut files, file), b"before");
}

/// A part's memory, which the test reaches as a program does.
#[derive(Clone)]
struct Memory(Rc<RefCell<Vec<u8>>>);

impl Pages for Memory {
    fn read(&self, at: usize, out: &mut [u8]) {
        out.copy_from_slice(&self.0.borrow()[at..at + out.len()]);
    }

    fn write(&self, at: usize, data: &[u8]) {
        self.0.borrow_mut()[at..at + data.len()].copy_from_slice(data);
    }

    fn share(&self, _: bool) -> Result<libtoren::OwnedHandle, libtoren::Error> {
        Err(libtoren::Error::NotSupported)
    }
}

/// `TREE_MAP`. `Ok(None)`: the part had memory already.
fn map(
    shared: &Shared,
    id: usize,
    node: Node,
    start: u64,
    access: impl Into<u8>,
) -> Result<Option<Memory>, Code> {
    let request = [
        &node.to_le_bytes()[..],
        &start.to_le_bytes(),
        &[access.into()],
    ];
    let mut made = Vec::new();
    let service = &mut shared.borrow_mut().0;
    let had = service.trees.mapped.find(node, start).is_some();
    service.map_part(id, &request.concat(), || {
        let memory = Memory(Rc::new(RefCell::new(vec![0; MAPPED_BYTES])));
        made.push(memory.clone());
        Some(Box::new(memory))
    })?;
    // The second is for what the file held.
    Ok(made.into_iter().next().filter(|_| !had))
}

/// `WRITE`, as other programs do.
fn write_path(shared: &Shared, offset: u64, path: &[u8], data: &[u8]) {
    let len = path.len() as u16;
    let payload = [&offset.to_le_bytes()[..], &len.to_le_bytes(), path, data].concat();
    let service = &mut shared.borrow_mut().0;
    let done = service.handle(Access::General, WRITE, &payload, &mut [0; 8], 6);
    assert_eq!(done, (WRITE, 0));
}

/// Whether the server still has it.
fn lives(memory: &Memory) -> bool {
    Rc::strong_count(&memory.0) > 1
}

fn all(files: &mut Disk<Client>, file: Node) -> Vec<u8> {
    let mut data = vec![0; files.metadata(file).unwrap().size as usize + 1];
    let len = files.read_file(file, 0, &mut data).unwrap();
    data.truncate(len);
    data
}

/// There is memory for the part, and none for what the file held (DOS-351).
#[test]
fn a_part_without_a_copy_is_saved() {
    let shared = service();
    let mut files = open(&shared, 0);
    let root = files.root();
    let file = files.create(root, b"f", Kind::File, 0o644).unwrap();
    files.write_file(file, 0, &[1; 3 * 4096]).unwrap();
    files.hold(file);
    let request = [&file.to_le_bytes()[..], &0u64.to_le_bytes(), &[1]].concat();
    let mut asked = 0;
    let mut made = None;
    let mut service = shared.borrow_mut();
    let service = &mut service.0;
    let mapped = service.map_part(0, &request, || {
        asked += 1;
        if asked > 1 {
            return None;
        }
        let memory = Memory(Rc::new(RefCell::new(vec![0; MAPPED_BYTES])));
        made = Some(memory.clone());
        Some(Box::new(memory))
    });
    assert!(mapped.is_ok_and(|(_, writable)| writable) && asked == 2);
    let memory = made.unwrap();
    for (at, value) in [(5000, 7), (100, 8), (5000, 9)] {
        memory.write(at, &[value]);
        service.collect().unwrap();
        let (fs, vol) = service.fs().unwrap();
        let mut held = [0];
        fs.read_into(vol, file, at as u64, &mut held).unwrap();
        assert_eq!(held, [value]);
    }
}

#[test]
fn a_mapped_file_and_its_memory_are_the_same() {
    const PART: u64 = MAPPED_BYTES as u64;
    let shared = service();
    let mut files = open(&shared, 0);
    let mut other = open(&shared, 1);
    let root = files.root();
    let file = files.create(root, b"f", Kind::File, 0o644).unwrap();
    let mut wanted: Vec<u8> = (0..MAPPED_BYTES + 5000).map(|i| i as u8 | 1).collect();
    files.write_file(file, 0, &wanted).unwrap();
    files.sync().unwrap();
    // Only who holds the file can map it, and only its parts.
    assert_eq!(map(&shared, 0, file, 0, true).err(), Some(ERR_NOT_FOUND));
    files.hold(file);
    assert_eq!(map(&shared, 1, file, 0, true).err(), Some(ERR_NOT_FOUND));
    assert_eq!(map(&shared, 0, file, 4096, true).err(), Some(ERR_MALFORMED));
    let folder = files.create(root, b"d", Kind::Folder, 0o755).unwrap();
    files.hold(folder);
    assert_eq!(
        map(&shared, 0, folder, 0, false).err(),
        Some(ERR_IS_A_DIRECTORY)
    );
    let first = map(&shared, 0, file, 0, true).unwrap().unwrap();
    let second = map(&shared, 0, file, PART, true).unwrap().unwrap();
    assert_eq!(first.0.borrow()[..], wanted[..MAPPED_BYTES]);
    assert_eq!(second.0.borrow()[..5000], wanted[MAPPED_BYTES..]);
    assert!(second.0.borrow()[5000..].iter().all(|b| *b == 0));
    // Everybody shares the same.
    assert_eq!(other.lookup(root, b"f").map(|found| found.0), Ok(file));
    other.hold(file);
    assert!(map(&shared, 1, file, 0, false).unwrap().is_none());

    // What a program stores is read by all, also through the paths, and nothing after the end.
    first.write(4090, b"across a page");
    wanted[4090..4103].copy_from_slice(b"across a page");
    second.write(4998, b"over");
    wanted[MAPPED_BYTES + 4998..].copy_from_slice(b"ov");
    assert!(all(&mut other, file) == wanted);
    let text = read(&mut shared.borrow_mut().0, b"/linux/f").unwrap();
    assert!(text[..] == wanted[..text.len()]);

    // What is written is in the memory, and leaves alone what a program stored beside it.
    other.write_file(file, 4100, b"new").unwrap();
    wanted[4100..4103].copy_from_slice(b"new");
    assert!(first.0.borrow()[..] == wanted[..MAPPED_BYTES]);
    // A larger file begins with zeros where nothing was written.
    other.write_file(file, PART + 5010, b"end").unwrap();
    wanted.resize(MAPPED_BYTES + 5010, 0);
    wanted.extend(b"end");
    assert!(second.0.borrow()[..5013] == wanted[MAPPED_BYTES..]);

    // It is on the disk after `TREE_SYNC`, and not before.
    first.write(0, b"stored");
    wanted[..6].copy_from_slice(b"stored");
    let mut out = [0; 6];
    let mut on_disk = |offset| {
        let mut service = after_crash(&shared);
        let (fs, vol) = service.fs().unwrap();
        fs.read_into(vol, file, offset, &mut out).unwrap();
        out
    };
    assert_ne!(on_disk(0), *b"stored");
    files.sync().unwrap();
    assert_eq!(on_disk(0), *b"stored");
    assert!(all(&mut files, file) == wanted);

    // A shorter file, and longer again.
    first.write(200, b"cut");
    files.set_size(file, 100).unwrap();
    files.set_size(file, 300).unwrap();
    wanted.truncate(100);
    wanted.resize(300, 0);
    assert!(all(&mut files, file) == wanted);
    assert!(first.0.borrow()[100..].iter().all(|b| *b == 0));
    assert!(second.0.borrow().iter().all(|b| *b == 0));

    // The memory goes with the last who holds the file, and what is in it is kept.
    first.write(10, b"last");
    wanted[10..14].copy_from_slice(b"last");
    files.release(file);
    assert!(lives(&first));
    other.release(file);
    assert!(!lives(&first) && !lives(&second));
    assert!(all(&mut files, file) == wanted);
}

/// Each part that is kept has another one, and its bytes.
#[derive(Clone, Default)]
struct Seen(Rc<()>);

struct Page(Vec<u8>, #[allow(dead_code)] Seen);

impl Lent for Page {
    fn lend(&self) -> Result<libtoren::OwnedHandle, libtoren::Error> {
        Err(libtoren::Error::NotSupported)
    }

    fn read(&self, at: usize, out: &mut [u8]) {
        out.copy_from_slice(&self.0[at..at + out.len()]);
    }
}

/// The bytes of the file in pages that were given.
fn bytes(pages: &dyn Lent, len: u32) -> Vec<u8> {
    assert!(pages.lend().is_err());
    // The ones that were kept for a read are not of the test's own.
    let mut data = vec![0; MAPPED_BYTES];
    pages.read(0, &mut data);
    assert!(data[len as usize..].iter().all(|b| *b == 0));
    data.truncate(len as usize);
    data
}

impl Seen {
    fn kept(&self) -> usize {
        Rc::strong_count(&self.0) - 1
    }

    /// `TREE_PAGES`, with room for so many parts: the bytes of the file, and whether the server read them now.
    fn pages(
        &self,
        shared: &Shared,
        id: usize,
        node: Node,
        start: u64,
        room: usize,
    ) -> Result<(Vec<u8>, bool), Code> {
        let request = [node.to_le_bytes(), start.to_le_bytes()].concat();
        let mut made = false;
        let service = &mut shared.borrow_mut().0;
        let make = |data: &[u8]| {
            made = self.kept() < room;
            made.then(|| Box::new(Page(data.to_vec(), self.clone())) as Box<dyn Lent>)
        };
        let mut parts = Vec::new();
        service.keep_part(id, &request, make, |pages, len| {
            parts.push(bytes(pages, len))
        })?;
        assert_eq!(parts.len(), 1);
        Ok((parts.remove(0), made))
    }

    /// `TREE_PAGES` for as many parts as there are in `start..`.
    fn more(
        &self,
        shared: &Shared,
        id: usize,
        node: Node,
        start: u64,
        more: u8,
    ) -> Result<Vec<Vec<u8>>, Code> {
        let request = [&node.to_le_bytes()[..], &start.to_le_bytes(), &[more]].concat();
        let make = |data: &[u8]| Some(Box::new(Page(data.to_vec(), self.clone())) as Box<dyn Lent>);
        let mut parts = Vec::new();
        let service = &mut shared.borrow_mut().0;
        service.keep_part(id, &request, make, |pages, len| {
            parts.push(bytes(pages, len))
        })?;
        Ok(parts)
    }
}

#[test]
fn what_programs_read_is_kept() {
    let shared = service();
    let mut files = open(&shared, 0);
    let mut other = open(&shared, 1);
    let root = files.root();
    let file = files.create(root, b"f", Kind::File, 0o644).unwrap();
    let mut wanted: Vec<u8> = (0..2 * MAPPED_BYTES + 5000).map(|i| i as u8 | 1).collect();
    files.write_file(file, 0, &wanted).unwrap();
    assert_eq!(other.lookup(root, b"f").map(|found| found.0), Ok(file));
    let read = |files: &mut Disk<Client>, file, from: usize, len, wanted: &[u8], made| {
        let mut buf = vec![0; len];
        let before = MADE.get();
        let n = files.read_file(file, from as u64, &mut buf).unwrap();
        assert!(buf[..n] == wanted[from.min(wanted.len())..wanted.len().min(from + len)]);
        assert_eq!(MADE.get() - before, made, "{from}, {len}");
    };
    // A few bytes in the middle are not worth a whole part, until somebody comes back.
    read(&mut files, file, 100, 10, &wanted, 0);
    read(&mut files, file, 30_000, 10, &wanted, 1);
    for made in [2, 0] {
        read(&mut files, file, 0, MAPPED_BYTES * 3, &wanted, made);
        read(&mut files, file, MAPPED_BYTES - 5, 10, &wanted, 0);
        read(&mut files, file, wanted.len() - 5, 10, &wanted, 0);
        read(&mut files, file, wanted.len(), 10, &wanted, 0);
    }
    // The client of another tree does not learn that somebody read it.
    read(&mut other, file, 0, 10, &wanted, 1);

    // What was written is there at once. It is not kept again as long as that was one of the last.
    other.write_file(file, 10, b"new").unwrap();
    wanted[10..13].copy_from_slice(b"new");
    read(&mut files, file, 0, 100, &wanted, 0);
    read(&mut other, file, 0, 100, &wanted, 0);
    read(&mut files, file, MAPPED_BYTES, 100, &wanted, 0);
    files.set_size(file, 5000).unwrap();
    wanted.truncate(5000);
    read(&mut files, file, 0, 6000, &wanted, 1);

    // A short file takes as much memory as a long one.
    let short = files.create(root, b"s", Kind::File, 0o644).unwrap();
    files.write_file(short, 0, &wanted[..4095]).unwrap();
    for _ in 0..3 {
        read(&mut files, short, 0, 5000, &wanted[..4095], 0);
    }
}

/// Who asks for a part can get those after it too, but only what is there anyway: nothing more is read for that.
#[test]
fn the_next_parts_if_they_are_kept() {
    const PART: u64 = MAPPED_BYTES as u64;
    let shared = service();
    let seen = Seen::default();
    let mut files = open(&shared, 0);
    let mut other = open(&shared, 1);
    let root = files.root();
    let file = files.create(root, b"f", Kind::File, 0o644).unwrap();
    let wanted: Vec<u8> = (0..5 * MAPPED_BYTES + 5000)
        .map(|i| (i / 1000) as u8 | 1)
        .collect();
    files.write_file(file, 0, &wanted).unwrap();
    files.hold(file);
    assert_eq!(other.lookup(root, b"f").map(|found| found.0), Ok(file));
    other.hold(file);
    let parts: Vec<&[u8]> = wanted.chunks(MAPPED_BYTES).collect();
    let get = |id, part: u64, more| seen.more(&shared, id, file, part * PART, more);
    assert_eq!(get(0, 0, 4), Err(ERR_MALFORMED));
    for part in [0, 1, 3, 4, 5] {
        assert!(get(0, part, 3).unwrap().len() <= 2 && seen.kept() > 0);
    }
    assert_eq!(seen.kept(), 5);
    assert_eq!(
        get(0, 0, 3).unwrap(),
        parts[..2],
        "the third one is missing"
    );
    assert_eq!(get(0, 2, 3).unwrap(), parts[2..6]);
    assert_eq!(get(0, 0, 3).unwrap(), parts[..4]);
    assert_eq!(get(0, 0, 1).unwrap(), parts[..2]);
    assert_eq!(get(0, 4, 3).unwrap(), parts[4..], "the file ends");
    assert_eq!(seen.kept(), 6);
    // What is there only because of somebody else counts as missing.
    assert_eq!(get(1, 0, 3).unwrap(), parts[..1]);
    // What was written is not given.
    files.write_file(file, PART + 5, b"new").unwrap();
    assert_eq!(get(0, 0, 3).unwrap(), parts[..1]);
}

#[test]
fn the_same_pages_until_the_file_changes() {
    const PART: u64 = MAPPED_BYTES as u64;
    let shared = service();
    let seen = Seen::default();
    let mut files = open(&shared, 0);
    let mut other = open(&shared, 1);
    let root = files.root();
    let file = files.create(root, b"f", Kind::File, 0o644).unwrap();
    let mut wanted: Vec<u8> = (0..2 * MAPPED_BYTES + 5000).map(|i| i as u8 | 1).collect();
    files.write_file(file, 0, &wanted).unwrap();
    let get = |id, start| seen.pages(&shared, id, file, start, 100);
    // Only who holds the file, only whole parts, and only of files.
    assert_eq!(get(0, 0), Err(ERR_NOT_FOUND));
    files.hold(file);
    assert_eq!(get(1, 0), Err(ERR_NOT_FOUND));
    assert_eq!(get(0, 4096), Err(ERR_MALFORMED));
    assert_eq!(get(0, 1 << 63), Err(ERR_MALFORMED));
    files.hold(root);
    let folder = seen.pages(&shared, 0, root, 0, 100);
    assert_eq!(folder, Err(ERR_IS_A_DIRECTORY));
    assert_eq!(get(0, 3 * PART), Err(ERR_GRANTS_FULL));
    assert_eq!(seen.kept(), 0);

    let part = |wanted: &[u8], i: usize| {
        let from = i * MAPPED_BYTES;
        wanted[from..wanted.len().min(from + MAPPED_BYTES)].to_vec()
    };
    for made in [true, false] {
        for i in 0..3 {
            assert!(get(0, i as u64 * PART) == Ok((part(&wanted, i), made)));
        }
    }
    // The client of another tree does not learn that somebody read it.
    assert_eq!(other.lookup(root, b"f").map(|found| found.0), Ok(file));
    other.hold(file);
    assert!(get(1, 0) == Ok((part(&wanted, 0), true)));

    // Whoever changes it, both read it again, and the part beside it stays.
    other.write_file(file, 10, b"new").unwrap();
    wanted[10..13].copy_from_slice(b"new");
    assert!(get(0, 0) == Ok((part(&wanted, 0), true)));
    assert!(get(1, 0) == Ok((part(&wanted, 0), true)));
    assert!(get(0, PART) == Ok((part(&wanted, 1), false)));
    // More of it after a hole, so the last part has zeros that are the file's now.
    files.write_file(file, 4 * PART, b"end").unwrap();
    wanted.resize(4 * MAPPED_BYTES, 0);
    wanted.extend(b"end");
    assert!(get(0, 2 * PART) == Ok((part(&wanted, 2), true)));
    files.set_size(file, 100).unwrap();
    wanted.truncate(100);
    assert!(get(0, 0) == Ok((part(&wanted, 0), true)));
    assert_eq!(get(0, PART), Err(ERR_GRANTS_FULL));
    // As other programs do.
    write_path(&shared, 0, b"/linux/f", b"text");
    assert_eq!(get(0, 0), Ok((b"text".to_vec(), true)));

    // While programs can change it in their memory it is not kept, and then it has what they wrote.
    let memory = map(&shared, 0, file, 0, true).unwrap().unwrap();
    assert_eq!(seen.kept(), 0);
    assert_eq!(get(0, 0), Err(ERR_GRANTS_FULL));
    memory.write(0, b"T");
    files.release(file);
    other.release(file);
    files.hold(file);
    assert_eq!(get(0, 0), Ok((b"Text".to_vec(), true)));

    // It stays when nobody holds it, until it has no name.
    files.release(file);
    assert_eq!(seen.kept(), 1);
    files.hold(file);
    assert_eq!(get(0, 0), Ok((b"Text".to_vec(), false)));
    files.remove(root, b"f").unwrap();
    assert_eq!(get(0, 0), Ok((b"Text".to_vec(), false)));
    files.release(file);
    assert_eq!(seen.kept(), 0);
}

#[test]
fn what_is_kept_makes_room_for_others() {
    const PART: u64 = MAPPED_BYTES as u64;
    const ROOM: usize = 3;
    let shared = service();
    let seen = Seen::default();
    let mut files = open(&shared, 0);
    let root = files.root();
    let file = files.create(root, b"f", Kind::File, 0o644).unwrap();
    files.set_size(file, 10 * PART).unwrap();
    files.hold(file);
    let made = |part, room| {
        let answer = seen.pages(&shared, 0, file, part * PART, room);
        answer.map(|(_, made)| made)
    };
    let keeps = |room| {
        let service = &mut shared.borrow_mut().0;
        service.keeps_parts(|| seen.kept() < room)
    };
    assert_eq!(keeps(ROOM), Look::Never);
    for part in [0, 1, 2] {
        assert_eq!(made(part, ROOM), Ok(true));
    }
    // The one that was not used the longest goes.
    assert_eq!(made(0, ROOM), Ok(false));
    assert_eq!(made(3, ROOM), Ok(true));
    let still = [0, 2, 3].map(|part| made(part, ROOM));
    assert_eq!(still, [Ok(false); 3]);
    assert_eq!(made(1, ROOM), Ok(true));
    // All that there may be is no reason to drop everything.
    assert_eq!((keeps(ROOM), seen.kept()), (Look::Later, ROOM - 1));
    // Others need the memory: the oldest go, some at a time.
    assert_eq!(made(0, ROOM), Ok(true));
    assert_eq!((keeps(0), seen.kept()), (Look::Now, 1));
    assert_eq!(made(0, ROOM), Ok(false));
    assert_eq!((keeps(0), seen.kept()), (Look::Never, 0));
    assert_eq!(made(0, ROOM), Ok(true));
    assert_eq!(made(1, 0), Err(ERR_GRANTS_FULL));
    assert_eq!(seen.kept(), 0);

    // What a tree asked for goes with it.
    let mut other = open(&shared, 1);
    assert_eq!(other.lookup(root, b"f").unwrap().0, file);
    other.hold(file);
    assert_eq!(made(0, ROOM), Ok(true));
    assert!(seen.pages(&shared, 1, file, 0, ROOM).is_ok());
    shared.borrow_mut().0.close_tree(0);
    assert_eq!(seen.kept(), 1);
    // And with changes that were lost.
    shared.borrow_mut().0.lose();
    assert_eq!(seen.kept(), 0);
}

#[test]
fn sockets_have_names() {
    let shared = service();
    let mut files = open(&shared, 0);
    let mut other = open(&shared, 1);
    let root = files.root();
    let socket = files.create(root, b"s", Kind::Socket, 0o700).unwrap();
    assert!(files.create(root, b"s", Kind::File, 0o700).is_err());
    let kind = |files: &mut Disk<Client>, node| files.metadata(node).unwrap().kind;
    assert_eq!(kind(&mut files, socket), Kind::Socket);
    assert_eq!(other.lookup(root, b"s").map(|found| found.0), Ok(socket));
    files.rename(root, b"s", root, b"t").unwrap();
    assert_eq!(other.list(root).unwrap()[0].kind, Kind::Socket);
    // Others see a file, and can remove it.
    assert_eq!(
        read(&mut shared.borrow_mut().0, b"/linux/t"),
        Ok(Vec::new())
    );
    files.hold(socket);
    other.remove(root, b"t").unwrap();
    assert_eq!(kind(&mut files, socket), Kind::Socket);
    files.release(socket);
    assert_eq!(shared.borrow().0.trees.sockets(), []);
    // The next program that wants the name finds what was there, also after a restart.
    let [u, v, _] = [b"u", b"v", b"w"].map(|name| {
        let node = files.create(root, name, Kind::Socket, 0o700).unwrap();
        files.sync().unwrap();
        node
    });
    // Not by the client that knows of sockets.
    write_path(&shared, 0, b"/linux/v", b"text");
    let mut out = [0; 8];
    let removed = (shared.borrow_mut().0).handle(Access::General, REMOVE, b"/linux/w", &mut out, 6);
    assert_eq!(removed, (REMOVE, 0));
    // This one is never saved.
    files.create(root, b"x", Kind::Socket, 0o700).unwrap();
    let mut service = after_crash(&shared);
    assert_eq!(service.trees.sockets(), [u]);
    service.open_tree(0, b"/linux", 5, false).unwrap();
    let mut again = Disk::new(Client(Rc::new(RefCell::new((service, 9))), 0), root);
    assert_eq!(again.lookup(root, b"u").map(|found| found.0), Ok(u));
    assert_eq!(again.lookup(root, b"v").map(|found| found.0), Ok(v));
    assert_eq!(kind(&mut again, u), Kind::Socket);
    assert_eq!(kind(&mut again, v), Kind::File);
    again.remove(root, b"u").unwrap();
    again.sync().unwrap();
}

#[test]
fn programs_that_only_read_leave_room_for_others() {
    const PART: u64 = MAPPED_BYTES as u64;
    let shared = service();
    let mut files = open(&shared, 0);
    let root = files.root();
    let file = files.create(root, b"f", Kind::File, 0o644).unwrap();
    files.hold(file);
    let last = PARTS_FOR_COPIES as u64;
    for part in 0..last {
        assert!(map(&shared, 0, file, part * PART, MAP_OR_COPY).is_ok());
    }
    let more = map(&shared, 0, file, last * PART, MAP_OR_COPY);
    assert_eq!(more.err(), Some(ERR_GRANTS_FULL));
    // What is there already costs nothing.
    assert!(matches!(map(&shared, 0, file, 0, MAP_OR_COPY), Ok(None)));
    assert!(map(&shared, 0, file, last * PART, false).is_ok());
    assert!(map(&shared, 0, file, (last + 1) * PART, true).is_ok());
    assert_eq!(map(&shared, 0, file, 0, 4).err(), Some(ERR_MALFORMED));
    // A program that wants a copy only gets the memory of a part that others may change.
    let changing = |part: u64| map(&shared, 0, file, part * PART, MAP_IF_WRITTEN).err();
    let none = Some(ERR_GRANTS_FULL);
    assert_eq!(
        [0, last, last + 1, last + 2].map(changing),
        [none, none, None, none]
    );
}

#[test]
fn one_app_cannot_take_all_parts() {
    const PART: u64 = MAPPED_BYTES as u64;
    let shared = service();
    let mut files = open(&shared, 0);
    let mut others = open(&shared, 1);
    let root = files.root();
    let file = files.create(root, b"f", Kind::File, 0o644).unwrap();
    files.hold(file);
    let root = others.root();
    let same = others.lookup(root, b"f").unwrap().0;
    others.hold(same);
    let most = |id: usize, from: u64| {
        let got = (from..).take_while(|part| map(&shared, id, file, part * PART, true).is_ok());
        got.count()
    };
    let first = most(0, 0);
    assert_eq!(first, PARTS / 4 * 3);
    let second = most(1, first as u64);
    assert_eq!(second, (PARTS - first) / 4 * 3);
    // What is there costs nobody anything.
    assert!(matches!(map(&shared, 0, file, 0, true), Ok(None)));
}

#[test]
fn what_programs_change_back_is_saved_too() {
    let shared = service();
    let mut files = open(&shared, 0);
    let root = files.root();
    let file = files.create(root, b"f", Kind::File, 0o644).unwrap();
    files.write_file(file, 0, &[1; 9000]).unwrap();
    files.hold(file);
    let memory = map(&shared, 0, file, 0, true).unwrap().unwrap();
    let saved = || {
        let service = &mut shared.borrow_mut().0;
        service.save().unwrap();
        let (fs, vol) = (service.fs.as_mut().unwrap(), service.vol);
        let mut data = [0; 9010];
        let len = fs.read_into(vol, file, 0, &mut data).unwrap();
        (len, data[0], data[8999], data[9005])
    };
    memory.write(8999, &[2]);
    assert_eq!(saved(), (9000, 1, 2, 0));
    memory.write(8999, &[1]);
    assert_eq!(saved(), (9000, 1, 1, 0));
    // Somebody else changes it, and the program changes it back.
    files.write_file(file, 0, &[3]).unwrap();
    assert_eq!(saved(), (9000, 3, 1, 0));
    memory.write(0, &[1]);
    // What it wrote after the end comes with the new size as zeros.
    memory.write(9005, &[5]);
    assert_eq!(saved(), (9000, 1, 1, 0));
    files.set_size(file, 9010).unwrap();
    assert_eq!(saved(), (9010, 1, 1, 0));
    memory.write(9005, &[5]);
    assert_eq!(saved(), (9010, 1, 1, 5));
}

#[test]
fn others_change_a_mapped_file() {
    let shared = service();
    let mut files = open(&shared, 0);
    let root = files.root();
    let file = files.create(root, b"f", Kind::File, 0o644).unwrap();
    files.write_file(file, 0, b"some text").unwrap();
    files.hold(file);
    let memory = map(&shared, 0, file, 0, true).unwrap().unwrap();
    // A program has just stored something when another file changes.
    memory.write(0, b"S");
    write_path(&shared, 0, b"/other", b"x");
    let text = read(&mut shared.borrow_mut().0, b"/linux/f");
    assert_eq!(text.unwrap(), b"Some text");
    assert_eq!(
        read(&mut after_crash(&shared), b"/linux/f").unwrap(),
        b"Some text"
    );
    // And this one.
    write_path(&shared, 0, b"/linux/f", b"new");
    assert_eq!(memory.0.borrow()[..10], *b"new\0\0\0\0\0\0\0");
    write_path(&shared, 3, b"/linux/f", b"er");
    assert_eq!(memory.0.borrow()[..10], *b"newer\0\0\0\0\0");
    // Without a name it is not written, and goes with the client.
    write_path(&shared, 0, b"/linux/g", b"x");
    let mut out = [0; 8];
    let removed = (shared.borrow_mut().0).handle(Access::General, REMOVE, b"/linux/f", &mut out, 6);
    assert_eq!(removed, (REMOVE, 0));
    memory.write(0, b"N");
    assert_eq!(all(&mut files, file), b"Newer");
    shared.borrow_mut().0.close_tree(0);
    assert!(!lives(&memory));
    assert_eq!(unlinked(&mut shared.borrow_mut().0), 0);
}

/// Copy the folder `from` of this computer into the folder `to`.
fn import(files: &mut Disk<Client>, to: Node, from: &std::path::Path) {
    use std::os::unix::ffi::OsStrExt;
    use std::os::unix::fs::PermissionsExt;
    for entry in std::fs::read_dir(from).unwrap() {
        let entry = entry.unwrap();
        let (name, path) = (entry.file_name(), entry.path());
        let kind = entry.file_type().unwrap();
        if kind.is_symlink() {
            let target = std::fs::read_link(&path).unwrap();
            files
                .create_link(to, name.as_bytes(), target.as_os_str().as_bytes())
                .unwrap();
            continue;
        }
        let permissions = entry.metadata().unwrap().permissions().mode() as u16 & 0o7777;
        let (made, data) = if kind.is_dir() {
            (Kind::Folder, Vec::new())
        } else {
            (Kind::File, std::fs::read(&path).unwrap())
        };
        let node = files
            .create(to, name.as_bytes(), made, permissions)
            .unwrap();
        if made == Kind::Folder {
            // Else it is forgotten while there is much in the folders before it.
            files.hold(node);
            import(files, node, &path);
            files.release(node);
        }
        assert_eq!(files.write_file(node, 0, &data), Ok(data.len()));
    }
}

#[test]
#[ignore = "writes a QEMU test pool with the files of a folder, and installed apps and files of the user's if there are some"]
fn write_linux_test_pool() {
    let var = |name| std::env::var(name).expect(name);
    let mut device = MemDevice::new(var("TFS_LINUX_BLOCKS").parse().unwrap());
    drop(Service::create(&mut device, [7; 32], 1).unwrap());
    let mut service = Service::mount(device, 1).unwrap();
    service
        .mutate(b"/linux", |fs, vol, dir, name| {
            fs.mkdir(vol, dir, name).map(drop)
        })
        .unwrap();
    let shared = Rc::new(RefCell::new((service, 5)));
    let mut files = open(&shared, 0);
    let root = files.root();
    import(&mut files, root, var("TFS_LINUX_FOLDER").as_ref());
    let mut others = Vec::new();
    if let Some(from) = std::env::var_os("TFS_LINUX_APPS") {
        others.push(("/apps".to_string(), from.into()));
    }
    if let Some(from) = std::env::var_os("TFS_LINUX_USER") {
        // Each folder by itself: `/user` holds protected ones, so it is never somebody's whole tree.
        for entry in std::fs::read_dir(from).unwrap() {
            let entry = entry.unwrap();
            let name = entry.file_name().into_string().unwrap();
            others.push((format!("/user/{name}"), entry.path()));
        }
    }
    for (client, (place, from)) in (1..).zip(others) {
        let root = {
            let (service, _) = &mut *shared.borrow_mut();
            for path in ["/user", place.as_str()] {
                // `/user` can be there already.
                let _ = service.mutate(path.as_bytes(), |fs, vol, dir, name| {
                    fs.mkdir(vol, dir, name).map(drop)
                });
            }
            service
                .open_tree(client, place.as_bytes(), 5, false)
                .unwrap()
        };
        let mut disk = Disk::new(Client(shared.clone(), client), root);
        import(&mut disk, root, &from);
        disk.sync().unwrap();
    }
    files.sync().unwrap();
    let (service, _) = &mut *shared.borrow_mut();
    let (fs, _) = service.fs().unwrap();
    let device = fs.tree().pool().device_mut().unwrap().clone();
    std::fs::write(var("TFS_LINUX_POOL"), device.into_image()).unwrap();
}

/// A request through a door, as `serve_tree` in main.rs answers it.
fn through(shared: &Shared, door: u64, op: u32, parts: &[&[u8]]) -> (u32, Vec<u8>) {
    let checked = shared.borrow().0.check_door(0, door, op, &parts.concat());
    match checked {
        Ok(()) => request(shared, 0, op, parts),
        Err(code) => refused(code),
    }
}

/// All tree ops, the ones for doors too, and some that there are not.
const ALL_OPS: core::ops::Range<u32> = TREE_LOOKUP..TREE_CLOSE_DOOR + 10;

/// A request of the right form for each op, about `node`.
fn sample(op: u32, node: Node, writable: bool) -> Vec<u8> {
    let node = node.to_le_bytes();
    let rest: &[&[u8]] = match op {
        TREE_LOOKUP | TREE_WALK | TREE_REMOVE => &[b"secret"],
        TREE_LIST => &[&[0; 4]],
        TREE_READ | TREE_READ_SHARED => &[&[0; 8], &[4, 0, 0, 0]],
        TREE_WRITE => &[&[0; 8], b"evil"],
        TREE_WRITE_SHARED => &[&[0; 8], &[4, 0, 0, 0]],
        TREE_SIZE | TREE_MODIFIED => &[&[3, 0, 0, 0, 0, 0, 0, 0]],
        TREE_CREATE => &[&[KIND_FILE, 0, 0], b"new"],
        TREE_CREATE_LINK => &[&[3], b"new", b"/"],
        TREE_ADD_NAME => &[&node, b"new"],
        TREE_RENAME => &[&node, &[6], b"secret", b"new"],
        TREE_PERMISSIONS => &[&[0, 0]],
        TREE_MAP if writable => &[&[0; 8], &[1]],
        TREE_MAP => &[&[0; 8], &[0]],
        TREE_PAGES => &[&[0; 8]],
        TREE_DOOR_FILE => &[&node, &[RIGHT_READ | RIGHT_WRITE]],
        _ => &[],
    };
    [&node[..], &rest.concat()].concat()
}

/// What a program may only read stays as it is, also through a door or shared memory.
#[test]
fn a_tree_to_read_changes_nothing() {
    let shared = service();
    let mut files = open(&shared, 0);
    let root = files.root();
    let file = files.create(root, b"secret", Kind::File, 0o600).unwrap();
    files.write_file(file, 0, b"text").unwrap();
    let opened = shared.borrow_mut().0.open_tree(1, b"/linux", 5, true);
    assert_eq!(opened, Ok(root));
    let door = shared.borrow_mut().0.open_door(1).unwrap();
    let mut reader = Disk::new(Client(shared.clone(), 1), root);
    assert_eq!(reader.lookup(root, b"secret").unwrap().0, file);
    reader.hold(file);

    let all = |shared: &Shared| {
        let list = request(shared, 0, TREE_LIST, &[&root.to_le_bytes(), &[0; 4]]);
        let stat = |node: Node| request(shared, 0, TREE_STAT, &[&node.to_le_bytes()]);
        (list, stat(root), stat(file))
    };
    let before = all(&shared);
    let changes = [
        TREE_WRITE,
        TREE_SIZE,
        TREE_CREATE,
        TREE_CREATE_LINK,
        TREE_ADD_NAME,
        TREE_REMOVE,
        TREE_RENAME,
        TREE_PERMISSIONS,
        TREE_MODIFIED,
    ];
    for op in changes {
        for node in [root, file] {
            let answer = request(&shared, 1, op, &[&sample(op, node, true)]);
            assert_eq!(answer, refused(ERR_DENIED), "{op}");
        }
    }
    for rights in [RIGHT_WRITE, RIGHT_READ | RIGHT_WRITE] {
        let asked: [&[u8]; 3] = [&door.to_le_bytes(), &file.to_le_bytes(), &[rights]];
        let answer = request(&shared, 1, TREE_DOOR_FILE, &asked);
        assert_eq!(answer, refused(ERR_DENIED));
    }
    let map = sample(TREE_MAP, file, true);
    let mapped = shared.borrow_mut().0.map_part(1, &map, || None).map(drop);
    assert_eq!(mapped, Err(ERR_DENIED));
    let mut text = [0; 4];
    assert_eq!(reader.read_file(file, 0, &mut text), Ok(4));
    assert_eq!((&text, all(&shared)), (b"text", before));
}

/// An installed app has its runtime, its own files and its data in one tree of files.
#[test]
fn several_places_in_one_root() {
    let shared = service();
    let root = open(&shared, 0).root();
    let mut ids = 1..;
    let mut place = |path: &[u8], to_read| {
        let (service, _) = &mut *shared.borrow_mut();
        let make = |fs: &mut tfs::fs::Fs<MemDevice>, vol, dir, name: &[u8]| {
            fs.mkdir(vol, dir, name).map(drop)
        };
        service.mutate(path, make).unwrap();
        let id = ids.next().unwrap();
        let root = service.open_tree(id, path, 5, to_read).unwrap();
        (Client(shared.clone(), id), root)
    };
    let (writer, runtime) = place(b"/runtime", false);
    let mut writer = Disk::new(writer, runtime);
    let lib = writer.create(runtime, b"lib", Kind::Folder, 0o755).unwrap();
    let large = vec![7; 100_000];
    let library = writer.create(lib, b"libc", Kind::File, 0o755).unwrap();
    writer.write_file(library, 0, &large).unwrap();
    writer.create_link(runtime, b"link", b"lib").unwrap();

    let mut files = Disk::new(Client(shared.clone(), 0), root);
    // What the program had there before is behind the place.
    files.create(root, b"usr", Kind::File, 0o644).unwrap();
    assert!(files.has_one_place());
    let reader = shared.borrow_mut().0.open_tree(9, b"/runtime", 5, true);
    assert_eq!(reader, Ok(runtime));
    files.add_place(b"usr", Client(shared.clone(), 9), runtime, true);
    let (client, data) = place(b"/data", false);
    files.add_place(b"home", client, data, false);
    assert!(!files.has_one_place());

    // Every node has a number of its own, and the same one from everywhere.
    let own = files.create(root, b"own", Kind::File, 0o644).unwrap();
    // The permissions are as they are, also where nothing can be changed: a copy gets them too.
    let (usr, about) = files.lookup(root, b"usr").unwrap();
    assert_eq!((about.kind, about.permissions), (Kind::Folder, 0o755));
    assert!(about.to_read);
    let (home, about) = files.lookup(root, b"home").unwrap();
    assert_eq!((about.kind, about.permissions), (Kind::Folder, 0o755));
    assert!(!about.to_read);
    let list = files.list(root).unwrap();
    let mut list: Vec<_> = list.iter().map(|e| (&e.name[..], e.node)).collect();
    list.sort_unstable();
    assert_eq!(list, [(&b"home"[..], home), (b"own", own), (b"usr", usr)]);
    let (lib, _) = files.lookup(usr, b"lib").unwrap();
    let (link, _) = files.lookup(usr, b"link").unwrap();
    assert_eq!(files.read_link(link).unwrap(), b"lib");
    let (library, about) = files.lookup(lib, b"libc").unwrap();
    assert_eq!((about.permissions, about.size), (0o755, 100_000));
    assert!(about.to_read);
    assert_eq!(files.metadata(library), Ok(about));
    assert_eq!(files.list(lib).unwrap()[0].node, library);
    assert!([usr, home, lib, library].iter().all(|n| n >> 62 == 0));
    // Where something is, below its place.
    for (node, path) in [
        (usr, ""),
        (link, "link"),
        (library, "lib/libc"),
        (own, "own"),
    ] {
        let found = files.path_in_place(node);
        assert_eq!(found.as_deref(), Some(path.as_bytes()));
    }
    assert_eq!(files.path_in_place(library ^ 1 << 40), None);
    // A name that is a place only in the root.
    assert_eq!(files.lookup(home, b"usr"), Err(HostError::NotFound));
    files.create(home, b"usr", Kind::Folder, 0o755).unwrap();

    // Large and small, and held while its name goes.
    files.hold(library);
    writer.remove(split_off(lib), b"libc").unwrap();
    assert_eq!(all(&mut files, library), large);
    let mut few = [0; 9];
    assert_eq!(files.read_file(library, 99_995, &mut few), Ok(5));
    files.release(library);
    assert_eq!(files.metadata(library), Err(HostError::NotFound));

    // The runtime stays as it is.
    let refused = Err(HostError::ReadOnly);
    assert_eq!(files.create(lib, b"x", Kind::File, 0o644), refused);
    assert_eq!(files.create_link(usr, b"x", b"y"), Err(HostError::ReadOnly));
    assert_eq!(files.write_file(link, 0, b"x"), Err(HostError::ReadOnly));
    assert_eq!(files.append(link, b"x"), Err(HostError::ReadOnly));
    let changes = [
        files.set_size(link, 0),
        files.set_permissions(lib, 0o700),
        files.set_modified(lib, 1),
        files.remove(usr, b"link"),
        files.rename(usr, b"link", lib, b"link"),
        files.add_name(link, lib, b"link"),
    ];
    assert_eq!(changes, [Err(HostError::ReadOnly); 6]);
    // Nothing goes from one place to another, and the places stay.
    let between = [
        files.rename(root, b"own", home, b"own"),
        files.rename(home, b"usr", root, b"other"),
        files.add_name(own, home, b"own"),
    ];
    assert_eq!(between, [Err(HostError::OtherPlace); 3]);
    let places = [
        files.remove(root, b"home"),
        files.rename(root, b"usr", root, b"other"),
        files.rename(root, b"own", root, b"home"),
    ];
    assert_eq!(places, [Err(HostError::Busy); 3]);
    let made = [
        files.create(root, b"home", Kind::File, 0o644).map(drop),
        files.create_link(root, b"usr", b"x"),
        files.add_name(own, root, b"usr"),
    ];
    assert_eq!(made, [Err(HostError::Exists); 3]);

    // Everything works in the writable place.
    let file = files.create(home, b"a", Kind::File, 0o644).unwrap();
    assert_eq!(files.write_file(file, 0, b"text"), Ok(4));
    files.rename(home, b"a", home, b"b").unwrap();
    files.add_name(file, home, b"c").unwrap();
    assert_eq!(files.lookup(home, b"c").unwrap().0, file);
    files.sync().unwrap();
    assert!(files.space().0 > 0);
    // Numbers that belong to no place.
    for node in [3 << 56 | 1, 1 << 62, u64::MAX] {
        assert_eq!(files.metadata(node), Err(HostError::NotFound));
        assert_eq!(files.set_size(node, 0), Err(HostError::NotFound));
    }
}

/// What an app brings along has no times, and the app's own files next to it do.
#[test]
fn a_place_without_times() {
    let shared = service();
    let root = open(&shared, 0).root();
    let opened = shared.borrow_mut().0.open_tree(1, b"/linux", 5, true);
    let mut files = Disk::new(Client(shared.clone(), 0), root);
    files.add_place(b"usr", Client(shared.clone(), 1), opened.unwrap(), true);
    let icons = files.create(root, b"icons", Kind::Folder, 0o755).unwrap();
    let list = files.create(icons, b"list", Kind::File, 0o644).unwrap();
    for (node, time) in [(list, 5_000_000_000), (icons, 9_000_000_000)] {
        files.set_modified(node, time).unwrap();
    }
    let times = |files: &mut Disk<Client>| {
        let (usr, about) = files.lookup(root, b"usr").unwrap();
        let (icons, folder) = files.lookup(usr, b"icons").unwrap();
        let (list, looked_up) = files.lookup(icons, b"list").unwrap();
        let asked = files.metadata(list).unwrap();
        [about, folder, looked_up, asked].map(|about| about.modified)
    };
    assert_eq!(
        times(&mut files)[1..],
        [9_000_000_000, 5_000_000_000, 5_000_000_000]
    );
    files.hide_times(b"usr");
    assert_eq!(times(&mut files), [0; 4]);
    assert_eq!(files.metadata(icons).unwrap().modified, 9_000_000_000);
}

/// A program that locks itself in has a door for each place, and none leads to a file of another.
#[test]
fn a_door_for_each_place() {
    let shared = service();
    let root = open(&shared, 0).root();
    let opened = shared.borrow_mut().0.open_tree(1, b"/linux", 5, true);
    let mut files = Disk::new(Client(shared.clone(), 0), root);
    files.add_place(b"usr", Client(shared.clone(), 1), opened.unwrap(), true);
    assert_eq!(files.services().len(), 2);
    let own = files.create(root, b"own", Kind::File, 0o600).unwrap();
    let other = files.create(root, b"other", Kind::File, 0o600).unwrap();
    let (usr, _) = files.lookup(root, b"usr").unwrap();
    let (library, _) = files.lookup(usr, b"other").unwrap();
    assert_eq!(split_off(library), other);
    for file in [own, library] {
        files.hold(file);
    }

    // Each folder counts its own doors.
    let doors = [0, 1].map(|id| shared.borrow_mut().0.open_door(id).unwrap());
    assert_eq!(doors[0], doors[1]);
    files.set_door_file(&doors, own, true, true).unwrap();
    files.set_door_file(&doors, library, true, false).unwrap();
    let set = files.set_door_file(&doors, library, true, true);
    assert_eq!(set, Err(HostError::Denied));
    let missing = files.set_door_file(&doors[..1], library, true, false);
    assert_eq!(missing, Err(HostError::NotFound));
    let may = |id: usize, op, file| {
        let request = sample(op, split_off(file), false);
        let service = &shared.borrow().0;
        service.check_door(id, doors[id], op, &request).is_ok()
    };
    assert!(may(0, TREE_READ, own) && may(0, TREE_WRITE, own));
    assert!(may(1, TREE_READ, library) && !may(1, TREE_WRITE, library));
    assert!(!may(0, TREE_STAT, library) && !may(1, TREE_STAT, own));

    files.close_door(1, doors[1]).unwrap();
    assert!(!may(1, TREE_READ, library) && may(0, TREE_READ, own));
    assert_eq!(files.close_door(2, doors[0]), Err(HostError::NotFound));
}

/// The file service's own number.
fn split_off(node: Node) -> Node {
    node & ((1 << 56) - 1)
}

#[test]
fn a_door_leads_only_to_its_files() {
    let shared = service();
    let mut files = open(&shared, 0);
    let root = files.root();
    let mut make = |name: &[u8]| {
        let file = files.create(root, name, Kind::File, 0o600).unwrap();
        files.write_file(file, 0, b"text").unwrap();
        files.hold(file);
        file
    };
    let [read_only, write_only, both, unlisted] =
        [&b"r"[..], b"w", b"rw", b"secret"].map(&mut make);
    let [door, other] = [(); 2].map(|()| shared.borrow_mut().0.open_door(0).unwrap());
    assert!(door != 0 && other != door);
    files
        .set_door_file(&[door], read_only, true, false)
        .unwrap();
    files
        .set_door_file(&[door], write_only, false, true)
        .unwrap();
    files.set_door_file(&[door], both, true, true).unwrap();

    let (reads, writes) = (
        [TREE_READ, TREE_READ_SHARED, TREE_PAGES],
        [
            TREE_WRITE,
            TREE_WRITE_SHARED,
            TREE_SIZE,
            TREE_PERMISSIONS,
            TREE_MODIFIED,
        ],
    );
    let check = |door, op, node, writable| {
        let request = sample(op, node, writable);
        shared.borrow().0.check_door(0, door, op, &request)
    };
    for op in ALL_OPS {
        for writable in [false, true] {
            for (node, read, write) in [
                (read_only, true, false),
                (write_only, false, true),
                (both, true, true),
                (unlisted, false, false),
                (root, false, false),
                (ROOT_OBJ, false, false),
                (0, false, false),
                (u64::MAX, false, false),
                // Its own number, which it could take for a file.
                (door, false, false),
            ] {
                let allowed = match op {
                    TREE_STAT => read || write,
                    TREE_MAP => read && (write || !writable),
                    op if reads.contains(&op) => read,
                    op if writes.contains(&op) => write,
                    _ => false,
                };
                let expected = if allowed { Ok(()) } else { Err(ERR_DENIED) };
                assert_eq!(check(door, op, node, writable), expected, "{op} {node}");
                // Nothing through another one, or one that there is not.
                for door in [other, 0, u64::MAX] {
                    assert_eq!(check(door, op, node, writable), Err(ERR_DENIED));
                }
            }
        }
        let nothing = shared.borrow().0.check_door(0, door, op, &[0; 7]);
        assert!(matches!(nothing, Err(ERR_DENIED | ERR_MALFORMED)));
    }

    // And what is allowed works.
    let numbers = |file: Node| [file.to_le_bytes(), [0; 8]].concat();
    let four = 4u32.to_le_bytes();
    let read = through(&shared, door, TREE_READ, &[&numbers(both), &four]);
    assert_eq!(read, (TREE_READ, b"text".to_vec()));
    let written = through(&shared, door, TREE_WRITE, &[&numbers(both), b"next"]);
    assert_eq!(written.0, TREE_WRITE);
    assert_eq!(all(&mut files, both), b"next");
    assert_eq!(all(&mut files, read_only), b"text");
}

#[test]
fn a_door_that_changes() {
    let shared = service();
    let mut files = open(&shared, 0);
    let root = files.root();
    let file = files.create(root, b"f", Kind::File, 0o600).unwrap();
    let door = shared.borrow_mut().0.open_door(0).unwrap();
    // Only what the client holds, and only files.
    let set = files.set_door_file(&[door], file, true, true);
    assert_eq!(set, Err(HostError::NotFound));
    files.hold(file);
    files.create_link(root, b"l", b"/f").unwrap();
    let link = files.lookup(root, b"l").unwrap().0;
    for node in [root, link] {
        files.hold(node);
        let set = files.set_door_file(&[door], node, true, false);
        assert_eq!(set, Err(HostError::Denied));
    }
    let set = files.set_door_file(&[door + 1], file, true, true);
    assert_eq!(set, Err(HostError::NotFound));
    let rights = [&door.to_le_bytes()[..], &file.to_le_bytes(), &[4]];
    let unknown = request(&shared, 0, TREE_DOOR_FILE, &rights);
    assert_eq!(unknown, refused(ERR_MALFORMED));

    let may = |op| {
        let request = sample(op, file, false);
        shared.borrow().0.check_door(0, door, op, &request).is_ok()
    };
    files.set_door_file(&[door], file, true, true).unwrap();
    assert!(may(TREE_READ) && may(TREE_WRITE));
    // The new rights are instead of the old ones.
    files.set_door_file(&[door], file, true, false).unwrap();
    assert!(may(TREE_READ) && !may(TREE_WRITE));
    files.set_door_file(&[door], file, false, false).unwrap();
    assert!(!may(TREE_READ) && !may(TREE_STAT));

    // It is still there without a name, but not when the client lets go.
    files.set_door_file(&[door], file, true, false).unwrap();
    files.remove(root, b"f").unwrap();
    assert!(may(TREE_READ));
    files.release(file);
    assert!(!may(TREE_READ) && !may(TREE_STAT));

    // A closed one stays closed, and its number is not used again.
    files.close_door(0, door).unwrap();
    assert_eq!(files.close_door(0, door), Err(HostError::NotFound));
    let next = shared.borrow_mut().0.open_door(0).unwrap();
    assert!(next > door);
    // Another tree has its own.
    let _other = open(&shared, 1);
    let there = request(&shared, 1, TREE_CLOSE_DOOR, &[&next.to_le_bytes()]);
    assert_eq!(there, refused(ERR_NOT_FOUND));
    // They close with the tree.
    let service = &mut shared.borrow_mut().0;
    service.close_tree(0);
    assert!(service.check_door(0, next, TREE_STAT, &[0; 8]).is_err());
    assert!(service.open_door(0).is_err());
}

#[test]
fn too_many_doors() {
    let shared = service();
    let mut files = open(&shared, 0);
    let root = files.root();
    let made: Vec<Node> = (0..=MAX_DOOR_FILES / MAX_DOORS)
        .map(|i| {
            let name = format!("{i}");
            let file = files.create(root, name.as_bytes(), Kind::File, 0o600);
            let file = file.unwrap();
            files.hold(file);
            file
        })
        .collect();
    let (one_more, most) = made.split_last().unwrap();
    let open = || shared.borrow_mut().0.open_door(0);
    let doors: Vec<u64> = (0..MAX_DOORS).map(|_| open().unwrap()).collect();
    assert_eq!(open(), Err(ERR_GRANTS_FULL));
    for door in &doors {
        for file in most {
            files.set_door_file(&[*door], *file, true, false).unwrap();
        }
    }
    let full = Err(HostError::NoMemory);
    assert_eq!(
        files.set_door_file(&[doors[0]], *one_more, true, false),
        full
    );
    // Those that are there can still change, and closing one makes room.
    files
        .set_door_file(&[doors[0]], most[0], true, true)
        .unwrap();
    files.close_door(0, doors[1]).unwrap();
    assert!(open().is_ok());
    files
        .set_door_file(&[doors[0]], *one_more, true, false)
        .unwrap();
}

const KEY: [u8; 16] = [9; 16];

/// A grant as the powerbox makes it. Returns its badge.
fn grant(shared: &Shared, path: &[u8], rights: u8) -> u64 {
    let (service, now) = &mut *shared.borrow_mut();
    let request = [&[rights][..], &7u64.to_le_bytes(), path].concat();
    let answer = service.handle_powerbox(0, GRANT, &request, &mut [0; MAX_REPLY], *now);
    answer.mint.unwrap()
}

/// `PICKED_FILE`.
fn bring(shared: &Shared, badge: u64, key: &[u8]) -> Result<u32, Code> {
    let (service, now) = &mut *shared.borrow_mut();
    let mut out = [0; MAX_REPLY];
    let answer = service.handle_powerbox(badge, PICKED_FILE, key, &mut out, *now);
    let (number, name) = out[..answer.len].split_first_chunk().unwrap();
    let number = u32::from_le_bytes(*number);
    match answer.op {
        PICKED_FILE => {
            assert_eq!(name, service.grants().file(badge).unwrap().1);
            Ok(number)
        }
        _ => Err(number),
    }
}

/// As the server answers a request, also through a door.
fn asked(shared: &Shared, door: Option<u64>, op: u32, payload: &[u8]) -> (u32, Vec<u8>) {
    let checked = shared.borrow().0.check(0, door, op, payload);
    match checked {
        Ok(()) => request(shared, 0, op, &[payload]),
        Err(code) => refused(code),
    }
}

/// An app's client, whose requests are checked as the server does it.
struct Checked(Shared);

impl Channel for Checked {
    fn call(
        &mut self,
        op: u32,
        message: &mut [u8; 4080],
        len: usize,
    ) -> Result<(u32, usize), HostError> {
        let (op, reply) = asked(&self.0, None, op, &message[..len]);
        message[..reply.len()].copy_from_slice(&reply);
        Ok((op, reply.len()))
    }

    fn counts(&mut self, _place: usize) -> Option<Box<dyn Counts>> {
        counts(&self.0, 0)
    }
}

fn an_app() -> (Shared, Disk<Checked>) {
    let shared = service();
    for path in [&b"/film"[..], b"/notes", b"/secret"] {
        shared.borrow_mut().0.write(path, 0, b"text").unwrap();
    }
    drop(open(&shared, 0));
    let root = shared.borrow().0.trees.list[&0].root;
    let app = Disk::new(Checked(shared.clone()), root);
    assert_eq!(asked(&shared, None, TREE_PICKS, &KEY), (TREE_PICKS, vec![]));
    (shared, app)
}

fn find(files: &mut impl Files, path: &[&[u8]]) -> Result<Node, HostError> {
    let root = files.root();
    let mut found = files.metadata(root).map(|metadata| (root, metadata));
    for (i, name) in path.iter().enumerate() {
        let (folder, before) = found?;
        found = files.lookup(folder, name);
        // The rest of the way in one request leads to the same place, from each folder.
        let walk = files.walk(folder, None, &path[i..=i]).unwrap();
        assert_eq!(walk.folder, before);
        assert_eq!(walk.missing, found == Err(HostError::NotFound));
        assert_eq!(walk.found.first(), found.as_ref().ok());
    }
    if let (Ok(last), true) = (&found, path.len() > 1) {
        let walk = files.walk(root, None, path).unwrap();
        assert_eq!((walk.found.last(), walk.missing), (Some(last), false));
    }
    found.map(|(node, _)| node)
}

fn contents(files: &mut impl Files, file: Node) -> Result<Vec<u8>, HostError> {
    let mut text = [0; 20];
    let len = files.read_file(file, 0, &mut text)?;
    Ok(text[..len].to_vec())
}

#[test]
fn a_program_gets_only_what_was_picked() {
    let (shared, mut app) = an_app();
    let film = grant(&shared, b"/film", RIGHT_READ);
    let notes = grant(&shared, b"/notes", RIGHT_READ | RIGHT_WRITE);
    assert_eq!(bring(&shared, film, &KEY), Ok(1));
    assert_eq!(bring(&shared, notes, &KEY), Ok(2));
    assert_eq!(bring(&shared, notes, &KEY), Ok(2));
    let film = find(&mut app, &[PICKED, b"1", b"film"]).unwrap();
    let notes = find(&mut app, &[PICKED, b"2", b"notes"]).unwrap();
    let picked = find(&mut app, &[PICKED]).unwrap();
    let names = |app: &mut Disk<Checked>, folder| {
        let entries = app.list(folder).unwrap().into_iter();
        entries.map(|e| (e.name, e.kind)).collect::<Vec<_>>()
    };
    let folder = |name: &[u8]| (name.to_vec(), Kind::Folder);
    assert_eq!(names(&mut app, picked), [folder(b"1"), folder(b"2")]);
    let two = find(&mut app, &[PICKED, b"2"]).unwrap();
    assert_eq!(names(&mut app, two), [(b"notes".to_vec(), Kind::File)]);
    for path in [
        [PICKED, b"3", b"film"],
        [PICKED, b"0", b"film"],
        [PICKED, b"01", b"film"],
        [PICKED, b"1", b"notes"],
        [PICKED, b"1", b"secret"],
        [PICKED, b"1", b".."],
    ] {
        assert_eq!(find(&mut app, &path), Err(HostError::NotFound));
    }

    let seen = |app: &mut Disk<Checked>, node| app.metadata(node).unwrap().permissions;
    assert_eq!([film, notes].map(|n| seen(&mut app, n)), [0o444, 0o644]);
    assert_eq!(contents(&mut app, film), Ok(b"text".to_vec()));
    app.hold(notes);
    app.write_file(notes, 0, b"new ").unwrap();
    app.set_size(notes, 2).unwrap();
    assert_eq!(app.write_file(film, 0, b"new"), Err(HostError::Denied));
    assert_eq!(app.set_size(film, 0), Err(HostError::Denied));
    assert_eq!(asked(&shared, None, TREE_SYNC, &[]).0, TREE_SYNC);
    let mut service = after_crash(&shared);
    assert_eq!(read(&mut service, b"/notes"), Ok(b"ne".to_vec()));
    assert_eq!(read(&mut service, b"/film"), Ok(b"text".to_vec()));
}

/// Every op, on the folders and the file, and with a folder of the app's own on the other side.
#[test]
fn a_picked_file_gets_no_other_name() {
    let (shared, mut app) = an_app();
    let badge = grant(&shared, b"/notes", RIGHT_READ | RIGHT_WRITE);
    bring(&shared, badge, &KEY).unwrap();
    let root = app.root();
    let own = app.create(root, b"own", Kind::File, 0o644).unwrap();
    let picked = find(&mut app, &[PICKED]).unwrap();
    let folder = find(&mut app, &[PICKED, b"1"]).unwrap();
    let file = find(&mut app, &[PICKED, b"1", b"notes"]).unwrap();
    let on_folder = [
        TREE_STAT,
        TREE_LOOKUP,
        TREE_WALK,
        TREE_LIST,
        TREE_HOLD,
        TREE_RELEASE,
    ];
    let on_file = [
        TREE_STAT,
        TREE_READ,
        TREE_READ_SHARED,
        TREE_PAGES,
        TREE_WRITE,
        TREE_WRITE_SHARED,
        TREE_SIZE,
        TREE_MODIFIED,
        TREE_HOLD,
        TREE_RELEASE,
        TREE_MAP,
        TREE_DOOR_FILE,
    ];
    let about_none = [
        TREE_SYNC,
        TREE_SPACE,
        TREE_MAKE_ROOM,
        TREE_DOOR,
        TREE_CLOSE_DOOR,
        TREE_PICKS,
    ];
    for op in ALL_OPS.filter(|op| !about_none.contains(op)) {
        for (node, allowed) in [
            (picked, &on_folder[..]),
            (folder, &on_folder),
            (file, &on_file),
        ] {
            let payload = sample(op, node, true);
            let checked = shared.borrow().0.check(0, None, op, &payload);
            assert_eq!(checked.is_ok(), allowed.contains(&op), "{op} {node}");
        }
    }
    let denied = Err(HostError::Denied);
    assert_eq!(app.add_name(file, root, b"mine"), denied);
    assert_eq!(app.rename(folder, b"notes", root, b"mine"), denied);
    for to in [picked, folder] {
        assert_eq!(app.rename(root, b"own", to, b"notes"), denied);
        assert_eq!(app.add_name(own, to, b"new"), denied);
        assert_eq!(app.create(to, b"new", Kind::File, 0).map(drop), denied);
        assert_eq!(app.remove(to, b"notes"), denied);
    }
    // The app's own files are as before.
    app.rename(root, b"own", root, b"other").unwrap();
    app.remove(root, b"other").unwrap();
}

#[test]
fn a_picked_file_goes_with_its_grant() {
    let (shared, mut app) = an_app();
    let read_only = grant(&shared, b"/film", RIGHT_READ);
    bring(&shared, read_only, &KEY).unwrap();
    let path = [PICKED, b"1", b"film"];
    let file = find(&mut app, &path).unwrap();
    app.hold(file);
    assert_eq!(app.write_file(file, 0, b"new"), Err(HostError::Denied));
    // Picked once more, as the place to save to.
    let to_write = grant(&shared, b"/film", RIGHT_READ | RIGHT_WRITE);
    assert_eq!(bring(&shared, to_write, &KEY), Ok(1));
    app.write_file(file, 0, b"new ").unwrap();
    let revoke = |badge: u64| shared.borrow_mut().0.grants().revoke(badge);
    // And again, now only to be read. That holds for a program that has it open, too.
    let again = grant(&shared, b"/film", RIGHT_READ);
    bring(&shared, again, &KEY).unwrap();
    assert_eq!(app.write_file(file, 0, b"text"), Err(HostError::Denied));
    assert!(revoke(again));
    app.write_file(file, 0, b"new ").unwrap();
    assert!(revoke(to_write));
    assert_eq!(app.write_file(file, 0, b"text"), Err(HostError::Denied));
    assert_eq!(contents(&mut app, file), Ok(b"new ".to_vec()));
    // The app has ended, as far as the desktop knows. It has the file open.
    assert!(revoke(read_only));
    for op in [
        TREE_STAT,
        TREE_HOLD,
        TREE_READ,
        TREE_MAP,
        TREE_READ_SHARED,
        TREE_PAGES,
    ] {
        let payload = sample(op, file, false);
        assert_eq!(asked(&shared, None, op, &payload), refused(ERR_REVOKED));
    }
    assert_eq!(find(&mut app, &path), Err(HostError::NotFound));
    let picked = find(&mut app, &[PICKED]).unwrap();
    assert!(app.list(picked).unwrap().is_empty());
    app.release(file);
    assert_eq!(
        asked(&shared, None, TREE_STAT, &file.to_le_bytes()),
        refused(ERR_REVOKED)
    );
    assert_eq!(bring(&shared, read_only, &KEY), Err(ERR_REVOKED));
}

/// A process that locked itself in has a door, and what that leads to it cannot give to anybody.
#[test]
fn a_locked_process_does_not_pass_a_pick_on() {
    let (shared, mut app) = an_app();
    let badge = grant(&shared, b"/film", RIGHT_READ);
    bring(&shared, badge, &KEY).unwrap();
    let file = find(&mut app, &[PICKED, b"1", b"film"]).unwrap();
    app.hold(file);
    let [door, other] = [(); 2].map(|()| shared.borrow_mut().0.open_door(0).unwrap());
    let both = app.set_door_file(&[door], file, true, true);
    assert_eq!(both, Err(HostError::Denied));
    app.set_door_file(&[door], file, true, false).unwrap();
    let check = |door: u64, op: u32, payload: &[u8]| {
        let service = &shared.borrow().0;
        service.check(0, Some(door), op, payload)
    };
    let read = sample(TREE_READ, file, false);
    assert_eq!(check(door, TREE_READ, &read), Ok(()));
    assert_eq!(check(other, TREE_READ, &read), Err(ERR_DENIED));
    let folder = find(&mut app, &[PICKED, b"1"]).unwrap();
    for op in ALL_OPS {
        if ![TREE_STAT, TREE_READ, TREE_READ_SHARED, TREE_PAGES, TREE_MAP].contains(&op) {
            let payload = sample(op, file, true);
            assert_eq!(check(door, op, &payload), Err(ERR_DENIED), "{op}");
        }
        assert!(check(door, op, &sample(op, folder, false)).is_err(), "{op}");
    }
    // Nor can it say where the next picks go.
    assert_eq!(check(door, TREE_PICKS, &KEY), Err(ERR_DENIED));
    assert!(shared.borrow_mut().0.grants().revoke(badge));
    assert_eq!(check(door, TREE_READ, &read), Err(ERR_REVOKED));
}

#[test]
fn picks_go_to_the_app_that_has_the_key() {
    let (shared, mut app) = an_app();
    let mut other = open(&shared, 1);
    let start = |id: usize, key: &[u8]| request(&shared, id, TREE_PICKS, &[key]);
    // One for the desktop's worker and one for the app's service, and no more.
    assert_eq!(start(0, &KEY), refused(ERR_EXISTS));
    assert_eq!(start(0, &[7; 16]), (TREE_PICKS, vec![]));
    assert_eq!(start(0, &[8; 16]), refused(ERR_EXISTS));
    for taken in [&KEY[..], &[7; 16]] {
        assert_eq!(start(1, taken), refused(ERR_EXISTS));
    }
    assert_eq!(start(1, &KEY[1..]), refused(ERR_MALFORMED));
    assert_eq!(find(&mut other, &[PICKED]), Err(HostError::NotFound));
    let badge = grant(&shared, b"/film", RIGHT_READ);
    for key in [&[8; 16][..], &KEY[1..], &[]] {
        assert_eq!(bring(&shared, badge, key), Err(ERR_NOT_FOUND));
    }
    assert_eq!(bring(&shared, badge, &KEY), bring(&shared, badge, &[7; 16]));
    let file = find(&mut app, &[PICKED, b"1", b"film"]).unwrap();
    assert_eq!(other.metadata(file), Err(HostError::NotFound));
    let folder = grant(&shared, b"/linux", RIGHT_READ);
    assert_eq!(bring(&shared, folder, &KEY), Err(ERR_IS_A_DIRECTORY));
    shared.borrow_mut().0.close_tree(0);
    assert_eq!(bring(&shared, badge, &KEY), Err(ERR_NOT_FOUND));
}

/// Content of two steps and a half, as one byte in each chunk.
const LARGE: u64 = 2 * REMOVE_STEP + REMOVE_STEP / 2 - 1;

/// A service with the file `/linux/large` and no tree.
fn with_large_file() -> Shared {
    let mut service = Service::new(8192, [7; 32], 1).unwrap();
    let make = |fs: &mut Fs<_>, vol, dir, name: &[u8]| fs.mkdir(vol, dir, name).map(drop);
    service.mutate(b"/linux", make).unwrap();
    make_large(&mut service, b"/linux/large");
    Rc::new(RefCell::new((service, 5)))
}

fn make_large(service: &mut Service, path: &[u8]) {
    let make = |fs: &mut Fs<_>, vol, dir, name: &[u8]| {
        let file = fs.create_at(vol, dir, name, Some(CHUNK_LOG2))?;
        for at in (0..LARGE).step_by(1 << CHUNK_LOG2) {
            fs.write(vol, file, at, b"x")?;
        }
        fs.truncate(vol, file, LARGE)
    };
    service.mutate(path, make).unwrap();
}

/// How many steps it takes until nothing is left to remove.
fn steps(service: &mut Service) -> usize {
    let mut steps = 1;
    while service.remove_step() {
        steps += 1;
    }
    steps
}

fn used(service: &mut Service) -> u64 {
    let (fs, vol) = service.fs().unwrap();
    fs.volume_space(vol).unwrap().used
}

/// TFS-029: whichever way a large file goes, its name is gone at once and its content in steps.
#[test]
fn a_large_file_is_removed_in_steps() {
    use crate::protocol::{REMOVE, RENAME, WRITE};
    let small = {
        let shared = with_large_file();
        let service = &mut shared.borrow_mut().0;
        let before = used(service);
        service.remove(b"/linux/large").unwrap();
        assert_eq!(unlinked(service), 1);
        assert!(service.more_to_remove() && !service.more_to_remove());
        assert_eq!(steps(service), 3);
        assert_eq!(unlinked(service), 0);
        assert!(used(service) < before / 4);
        used(service)
    };
    let general = |service: &mut Service, op, payload: &[u8]| {
        let mut out = [0; MAX_REPLY];
        assert_eq!(
            service.handle(Access::General, op, payload, &mut out, 5).0,
            op
        );
    };
    let ways: [&dyn Fn(&Shared); 5] = [
        &|shared| general(&mut shared.borrow_mut().0, REMOVE, b"/linux/large"),
        // Something else takes its place.
        &|shared| {
            let (service, _) = &mut *shared.borrow_mut();
            let new = [&[0; 8][..], &[10, 0], b"/linux/newx"].concat();
            general(service, WRITE, &new);
            let names = [&[10, 0][..], b"/linux/new", b"/linux/large"].concat();
            general(service, RENAME, &names);
            assert_eq!(read(service, b"/linux/large"), Ok(b"x".to_vec()));
        },
        &|shared| {
            let mut files = open(shared, 0);
            let root = files.root();
            let (file, _) = files.lookup(root, b"large").unwrap();
            files.remove(root, b"large").unwrap();
            assert_eq!(files.lookup(root, b"large"), Err(HostError::NotFound));
            // The client knows its number, and nothing of it is there any more.
            assert_eq!(files.metadata(file), Err(HostError::NotFound));
            let node = file.to_le_bytes();
            for (op, rest) in [
                (TREE_READ, &[0; 12][..]),
                (TREE_HOLD, &[]),
                (TREE_SIZE, &[0; 8]),
            ] {
                let answer = request(shared, 0, op, &[&node, rest]);
                assert_eq!(answer, refused(ERR_NOT_FOUND), "{op}");
            }
        },
        // Open when its name goes, and closed later.
        &|shared| {
            let mut files = open(shared, 0);
            let root = files.root();
            let (file, _) = files.lookup(root, b"large").unwrap();
            files.hold(file);
            files.remove(root, b"large").unwrap();
            assert!(!shared.borrow_mut().0.remove_step());
            let last = LARGE / (1 << CHUNK_LOG2) * (1 << CHUNK_LOG2);
            let mut byte = [0];
            assert_eq!(files.read_file(file, last, &mut byte), Ok(1));
            assert_eq!(byte, *b"x");
            files.release(file);
            assert_eq!(files.metadata(file), Err(HostError::NotFound));
        },
        // The same, but the program ends.
        &|shared| {
            let mut files = open(shared, 0);
            let root = files.root();
            let (file, _) = files.lookup(root, b"large").unwrap();
            files.hold(file);
            files.remove(root, b"large").unwrap();
            shared.borrow_mut().0.close_tree(0);
        },
    ];
    for (i, go) in ways.iter().enumerate() {
        let shared = with_large_file();
        go(&shared);
        let service = &mut shared.borrow_mut().0;
        assert!(service.more_to_remove(), "way {i}");
        assert_eq!(steps(service), 3, "way {i}");
        assert_eq!(unlinked(service), 0, "way {i}");
        assert!(used(service) <= small + 32, "way {i}");
    }
}

#[test]
fn what_is_left_of_a_large_file_is_removed_after_a_crash() {
    for taken in 0..3 {
        let shared = with_large_file();
        {
            let service = &mut shared.borrow_mut().0;
            service.remove(b"/linux/large").unwrap();
            (0..taken).for_each(|_| assert!(service.remove_step()));
        }
        let mut service = after_crash(&shared);
        // The mount itself takes one step.
        let left = 2 - taken;
        assert_eq!(service.more_to_remove(), left > 0);
        assert_eq!(unlinked(&mut service), left.min(1));
        assert_eq!(steps(&mut service), left.max(1));
        assert_eq!(unlinked(&mut service), 0);
        assert_eq!(read(&mut service, b"/linux/large"), Err(ERR_NOT_FOUND));
    }
}

/// A removal that was not saved has not happened, also not in part.
/// The room of what was removed is there again without anybody changing anything more, both when a client asks for it and when
/// the service does it in its own time.
#[test]
fn removed_files_give_their_room_back() {
    for asks in [true, false] {
        let mut service = Service::new(32_768, [7; 32], 1).unwrap();
        let make = |fs: &mut Fs<_>, vol, dir, name: &[u8]| fs.mkdir(vol, dir, name).map(drop);
        service.mutate(b"/linux", make).unwrap();
        let shared = Rc::new(RefCell::new((service, 5)));
        let mut files = open(&shared, 0);
        let empty = files.space().1;
        let root = files.root();
        let file = files.create(root, b"large", Kind::File, 0o644).unwrap();
        // It cannot be compressed.
        let mut seed = 1_u64;
        let mut part = vec![0; 64 << 10];
        for at in 0..1200 {
            for eight in part.as_chunks_mut::<8>().0 {
                seed = seed.wrapping_mul(6_364_136_223_846_793_005).wrapping_add(1);
                *eight = (seed ^ seed >> 29).to_le_bytes();
            }
            files.write_file(file, at * (64 << 10), &part).unwrap();
        }
        assert!(files.space().1 < empty / 2);
        files.remove(root, b"large").unwrap();
        if asks {
            let steps = (0..100).take_while(|_| {
                let (op, more) = request(&shared, 0, TREE_MAKE_ROOM, &[]);
                assert_eq!(op, TREE_MAKE_ROOM);
                more == [1]
            });
            assert!((30..50).contains(&steps.count()));
        } else {
            let service = &mut shared.borrow_mut().0;
            service.save().unwrap();
            assert!(service.more_to_remove());
            steps(service);
            assert!(!service.more_to_remove());
        }
        assert!(files.space().1 > empty / 10 * 9, "{asks}");
    }
}

/// A file is removed to make room, and what comes next gets that room at once (DOS-357).
#[test]
fn a_full_disk_has_room_right_after_a_removal() {
    let shared = service();
    let mut files = open(&shared, 0);
    let root = files.root();
    let mut rng = tfs::dev::sim::SimRng::new(3);
    let mut fill = |files: &mut Disk<Client>| {
        let file = files.create(root, b"large", Kind::File, 0o644).unwrap();
        let mut done = 0;
        loop {
            // Nothing that packs well.
            let data: Vec<u8> = (0..32 << 10).map(|_| rng.below(256) as u8).collect();
            match files.append(file, &data) {
                Ok((len, _)) => done += len,
                Err(error) => break assert_eq!(error, HostError::NoSpace),
            }
        }
        files.remove(root, b"large").unwrap();
        done
    };
    let first = fill(&mut files);
    for _ in 0..3 {
        let again = fill(&mut files);
        assert!(again > first / 10 * 9, "{again} of {first}");
    }
    // The other way to the same files.
    fill(&mut files);
    let service = &mut shared.borrow_mut().0;
    let mut payload = vec![0; 8];
    payload.extend_from_slice(&[6, 0]);
    payload.extend_from_slice(b"/small");
    payload.extend_from_slice(&[1; 1000]);
    let mut out = [0; 64];
    let (op, _) = service.handle(Access::General, WRITE, &payload, &mut out, 9);
    assert_eq!(op, WRITE, "{out:?}");
}

/// A program that makes small changes on a full disk, and each time fails to add something, does not make the disk save again
/// and again for that.
#[test]
fn requests_that_fail_do_not_save_each_time() {
    let shared = service();
    let mut files = open(&shared, 0);
    let root = files.root();
    let mut rng = tfs::dev::sim::SimRng::new(5);
    let mut add = |files: &mut Disk<Client>, file, len| {
        // Nothing that packs well.
        let data: Vec<u8> = (0..len).map(|_| rng.below(256) as u8).collect();
        files.append(file, &data).is_ok()
    };
    let [small, large] =
        [b"small", b"large"].map(|name| files.create(root, name, Kind::File, 0o644).unwrap());
    assert!(add(&mut files, small, 100 << 10));
    while add(&mut files, large, 32 << 10) || add(&mut files, large, 1 << 10) {}
    let txg = || {
        let service = &mut shared.borrow_mut().0;
        service.fs().unwrap().0.tree().pool().txg()
    };
    let before = txg();
    let names = [b"large", b"other"];
    for i in 0..100 {
        files
            .rename(root, names[i % 2], root, names[(i + 1) % 2])
            .unwrap();
        assert!(!add(&mut files, large, 32 << 10));
    }
    let saves = txg() - before;
    // It would be 33 for each.
    assert!(saves < 800, "{saves}");
    // But what a removal gives back is there at once, however little it is.
    files.remove(root, b"small").unwrap();
    assert!(add(&mut files, large, 32 << 10));
}

#[test]
fn a_removal_that_fails_takes_nothing() {
    let shared = with_large_file();
    let service = &mut shared.borrow_mut().0;
    let (fs, vol) = service.fs().unwrap();
    let dir = fs.resolve(vol, b"/linux").unwrap();
    let file = fs.resolve(vol, b"/linux/large").unwrap();
    let before = used(service);
    service.unlink(dir, b"large", file).unwrap();
    assert_eq!(service.finish(Err(FsError::PoolFull)), Err(ERR_NO_SPACE));
    // Even if somebody still counts on it.
    service.trees.remove_later(file);
    assert_eq!(steps(service), 1);
    assert_eq!(used(service), before);
    assert_eq!(read(service, b"/linux/large").unwrap()[0], b'x');
}

/// One that came back and was then opened and removed belongs to who has it open.
#[test]
fn an_open_file_keeps_its_content() {
    let shared = with_large_file();
    let mut files = open(&shared, 0);
    let root = files.root();
    let (file, _) = files.lookup(root, b"large").unwrap();
    files.hold(file);
    files.remove(root, b"large").unwrap();
    {
        let service = &mut shared.borrow_mut().0;
        service.trees.remove_later(file);
        assert_eq!(steps(service), 1);
        // Nor does it go when somebody else's change fails.
        assert!(service.finish(Err(FsError::PoolFull)).is_err());
        assert_eq!(steps(service), 1);
    }
    let mut byte = [0];
    assert_eq!(files.read_file(file, 0, &mut byte), Ok(1));
    assert_eq!(byte, *b"x");
}

#[test]
fn a_large_file_is_made_smaller_in_steps() {
    const SIZE: u64 = 20_000;
    let shared = with_large_file();
    let mut files = open(&shared, 0);
    let root = files.root();
    let (file, _) = files.lookup(root, b"large").unwrap();
    // Something of others that waits is not lost.
    files.create(root, b"other", Kind::File, 0o600).unwrap();
    let txg = |shared: &Shared| {
        let service = &mut shared.borrow_mut().0;
        service.fs().unwrap().0.tree().pool().txg()
    };
    let before = txg(&shared);
    files.set_size(file, SIZE).unwrap();
    let last = files.metadata(file).unwrap();
    assert_eq!(last.size, SIZE);
    files.sync().unwrap();
    // What waited, two steps, and the last one with the change itself.
    assert_eq!(txg(&shared) - before, 4);
    files.set_size(file, LARGE).unwrap();
    let mut data = alloc::vec![9; 3 << CHUNK_LOG2];
    let len = files.read_file(file, 0, &mut data).unwrap();
    let is = |i: usize| u8::from(i == 0 || i == 1 << CHUNK_LOG2) * b'x';
    assert!(data[..len].iter().enumerate().all(|(i, b)| *b == is(i)));
    assert!(files.lookup(root, b"other").is_ok());

    // Holes cost nothing, however long they are.
    files.set_size(file, 1 << 60).unwrap();
    files.write_file(file, 1 << 59, b"far").unwrap();
    let before = txg(&shared);
    files.set_size(file, 1).unwrap();
    files.sync().unwrap();
    assert!(txg(&shared) - before <= 5);
    assert_eq!(files.metadata(file).unwrap().size, 1);

    // The file manager's way: writing at the start makes the file anew.
    make_large(&mut shared.borrow_mut().0, b"/linux/again");
    let before = txg(&shared);
    write_path(&shared, 0, b"/linux/again", b"new");
    assert_eq!(txg(&shared) - before, 3);
    let again = read(&mut shared.borrow_mut().0, b"/linux/again");
    assert_eq!(again, Ok(b"new".to_vec()));
}

/// A grant on the file ends with its name, as for a small one.
#[test]
fn a_grant_does_not_show_what_is_being_removed() {
    for large in [true, false] {
        let shared = with_large_file();
        if !large {
            write_path(&shared, 0, b"/linux/large", b"x");
        }
        let badge = grant(&shared, b"/linux/large", RIGHT_READ | RIGHT_WRITE);
        let service = &mut shared.borrow_mut().0;
        service.remove(b"/linux/large").unwrap();
        let mut out = [0; MAX_REPLY];
        for op in [
            crate::protocol::STAT,
            crate::protocol::READ_AT,
            crate::protocol::REPLACE_COMMIT,
        ] {
            let payload: &[u8] = if op == crate::protocol::READ_AT {
                &[0; 8]
            } else {
                &[]
            };
            let answer = service.handle_powerbox(badge, op, payload, &mut out, 5);
            assert_eq!(answer.op, FAILURE, "{op}, large: {large}");
        }
    }
}

/// Files that each fit in one step do not do so together.
#[test]
fn many_files_are_removed_in_several_transactions() {
    let shared = service();
    let mut files = open(&shared, 0);
    let root = files.root();
    let names: Vec<_> = (0..8u8).map(|i| [b'a' + i]).collect();
    for name in &names {
        let file = files.create(root, name, Kind::File, 0o600).unwrap();
        files.set_size(file, REMOVE_STEP / 2).unwrap();
    }
    files.sync().unwrap();
    let txg = || {
        let service = &mut shared.borrow_mut().0;
        service.fs().unwrap().0.tree().pool().txg()
    };
    let before = txg();
    for name in &names {
        files.remove(root, name).unwrap();
    }
    files.sync().unwrap();
    assert!(txg() - before >= 4);
}

/// A home with files in it, as an app's tree 0 that is closed.
fn home() -> (Shared, Disk<Checked>) {
    let shared = service();
    {
        let service = &mut shared.borrow_mut().0;
        let make = |fs: &mut tfs::fs::Fs<MemDevice>, vol, dir, name: &[u8]| {
            fs.mkdir(vol, dir, name).map(drop)
        };
        for path in [
            &b"/user"[..],
            b"/user/apps",
            b"/user/settings",
            b"/user/.trash",
            b"/user/Music",
            b"/user/Music/apps",
        ] {
            service.mutate(path, make).unwrap();
        }
        service.write(b"/user/letter", 0, b"text").unwrap();
    }
    let root = shared
        .borrow_mut()
        .0
        .open_home_tree(0, &[&KEY[..], &[0]].concat(), 5)
        .unwrap();
    (shared.clone(), Disk::new(Checked(shared), root))
}

fn set_open(shared: &Shared, is_open: bool) {
    let request = [&KEY[..], &[u8::from(is_open)]].concat();
    shared.borrow_mut().0.set_home_open(&request).unwrap();
}

#[test]
fn the_home_is_closed_until_the_user_opens_it() {
    let (shared, mut app) = home();
    let root = app.root();
    let denied = refused(ERR_DENIED);
    let letter = {
        let (service, _) = &mut *shared.borrow_mut();
        let (fs, vol) = service.fs().unwrap();
        fs.resolve(vol, b"/user/letter").unwrap()
    };
    // Every operation there is, also the ones that come later.
    let refuses_all = || {
        for op in 40..70 {
            for node in [root, letter] {
                let payload = [&node.to_le_bytes()[..], &root.to_le_bytes(), &[0; 20]].concat();
                if op != TREE_RELEASE {
                    assert_eq!(asked(&shared, None, op, &payload), denied, "op {op}");
                }
            }
        }
    };
    refuses_all();
    set_open(&shared, true);
    let file = find(&mut app, &[b"letter"]).unwrap();
    app.hold(file);
    assert_eq!(contents(&mut app, file).unwrap(), b"text");
    app.write_file(file, 0, b"T").unwrap();
    set_open(&shared, false);
    refuses_all();
    assert!(contents(&mut app, file).is_err() && app.write_file(file, 0, b"no").is_err());
    // A program that has the file open goes on with it.
    set_open(&shared, true);
    assert_eq!(contents(&mut app, file).unwrap(), b"Text");
}

#[test]
fn closing_the_home_takes_the_memory_of_its_files() {
    let (shared, mut app) = home();
    set_open(&shared, true);
    let file = find(&mut app, &[b"letter"]).unwrap();
    app.hold(file);
    let memory = map(&shared, 0, file, 0, true).unwrap().unwrap();
    memory.0.borrow_mut()[0] = b'n';
    set_open(&shared, false);
    assert!(!lives(&memory));
    // What the program did before counts, and nothing after it.
    memory.0.borrow_mut()[1] = b'o';
    set_open(&shared, true);
    assert_eq!(contents(&mut app, file).unwrap(), b"next");
}

#[test]
fn a_door_to_a_file_in_the_home_closes_with_it() {
    let (shared, mut app) = home();
    set_open(&shared, true);
    let file = find(&mut app, &[b"letter"]).unwrap();
    app.hold(file);
    let door = shared.borrow_mut().0.open_door(0).unwrap();
    app.set_door_file(&[door], file, true, true).unwrap();
    let read = [&file.to_le_bytes()[..], &[0; 8], &4u32.to_le_bytes()].concat();
    let ask = || asked(&shared, Some(door), TREE_READ, &read);
    assert_eq!(ask(), (TREE_READ, b"text".to_vec()));
    set_open(&shared, false);
    assert_eq!(ask(), refused(ERR_DENIED));
}

#[test]
fn what_is_not_for_apps_is_not_in_the_home() {
    let (shared, mut app) = home();
    set_open(&shared, true);
    let root = app.root();
    let names = |app: &mut Disk<Checked>, folder| -> Vec<_> {
        let entries = app.list(folder).unwrap().into_iter();
        entries.map(|entry| entry.name).collect()
    };
    assert_eq!(names(&mut app, root), [&b"Music"[..], b"letter"]);
    let total = asked(
        &shared,
        None,
        TREE_LIST,
        &[&root.to_le_bytes()[..], &[0; 4]].concat(),
    );
    assert_eq!(total.1[..4], 2u32.to_le_bytes());
    let music = find(&mut app, &[b"Music"]).unwrap();
    let letter = find(&mut app, &[b"letter"]).unwrap();
    let missing = HostError::NotFound;
    let denied = asked(&shared, None, TREE_DOOR_FILE, &[0; 16]).0;
    assert_eq!(denied, FAILURE);
    for name in [&b"apps"[..], b"settings", b".trash"] {
        assert_eq!(find(&mut app, &[name]), Err(missing));
        assert_eq!(find(&mut app, &[name, b"x"]), Err(missing));
        assert_eq!(app.remove(root, name), Err(missing));
        // Not taken out, and nothing put in its place.
        assert_eq!(app.rename(root, name, music, b"mine"), Err(missing));
        assert!(app.rename(root, b"Music", root, name).is_err());
        assert!(app.create(root, name, Kind::Folder, 0o755).is_err());
        assert!(app.create(root, name, Kind::File, 0o644).is_err());
        assert!(app.create_link(root, name, b"/x").is_err());
        assert!(app.add_name(letter, root, name).is_err());
    }
    // The same names further in are the user's.
    let own = find(&mut app, &[b"Music", b"apps"]).unwrap();
    app.create(own, b"settings", Kind::File, 0o644).unwrap();
    app.rename(root, b"letter", music, b"settings").unwrap();
    assert_eq!(names(&mut app, music), [&b"apps"[..], b"settings"]);
    // Nor can they come back when there is none.
    let service = &mut shared.borrow_mut().0;
    let (fs, vol) = service.fs().unwrap();
    let user = fs.resolve(vol, b"/user").unwrap();
    fs.rmdir(vol, user, b".trash").unwrap();
    let request = [&user.to_le_bytes()[..], &[1, 0, 0], b".trash"].concat();
    assert_eq!(
        service.check(0, None, TREE_CREATE, &request),
        Err(ERR_DENIED)
    );
}

#[test]
fn only_its_key_opens_a_home() {
    let (shared, _app) = home();
    let service = &mut shared.borrow_mut().0;
    assert_eq!(
        service.open_home_tree(1, &[&KEY[..], &[0]].concat(), 5),
        Err(crate::protocol::ERR_EXISTS)
    );
    assert_eq!(service.open_home_tree(1, b"short", 5), Err(ERR_MALFORMED));
    for (request, code) in [
        ([[8; 16].as_slice(), &[1]].concat(), ERR_NOT_FOUND),
        ([&KEY[..], &[2]].concat(), ERR_MALFORMED),
        ([&KEY[1..], &[1]].concat(), ERR_MALFORMED),
        (Vec::new(), ERR_MALFORMED),
    ] {
        assert_eq!(service.set_home_open(&request), Err(code));
    }
    // One that only reads.
    let request = [&[8; 16][..], &[1]].concat();
    let root = service.open_home_tree(1, &request, 5).unwrap();
    service.set_home_open(&request).unwrap();
    let request = [&root.to_le_bytes()[..], &[1, 0, 0], b"new"].concat();
    let made = service.handle_tree(1, TREE_CREATE, &request, &mut [0; MAX_REPLY], 5);
    assert_eq!(made.0, FAILURE);
    // The app is gone, and its key with it.
    service.close_tree(0);
    let request = [&KEY[..], &[1]].concat();
    assert_eq!(service.set_home_open(&request), Err(ERR_NOT_FOUND));
    // Nobody has the home as an ordinary tree.
    assert_eq!(service.open_tree(1, b"/user", 5, false), Err(ERR_DENIED));
}

/// A client without counts, which asks for everything.
struct Asking(Client);

impl Channel for Asking {
    fn call(
        &mut self,
        op: u32,
        message: &mut [u8; 4080],
        len: usize,
    ) -> Result<(u32, usize), HostError> {
        self.0.call(op, message, len)
    }
}

/// Clients of the same files: 0 and 1 are two processes of one app, 2 has a folder of theirs, and 3 is somebody else who asks for everything.
struct Many {
    shared: Shared,
    told: [Disk<Client>; 3],
    asking: [Disk<Asking>; 2],
}

const NAMES: [&[u8]; 4] = [b"a", b"b", b"c", b"inner"];

/// Names from the front of `path`, at most three.
fn names(path: u8) -> Vec<&'static [u8]> {
    let name = |shift: u8| NAMES[usize::from(path >> shift & 3)];
    let len = usize::from(path >> 6).clamp(1, 3);
    [name(0), name(2), name(4)][..len].to_vec()
}

fn full(names: &[&[u8]]) -> Vec<u8> {
    [&b"/linux/"[..], &names.join(&b'/')].concat()
}

impl Many {
    fn new() -> Many {
        let shared = service();
        let first = open(&shared, 0);
        let root = shared.borrow().0.trees.list[&0].root;
        let second = Disk::new(Client(shared.clone(), 0), root);
        let mut other = Disk::new(Client(shared.clone(), 0), root);
        let inner = other.create(root, b"inner", Kind::Folder, 0o755).unwrap();
        let tree = |id, path: &[u8]| {
            let opened = shared.borrow_mut().0.open_tree(id, path, 5, false);
            opened.unwrap()
        };
        assert_eq!(tree(2, b"/linux/inner"), inner);
        let third = Disk::new(Client(shared.clone(), 2), inner);
        let asking = [(8, &b"/linux"[..]), (9, b"/linux/inner")].map(|(id, path)| {
            let root = tree(id, path);
            Disk::new(Asking(Client(shared.clone(), id)), root)
        });
        Many {
            shared,
            told: [first, second, third],
            asking,
        }
    }

    /// Every client gets the answer now that one gets who never keeps any.
    fn compare(&mut self, path: u8) {
        for (i, told) in self.told.iter_mut().enumerate() {
            let asking = &mut self.asking[i / 2];
            let root = told.root();
            let names = names(path);
            // What they do about a folder that is gone is up to the test of walks.
            let (Ok(a), Ok(b)) = (
                told.walk(root, None, &names),
                asking.walk(root, None, &names),
            ) else {
                panic!("the root is always there");
            };
            assert_eq!(
                (a.folder, &a.found, a.missing),
                (b.folder, &b.found, b.missing),
                "client {i}, {names:?}"
            );
            for (node, metadata) in a.found {
                assert_eq!(told.metadata(node), asking.metadata(node));
                if metadata.kind == Kind::Link {
                    assert_eq!(told.read_link(node), asking.read_link(node));
                }
                if metadata.kind == Kind::Folder {
                    same_list(&self.shared, told, asking, node);
                }
            }
            same_list(&self.shared, told, asking, root);
            let name = names[0];
            assert_eq!(told.lookup(root, name), asking.lookup(root, name));
        }
    }

    /// A change by client `who`, or by path if there is none. Many are refused, which is also a test.
    fn change(&mut self, who: u8, what: u8, path: u8, other: u8) {
        let (from, to) = (names(path), names(other));
        let Some(client) = self.told.get_mut(usize::from(who)) else {
            let service = &mut self.shared.borrow_mut().0;
            // The folder that is a tree of its own stays.
            if from == [b"inner"] || to == [b"inner"] {
                return;
            }
            let (from, to) = (full(&from), full(&to));
            service.settle();
            let _ = match what % 5 {
                0 => service.write(&from, 0, b"text"),
                1 => service.remove(&from),
                2 => service.rename(&from, &to),
                3 => service.mutate(&from, |fs, vol, dir, name| {
                    fs.symlink(vol, dir, name, b"b/c").map(drop)
                }),
                _ => service.mutate(&from, |fs, vol, dir, name| {
                    fs.mkdir(vol, dir, name).map(drop)
                }),
            };
            service.tell_changes();
            return;
        };
        let root = client.root();
        let mut folder_of = |names: &[&[u8]]| {
            let (_, above) = names.split_last().unwrap();
            let mut at = root;
            for name in above {
                at = client.lookup(at, name).ok()?.0;
            }
            Some(at)
        };
        let (Some(at), Some(there)) = (folder_of(&from), folder_of(&to)) else {
            return;
        };
        let (name, new) = (from.last().unwrap(), to.last().unwrap());
        let is_inner = |folder: Node, name: &[u8]| folder == root && name == b"inner";
        if is_inner(at, name) || is_inner(there, new) {
            return;
        }
        let node = client.lookup(at, name).map(|(node, _)| node);
        let _ = match (what % 9, node) {
            (0, _) => client.create(at, name, Kind::File, 0o644).map(drop),
            (1, _) => client.create(at, name, Kind::Folder, 0o755).map(drop),
            (2, _) => client.create_link(at, name, &to.join(&b'/')),
            (3, _) => client.remove(at, name),
            (4, _) => client.rename(at, name, there, new),
            (5, Ok(node)) => client.add_name(node, there, new),
            (6, Ok(node)) => client.set_permissions(node, 0o600 | u16::from(other & 7)),
            (7, Ok(node)) => client.write_file(node, other.into(), b"more").map(drop),
            (8, Ok(node)) => client.set_modified(node, other.into()),
            _ => Ok(()),
        };
    }
}

/// The service keeps lists itself, so both are compared with what is on the disk.
fn same_list(
    shared: &Shared,
    told: &mut Disk<Client>,
    asking: &mut Disk<impl Channel>,
    folder: Node,
) {
    let list = told.list(folder);
    assert_eq!(list, asking.list(folder));
    let service = &mut shared.borrow_mut().0;
    let (fs, vol) = service.fs().unwrap();
    let mut there = fs.read_dir(vol, folder).unwrap();
    there.sort_by(|a, b| a.name.cmp(&b.name));
    let there = there.into_iter().map(|entry| (entry.obj, entry.name));
    let list = list
        .unwrap()
        .into_iter()
        .map(|entry| (entry.node, entry.name));
    assert!(list.eq(there));
}

/// The installer has the service for itself and never tells it that somebody is done. A folder that it has listed and then
/// emptied is empty.
#[test]
fn lists_without_the_loop() {
    struct Own(Shared);
    impl Channel for Own {
        fn call(
            &mut self,
            op: u32,
            message: &mut [u8; 4080],
            len: usize,
        ) -> Result<(u32, usize), HostError> {
            let (service, now) = &mut *self.0.borrow_mut();
            let request = message[..len].to_vec();
            Ok(service.handle_tree(0, op, &request, message, *now))
        }
    }
    let shared = service();
    let root = open(&shared, 0).root();
    let mut files = Disk::new(Own(shared), root);
    let folder = files.create(root, b"a", Kind::Folder, 0o755).unwrap();
    files.create(folder, b"one", Kind::File, 0o644).unwrap();
    assert_eq!(files.list(folder).unwrap().len(), 1);
    files.create(folder, b"two", Kind::File, 0o644).unwrap();
    assert_eq!(files.list(folder).unwrap().len(), 2);
    files.remove(folder, b"one").unwrap();
    files.remove(folder, b"two").unwrap();
    assert!(files.list(folder).unwrap().is_empty());
}

/// A list that takes many answers is made once, for all who ask for it, and a change is seen by everybody.
#[test]
fn long_lists() {
    let shared = service();
    let mut files = open(&shared, 0);
    let root = files.root();
    let folders = [b"a", b"b"].map(|name| {
        let folder = files.create(root, name, Kind::Folder, 0o755).unwrap();
        // More than is kept of all folders together.
        for i in 0..400_u32 {
            let name = format!("a name that is not short, and has the number {i}");
            files
                .create(folder, name.as_bytes(), Kind::File, 0o644)
                .unwrap();
        }
        folder
    });
    let lists = |folder: Node| {
        let lists = &shared.borrow().0.trees.lists.0;
        lists.iter().any(|(listed, _)| *listed == folder)
    };
    let mut others = [(); 2].map(|()| Disk::new(Client(shared.clone(), 0), root));
    for (folder, name) in folders.into_iter().zip([b"a", b"b"]) {
        for files in &mut others {
            // The service has forgotten that the app knows it.
            assert_eq!(files.lookup(root, name).unwrap().0, folder);
            assert_eq!(files.list(folder).unwrap().len(), 400);
            assert!(lists(folder));
        }
    }
    // The last one always stays, and there is no room for the other.
    assert!(!lists(folders[0]));
    let name = b"a name that is not short, and has the number 7";
    files.remove(folders[1], name).unwrap();
    assert!(!lists(folders[1]));
    let [one, two] = &mut others;
    for (folder, name) in folders.into_iter().zip([b"a", b"b"]) {
        assert_eq!(two.lookup(root, name).unwrap().0, folder);
        same_list(&shared, one, two, folder);
    }
    assert_eq!(one.list(folders[1]).unwrap().len(), 399);
}

proptest! {
    #![proptest_config(ProptestConfig::with_cases(256))]
    /// Whoever changes something, what clients keep of the answers never shows (ADR-0079).
    #[test]
    fn kept_answers_are_as_new_ones(
        changes in prop::collection::vec(any::<(u8, u8, u8, u8, u8, u8)>(), 1..80)
    ) {
        let mut many = Many::new();
        for (who, what, path, other, look, again) in changes {
            many.compare(look);
            many.change(who % 4, what, path, other);
            for path in [look, path, other, again] {
                many.compare(path);
            }
        }
    }
}

fn all_counts(shared: &Shared, id: usize) -> Vec<u64> {
    let page = ReadCounts(shared.clone(), id);
    (0..COUNTS).map(|at| page.read(at)).collect()
}

/// The page says nothing of what others do with files that the client has not found.
#[test]
fn counts_are_about_what_the_client_knows() {
    let shared = service();
    let mut files = open(&shared, 0);
    let root = files.root();
    let known = files.create(root, b"known", Kind::File, 0o644).unwrap();
    let hidden = files.create(root, b"hidden", Kind::Folder, 0o755).unwrap();
    // As after a start: the client has asked for the root and one file.
    shared.borrow_mut().0.close_tree(0);
    let mut files = open(&shared, 0);
    assert_eq!(files.lookup(root, b"known").unwrap().0, known);
    files.metadata(root).unwrap();
    let before = all_counts(&shared, 0);
    assert_ne!(before[0], 0);
    let change = |path: &[u8]| {
        let service = &mut shared.borrow_mut().0;
        service.write(path, 0, b"text").unwrap();
        service.tell_changes();
    };
    change(b"/linux/hidden/new");
    change(b"/elsewhere");
    let badge = grant(&shared, b"/elsewhere", RIGHT_READ);
    assert!(shared.borrow_mut().0.grants().revoke(badge));
    shared.borrow_mut().0.tell_changes();
    assert_eq!(all_counts(&shared, 0), before);
    // Those that it knows are counted, and no others: a file, and a folder with a new name in it.
    change(b"/linux/known");
    let mut expected = before.clone();
    expected[count_of(known)] += 1;
    assert_eq!(all_counts(&shared, 0), expected);
    change(b"/linux/new");
    let after = all_counts(&shared, 0);
    assert!(after[count_of(root)] > expected[count_of(root)]);
    expected[count_of(root)] = after[count_of(root)];
    assert_eq!(after, expected);
    assert_ne!(count_of(hidden), count_of(root));
}

/// A client that asks for more than the service remembers still finds out about the first ones.
#[test]
fn what_is_forgotten_is_not_kept() {
    let shared = service();
    let mut files = open(&shared, 0);
    let root = files.root();
    let first = files.create(root, b"first", Kind::File, 0o644).unwrap();
    assert_eq!(files.metadata(first).unwrap().size, 0);
    // Another process of the same app.
    let mut other = Disk::new(Client(shared.clone(), 0), root);
    for i in 0..300u32 {
        let name = format!("{i}");
        other
            .create(root, name.as_bytes(), Kind::File, 0o644)
            .unwrap();
    }
    assert!(!shared.borrow().0.trees.list[&0].knows(first));
    {
        let service = &mut shared.borrow_mut().0;
        service.write(b"/linux/first", 0, b"text").unwrap();
        service.tell_changes();
    }
    // It has to find the file again, as any that it has not used for long.
    assert_eq!(files.metadata(first), Err(HostError::NotFound));
    assert_eq!(files.lookup(root, b"first").unwrap().1.size, 4);
}

/// Closing the home counts at once also for names that the program has just asked for, and so does the end of the tree.
#[test]
fn kept_answers_end_with_the_access() {
    let (shared, mut app) = home();
    let root = app.root();
    set_open(&shared, true);
    let (letter, metadata) = app.lookup(root, b"letter").unwrap();
    assert_eq!(app.metadata(letter), Ok(metadata));
    assert_eq!(app.lookup(root, b"apps"), Err(HostError::NotFound));
    set_open(&shared, false);
    assert_eq!(app.lookup(root, b"letter"), Err(HostError::Denied));
    assert_eq!(app.metadata(letter), Err(HostError::Denied));
    let walk = app.walk(root, None, &[b"letter"]);
    assert_eq!(walk.unwrap_err(), HostError::Denied);
    set_open(&shared, true);
    assert_eq!(app.lookup(root, b"letter"), Ok((letter, metadata)));
    shared.borrow_mut().0.close_tree(0);
    assert_eq!(all_counts(&shared, 0), [0; COUNTS]);
    assert!(app.lookup(root, b"letter").is_err());
}

/// What the user takes back of a picked file is seen in its permissions, also those that were kept.
#[test]
fn kept_permissions_of_picked_files_follow_the_grant() {
    let (shared, mut app) = an_app();
    let badge = grant(&shared, b"/film", RIGHT_READ | RIGHT_WRITE);
    assert!(bring(&shared, badge, &KEY).is_ok());
    let file = find(&mut app, &[PICKED, b"1", b"film"]).unwrap();
    for _ in 0..2 {
        assert_eq!(app.metadata(file).unwrap().permissions, 0o644);
    }
    shared.borrow_mut().0.grants().revoke(badge);
    shared.borrow_mut().0.tell_changes();
    let after = app.metadata(file).map(|metadata| metadata.permissions);
    assert_ne!(after, Ok(0o644));
}

/// After a failed change is dropped, and after the disk had to be mounted again.
#[test]
fn a_failed_change_is_not_kept() {
    let mut many = Many::new();
    many.compare(0);
    let service = &mut many.shared.clone();
    let failed = service
        .borrow_mut()
        .0
        .mutate(b"/linux/a", |fs, vol, dir, name| {
            fs.create_at(vol, dir, name, None)?;
            Err(FsError::PoolFull)
        });
    assert!(failed.is_err());
    service.borrow_mut().0.tell_changes();
    many.compare(0);
    let before = all_counts(service, 0)[0];
    service.borrow_mut().0.remount();
    service.borrow_mut().0.drop_changes();
    service.borrow_mut().0.tell_changes();
    assert!(all_counts(service, 0)[0] > before);
    many.change(3, 0, 0, 0);
    many.compare(0);
    let root = many.told[0].root();
    assert_eq!(many.told[0].lookup(root, b"a").unwrap().1.size, 4);
}

fn make_folder(shared: &Shared, path: &[u8]) {
    let service = &mut shared.borrow_mut().0;
    let done = service.handle(Access::General, MKDIR, path, &mut [0; 8], 6);
    assert_eq!(done, (MKDIR, 0));
}

#[test]
fn an_app_finds_what_it_read_the_last_time() {
    let shared = service();
    let mut files = open(&shared, 0);
    let root = files.root();
    let data = vec![7; 2 * MAPPED_BYTES];
    let file = files.create(root, b"f", Kind::File, 0o644).unwrap();
    files.write_file(file, 0, &data).unwrap();
    for app in [b"/linux/one", b"/linux/two"] {
        make_folder(&shared, app);
    }
    let start = |id, app: &[u8], to_read: u8| {
        let app = &[b"/linux/", app].concat()[..];
        let request = [&[app.len() as u8][..], app, &[to_read], b"/linux"].concat();
        shared.borrow_mut().0.open_app_tree(id, &request, 5)
    };
    let close = |id| shared.borrow_mut().0.close_tree(id);
    let seen = Seen::default();
    let look = |id, name: &[u8]| {
        let (op, _) = request(&shared, id, TREE_LOOKUP, &[&root.to_le_bytes(), name]);
        assert_eq!(op, TREE_LOOKUP);
        let (op, _) = request(&shared, id, TREE_HOLD, &[&file.to_le_bytes()]);
        assert_eq!(op, TREE_HOLD);
        seen.pages(&shared, id, file, 0, 9).unwrap().1
    };
    assert_eq!(start(1, b"one", 1), Ok(root));
    assert!(look(1, b"f"));
    // Two trees of one app, also one that it may change.
    assert_eq!(start(2, b"one", 0), Ok(root));
    assert!(!look(2, b"f"));
    close(1);
    close(2);
    assert_eq!(seen.kept(), 1);
    // Another app, and a tree of nobody's, see nothing of it, and read for themselves.
    assert_eq!(start(1, b"two", 1), Ok(root));
    assert!(look(1, b"f"));
    assert!(look(0, b"f"));
    assert_eq!(seen.kept(), 3);
    close(0);
    assert_eq!(seen.kept(), 2);
    // Whoever starts it makes its folder each time, and that it is there drops nothing.
    let make = |path| {
        let service = &mut shared.borrow_mut().0;
        service.handle(Access::General, MKDIR, path, &mut [0; 8], 7)
    };
    assert_eq!(make(b"/linux/one").0, FAILURE);
    assert_eq!(seen.kept(), 2);
    assert_eq!(start(3, b"one", 1), Ok(root));
    assert!(!look(3, b"f"));
    close(3);
    // It does not get what the file held before.
    let mut files = open(&shared, 0);
    assert_eq!(files.lookup(root, b"f").map(|found| found.0), Ok(file));
    files.write_file(file, 0, b"new").unwrap();
    assert_eq!(seen.kept(), 0);
    // An app that is removed takes its number with it: another one with that folder is another app.
    close(1);
    assert_eq!(start(1, b"one", 1), Ok(root));
    assert!(look(1, b"f") && !look(1, b"f"));
    close(1);
    files.remove(root, b"one").unwrap();
    assert_eq!(start(1, b"one", 1), Err(ERR_NOT_FOUND));
    make_folder(&shared, b"/linux/one");
    assert_eq!(start(1, b"one", 1), Ok(root));
    assert!(look(1, b"f"));
    for request in [&b""[..], b"\x05/one", b"\x06/linux\x02/linux"] {
        let opened = shared.borrow_mut().0.open_app_tree(5, request, 5);
        assert_eq!(opened, Err(ERR_MALFORMED));
    }
    let protected = b"\x07/config\x01/linux";
    let opened = shared.borrow_mut().0.open_app_tree(5, protected, 5);
    assert_eq!(opened, Err(ERR_DENIED));
}
