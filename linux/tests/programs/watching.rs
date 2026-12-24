// SPDX-License-Identifier: MIT OR Apache-2.0

//! Watching files (`inotify`), as desktop programs and `tail -f` do. Prints every answer and every event.

// The system reads and writes what the compiler does not see.
#![allow(unused_assignments)]

#[macro_use]
mod call;

use call::call;
use std::collections::BTreeMap;
use std::ffi::CString;
use std::fs::{self, File, OpenOptions, Permissions};
use std::io::{Read, Seek, SeekFrom, Write};
use std::os::fd::AsRawFd;
use std::os::unix::fs::{OpenOptionsExt, PermissionsExt, symlink};

const READ: usize = 0;
const WRITE: usize = 1;
const CLOSE: usize = 3;
const POLL: usize = 7;
const LSEEK: usize = 8;
const IOCTL: usize = 16;
const PREAD: usize = 17;
const FCNTL: usize = 72;
const FORK: usize = 57;
const EXIT: usize = 60;
const WAIT4: usize = 61;
const EPOLL_CREATE: usize = 213;
const EPOLL_WAIT: usize = 232;
const EPOLL_CTL: usize = 233;
const INIT: usize = 253;
const ADD: usize = 254;
const REMOVE: usize = 255;
const UTIMENSAT: usize = 280;
const FALLOCATE: usize = 285;
const INIT1: usize = 294;

const HERE: usize = -100isize as usize;
const FIONREAD: usize = 0x541B;
const NONBLOCK: usize = 0o4000;
const CLOEXEC: usize = 0o2000000;
const PATH: i32 = 0o10000000;

const NAMES: [(u32, &str); 16] = [
    (1, "ACCESS"),
    (2, "MODIFY"),
    (4, "ATTRIB"),
    (8, "CLOSE_WRITE"),
    (0x10, "CLOSE_NOWRITE"),
    (0x20, "OPEN"),
    (0x40, "MOVED_FROM"),
    (0x80, "MOVED_TO"),
    (0x100, "CREATE"),
    (0x200, "DELETE"),
    (0x400, "DELETE_SELF"),
    (0x800, "MOVE_SELF"),
    (0x2000, "UNMOUNT"),
    (0x4000, "OVERFLOW"),
    (0x8000, "IGNORED"),
    (0x4000_0000, "ISDIR"),
];
const MODIFY: usize = 2;
const ATTRIB: usize = 4;
const CLOSE_WRITE: usize = 8;
const OPEN: usize = 0x20;
const CREATE: usize = 0x100;
const DELETE: usize = 0x200;
const DELETE_SELF: usize = 0x400;
const ALL: usize = 0xFFF;
/// Without those of programs that only look.
const CHANGES: usize = ALL & !(1 | 0x10 | OPEN);
const ONLY_FOLDER: usize = 0x100_0000;
const NO_FOLLOW: usize = 0x200_0000;
const NOT_REMOVED: usize = 0x400_0000;
const MUST_BE_NEW: usize = 0x1000_0000;
const MASK_ADD: usize = 0x2000_0000;
const ONCE: usize = 0x8000_0000;

fn at<T: ?Sized>(value: &T) -> usize {
    std::ptr::from_ref(value).cast::<u8>() as usize
}

/// An `inotify` descriptor that does not wait.
struct Watcher {
    fd: usize,
    /// Numbers that belong to a move are different each time, so the program prints its own.
    moves: BTreeMap<u32, usize>,
}

impl Watcher {
    fn new() -> Watcher {
        let fd = call(INIT1, [NONBLOCK | CLOEXEC, 0, 0, 0, 0, 0]);
        assert!(fd >= 0, "inotify_init1: {fd}");
        Watcher {
            fd: fd as usize,
            moves: BTreeMap::new(),
        }
    }

    fn add(&self, path: &str, events: usize) -> isize {
        let path = CString::new(path).unwrap();
        call(ADD, [self.fd, at(path.as_bytes_with_nul()), events, 0, 0, 0])
    }

    fn remove(&self, watch: usize) -> isize {
        call(REMOVE, [self.fd, watch, 0, 0, 0, 0])
    }

    /// Print what one call gives, and return how many bytes that was.
    fn read(&mut self, room: usize) -> isize {
        let mut buf = vec![0u8; room];
        let n = call(READ, [self.fd, buf.as_mut_ptr() as usize, room, 0, 0, 0]);
        if n < 0 {
            return n;
        }
        let mut rest = &buf[..n as usize];
        while let Some((head, more)) = rest.split_first_chunk::<16>() {
            let word = |i: usize| u32::from_ne_bytes(*head[i..].first_chunk().unwrap());
            let (watch, events, cookie, len) = (word(0) as i32, word(4), word(8), word(12));
            let (name, more) = more.split_at(len as usize);
            rest = more;
            let end = name.iter().position(|b| *b == 0).unwrap_or(0);
            assert!(name[end..].iter().all(|b| *b == 0), "zeroes after the name");
            let known = NAMES.iter().filter(|(bit, _)| events & bit != 0);
            let words: Vec<&str> = known.map(|(_, name)| *name).collect();
            assert_eq!(
                NAMES.iter().fold(events, |left, (bit, _)| left & !bit),
                0,
                "unknown events"
            );
            let number = self.moves.len() + 1;
            let which = match cookie {
                0 => String::new(),
                cookie => format!(" move {}", self.moves.entry(cookie).or_insert(number)),
            };
            println!(
                "  {watch} {} {:?} ({len}){which}",
                words.join("|"),
                String::from_utf8_lossy(&name[..end])
            );
        }
        n
    }

    /// Print everything that there is.
    fn show(&mut self, what: &str) {
        let mut waiting = 9u32;
        let done = call(IOCTL, [self.fd, FIONREAD, at(&mut waiting), 0, 0, 0]);
        println!("{what}: {waiting} bytes ({done})");
        let mut found = 0;
        loop {
            match self.read(4096) {
                n if n > 0 => found += n,
                end => {
                    assert_eq!((end, found), (-11, waiting as isize));
                    return;
                }
            }
        }
    }
}

fn mistakes() {
    show!("no such flag", INIT1, 1);
    let mut w = Watcher::new();
    show!("closed by exec", FCNTL, w.fd, 1);
    show!("flags", FCNTL, w.fd, 3);
    let waits = call(INIT, [0; 6]) as usize;
    show!("flags", FCNTL, waits, 3);
    show!("close", CLOSE, waits);
    println!("nothing: {} {}", w.read(4096), w.read(1));
    println!("no such file: {}", w.add("nobody", ALL));
    println!("no path: {}", w.add("", ALL));
    println!("no events: {}", w.add("folder", 0));
    println!("unknown events: {}", w.add("folder", 0x1000));
    println!("two ways: {}", w.add("folder", ALL | MUST_BE_NEW | MASK_ADD));
    println!("not a folder: {}", w.add("file", ALL | ONLY_FOLDER));
    println!("not readable: {}", w.add("secret", ALL));
    show!("bad path", ADD, w.fd, 8, ALL);
    show!("no such descriptor", ADD, 99, at(b".\0"), ALL);
    show!("another descriptor", ADD, 1, at(b".\0"), ALL);
    show!("no such descriptor", REMOVE, 99, 1);
    show!("another descriptor", REMOVE, 1, 1);
    println!("no such watch: {} {}", w.remove(1), w.remove(usize::MAX));
    let buffer = [0u64; 2];
    show!("write", WRITE, w.fd, at(&buffer), 16);
    show!("read at a place", PREAD, w.fd, at(&buffer), 16, 0);
    show!("go to a place", LSEEK, w.fd, 0, 0);
    let mut stat = [0u32; 36];
    show!("stat", 5, w.fd, at(&mut stat));
    println!("mode {:o}", stat[6]);

    // One file has one watch.
    println!("first: {}", w.add("folder", CREATE));
    println!("again: {}", w.add("./folder/", DELETE));
    println!("new: {}", w.add("folder", CREATE | MUST_BE_NEW));
    println!("another: {}", w.add("file", MODIFY));
    fs::write("folder/x", "").unwrap();
    fs::remove_file("folder/x").unwrap();
    w.show("only the last events count");
    println!("more: {}", w.add("folder", CREATE | MASK_ADD));
    fs::write("folder/x", "").unwrap();
    fs::remove_file("folder/x").unwrap();
    println!("too short: {} {}", w.read(16), w.read(31));
    println!("just enough: {}", w.read(32));
    w.show("the rest");
    println!("remove: {} {}", w.remove(1), w.remove(1));
    println!("a new number: {}", w.add("folder", CREATE));
    w.show("removed");
}

fn contents() {
    let mut w = Watcher::new();
    println!("watch {} {}", w.add("folder", ALL), w.add("file", ALL));
    println!("{:?}", fs::read("folder/one"));
    w.show("read");
    println!("{:?}", fs::read("file"));
    w.show("read the other");
    let mut file = File::create("folder/new").unwrap();
    w.show("create");
    file.write_all(b"a").unwrap();
    file.write_all(b"b").unwrap();
    file.write_all(b"").unwrap();
    w.show("two writes are one event");
    let copy = file.try_clone().unwrap();
    drop(file);
    w.show("one of two is closed");
    drop(copy);
    w.show("close");
    w.add("folder", CHANGES);
    w.add("file", CHANGES);
    let mut file = OpenOptions::new();
    let mut file = file
        .read(true)
        .write(true)
        .truncate(true)
        .open("folder/new")
        .unwrap();
    w.show("cut off when it is opened");
    file.set_len(10).unwrap();
    show!("fallocate", FALLOCATE, file.as_raw_fd() as usize, 0, 0, 20);
    w.show("other sizes");
    file.set_permissions(Permissions::from_mode(0o600)).unwrap();
    fs::set_permissions("folder", Permissions::from_mode(0o700)).unwrap();
    fs::set_permissions("folder/new", Permissions::from_mode(0o640)).unwrap();
    w.show("permissions");
    let name = b"folder/new\0";
    show!("both times", UTIMENSAT, HERE, at(name), 0, 0);
    w.show("touch");
    let omit = (1u64 << 30) - 2;
    let one = [0, omit, 5, 5];
    show!("one time", UTIMENSAT, HERE, at(name), at(&one), 0);
    w.show("touch -m");
    let none = [0, omit, 0, omit];
    show!("no time", UTIMENSAT, HERE, at(name), at(&none), 0);
    w.show("nothing");
    file.seek(SeekFrom::Start(0)).unwrap();
    println!("{:?}", file.read(&mut [0; 5]));
    drop(file);
    w.show("written, but only read this time");
    drop(OpenOptions::new().read(true).custom_flags(PATH).open("file"));
    w.show("only a path");
}

fn names() {
    let mut w = Watcher::new();
    println!(
        "watch {} {} {}",
        w.add("folder", CHANGES),
        w.add("other", CHANGES),
        w.add("folder/one", CHANGES)
    );
    fs::create_dir("folder/inside").unwrap();
    symlink("one", "folder/link").unwrap();
    fs::hard_link("folder/one", "other/two").unwrap();
    w.show("new names");
    println!("the link itself: {}", w.add("folder/link", ALL | NO_FOLLOW));
    println!("where it leads: {}", w.add("folder/link", CHANGES));
    fs::rename("folder/one", "folder/first").unwrap();
    w.show("rename");
    fs::rename("folder/inside", "other/outside").unwrap();
    fs::rename("other/outside", "away").unwrap();
    w.show("a folder moves");
    let open = OpenOptions::new().append(true).open("folder/first");
    let mut open = open.unwrap();
    fs::rename("folder/first", "other/last").unwrap();
    open.write_all(b"more").unwrap();
    drop(open);
    w.show("an open file moves");
    fs::write("folder/temporary", "new").unwrap();
    fs::write("folder/kept", "old").unwrap();
    w.show("two files");
    println!("watch the old one: {}", w.add("folder/kept", CHANGES));
    fs::rename("folder/temporary", "folder/kept").unwrap();
    w.show("save as programs do");
    fs::remove_file("other/two").unwrap();
    w.show("one name less");
    let last = File::open("other/last").unwrap();
    fs::remove_file("other/last").unwrap();
    w.show("still open");
    drop(last);
    w.show("gone");
    fs::remove_file("folder/link").unwrap();
    fs::remove_dir("away").unwrap();
    w.show("nobody watches the folder's folder");
}

fn folders() {
    let mut w = Watcher::new();
    fs::create_dir("short").unwrap();
    println!("watch {} {}", w.add("short", ALL), w.add(".", CHANGES));
    println!("{}", fs::read_dir("short").unwrap().count());
    w.show("list");
    fs::rename("short", "long").unwrap();
    w.show("move");
    fs::remove_dir("long").unwrap();
    w.show("remove");
    println!("only once {}", w.add("folder", CREATE | DELETE | ONCE));
    let file = File::create("folder/a").unwrap();
    fs::remove_file("folder/a").unwrap();
    w.show("once");
    drop(file);
    println!("watch {}", w.add("folder", CHANGES | NOT_REMOVED));
    let mut file = File::create("folder/b").unwrap();
    file.write_all(b"1").unwrap();
    fs::remove_file("folder/b").unwrap();
    file.write_all(b"2").unwrap();
    drop(file);
    w.show("without what was removed");
    println!("watch {}", w.add("folder", CHANGES));
    let mut file = File::create("folder/b").unwrap();
    fs::remove_file("folder/b").unwrap();
    file.write_all(b"2").unwrap();
    drop(file);
    w.show("with it");
}

/// Another program changes the files.
fn others() {
    let mut w = Watcher::new();
    let events = CREATE | CLOSE_WRITE | MODIFY | DELETE_SELF | ATTRIB;
    println!("watch {}", w.add("folder", events));
    let epoll = call(EPOLL_CREATE, [1, 0, 0, 0, 0, 0]) as usize;
    let mut event = [1u32, 7, 0];
    show!("epoll", EPOLL_CTL, epoll, 1, w.fd, at(&mut event));
    let to = at(&mut event);
    show!("nothing yet", EPOLL_WAIT, epoll, to, 1, 0);
    let mut shared = File::create("log").unwrap();
    println!("watch {}", w.add("log", events));
    let child = call(FORK, [0; 6]);
    if child == 0 {
        std::thread::sleep(std::time::Duration::from_millis(30));
        fs::write("folder/theirs", "x").unwrap();
        shared.write_all(b"line\n").unwrap();
        call(EXIT, [0; 6]);
    }
    show!("something", EPOLL_WAIT, epoll, to, 1, -1isize as usize);
    println!("events {} data {}", { event[0] }, { event[1] });
    call(WAIT4, [child as usize, 0, 0, 0, 0, 0]);
    let mut entry = [w.fd as u32, 5];
    show!("poll", POLL, at(&mut entry), 1, 0);
    println!("events {}", entry[1] >> 16);
    w.show("the child's");
    show!("nothing more", EPOLL_WAIT, epoll, to, 1, 0);
    drop(shared);
    w.show("the last one closes it");

    // Reading waits.
    let flags = call(FCNTL, [w.fd, 3, 0, 0, 0, 0]) as usize;
    show!("wait from now on", FCNTL, w.fd, 4, flags & !NONBLOCK);
    let child = call(FORK, [0; 6]);
    if child == 0 {
        std::thread::sleep(std::time::Duration::from_millis(30));
        fs::set_permissions("log", Permissions::from_mode(0o600)).unwrap();
        // It has the descriptor too.
        call(CLOSE, [w.fd, 0, 0, 0, 0, 0]);
        call(EXIT, [0; 6]);
    }
    println!("read {}", w.read(100));
    call(WAIT4, [child as usize, 0, 0, 0, 0, 0]);
}

fn main() {
    mistakes();
    contents();
    names();
    folders();
    others();
}
