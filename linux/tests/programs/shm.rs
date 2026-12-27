// SPDX-License-Identifier: MIT OR Apache-2.0

//! Files with names that are only memory: `/dev/shm`, as `shm_open` and `sem_open` of the C library use it.

mod call;

use call::call;
use std::fs::{self, DirBuilder, File, OpenOptions};
use std::io::{ErrorKind, Read, Write};
use std::os::fd::AsRawFd;
use std::os::unix::fs::{DirBuilderExt, FileExt, MetadataExt, OpenOptionsExt, symlink};
use std::os::unix::net::{UnixListener, UnixStream};
use std::path::Path;

const MMAP: usize = 9;
const FORK: usize = 57;
const EXIT: usize = 60;
const WAIT4: usize = 61;
const GETUID: usize = 102;
const PAGE: usize = 4096;
const READ_WRITE: usize = 3;
const SHARED: usize = 1;

fn show(what: &str, path: &Path) {
    match fs::symlink_metadata(path) {
        Ok(m) => println!(
            "{what}: {:?}, {} bytes, {:o}, {} links, changed {}",
            m.file_type().is_dir(),
            if m.is_dir() { 0 } else { m.len() },
            m.mode(),
            m.nlink(),
            m.mtime() > 1_600_000_000
        ),
        Err(e) => println!("{what}: {:?}", e.kind()),
    }
}

/// Two programs with the same page, found by its name.
fn share(path: &Path) {
    let file = OpenOptions::new()
        .read(true)
        .write(true)
        .create_new(true)
        .mode(0o600)
        .open(path)
        .unwrap();
    file.set_len(2 * PAGE as u64).unwrap();
    let child = call(FORK, [0; 6]);
    if child == 0 {
        let file = OpenOptions::new()
            .read(true)
            .write(true)
            .open(path)
            .unwrap();
        let page = map(&file);
        // SAFETY: the page is mapped.
        unsafe { page.write_volatile(7) };
        call(EXIT, [0; 6]);
    }
    call(WAIT4, [child as usize, 0, 0, 0, 0, 0]);
    let page = map(&file);
    // SAFETY: the page is mapped, and the other program has ended.
    println!("from the other program: {}", unsafe {
        page.read_volatile()
    });
    let mut byte = [0];
    file.read_exact_at(&mut byte, PAGE as u64).unwrap();
    println!("read: {byte:?}");
}

/// The second page of the file.
fn map(file: &File) -> *mut u8 {
    let fd = file.as_raw_fd() as usize;
    let at = call(MMAP, [0, PAGE, READ_WRITE, SHARED, fd, PAGE]);
    assert!(at > 0, "mmap: {at}");
    at as *mut u8
}

/// The folder in `/tmp` where Wine's programs find each other works as any other, although it is in memory on Toren.
fn wine() {
    let user = call(GETUID, [0; 6]);
    let folder = format!("/tmp/.wine-{user}");
    let made = DirBuilder::new().recursive(true).mode(0o700).create(&folder);
    made.unwrap();
    let own = format!("{folder}/toren-test-{}", std::process::id());
    let own = Path::new(&own);
    fs::create_dir(own).unwrap();
    let before = std::env::current_dir().unwrap();
    std::env::set_current_dir(own).unwrap();
    share(Path::new("shared"));
    show("from outside", &own.join("shared"));
    println!("up: {:?}", fs::canonicalize("..").unwrap() == Path::new(&folder));
    let above = fs::read_dir(own.join("../..")).unwrap();
    let names: Vec<_> = above.map(|entry| entry.unwrap().file_name()).collect();
    println!("listed: {}", names.iter().any(|name| name == &folder[5..]));
    fs::remove_file(own.join("shared")).unwrap();
    std::env::set_current_dir(before).unwrap();
    fs::remove_dir(own).unwrap();
    println!("gone: {:?}", fs::metadata(own).err().map(|e| e.kind()));
}

fn main() {
    wine();
    let own = format!("/dev/shm/toren-test-{}", std::process::id());
    let own = Path::new(&own);
    println!("all: {:o}", fs::metadata("/dev/shm").unwrap().mode());
    DirBuilder::new().mode(0o700).create(own).unwrap();
    show("own", own);

    share(&own.join("shared"));
    show("shared", &own.join("shared"));
    let again = OpenOptions::new()
        .write(true)
        .create_new(true)
        .open(own.join("shared"));
    println!("again: {:?}", again.map_err(|e| e.kind()).err());

    // As `sem_open` does it: a name for a finished file.
    fs::write(own.join("new"), b"finished").unwrap();
    fs::hard_link(own.join("new"), own.join("name")).unwrap();
    fs::remove_file(own.join("new")).unwrap();
    show("new", &own.join("new"));
    println!("name: {:?}", fs::read_to_string(own.join("name")));

    let mut open = OpenOptions::new()
        .read(true)
        .append(true)
        .open(own.join("name"))
        .unwrap();
    fs::remove_file(own.join("name")).unwrap();
    open.write_all(b", and gone").unwrap();
    let mut text = String::new();
    open.read_to_string(&mut text).unwrap();
    println!("{text}: {} links", open.metadata().unwrap().nlink());

    fs::create_dir_all(own.join("a/b")).unwrap();
    show("a", &own.join("a"));
    println!(
        "into itself: {:?}",
        fs::rename(own.join("a"), own.join("a/b/c")).map_err(|e| e.kind())
    );
    println!(
        "not empty: {:?}",
        fs::remove_dir(own.join("a")).map_err(|e| e.kind())
    );
    fs::rename(own.join("shared"), own.join("a/b/moved")).unwrap();
    symlink("a/b", own.join("link")).unwrap();
    show("link", &own.join("link"));
    show("moved", &own.join("link/moved"));
    println!("target: {:?}", fs::read_link(own.join("link")));

    let listener = UnixListener::bind(own.join("socket")).unwrap();
    let mut client = UnixStream::connect(own.join("socket")).unwrap();
    client.write_all(b"hi").unwrap();
    let mut buf = [0; 2];
    listener.accept().unwrap().0.read_exact(&mut buf).unwrap();
    println!("socket: {buf:?}");

    let mut names: Vec<_> = fs::read_dir(own)
        .unwrap()
        .map(|e| e.unwrap().file_name())
        .collect();
    names.sort();
    println!("{names:?}");

    // Another file system.
    fs::write("on-disk", b"x").unwrap();
    let moved = fs::rename("on-disk", own.join("on-disk"));
    println!("from the disk: {:?}", moved.map_err(|e| e.kind()));
    let linked = fs::hard_link("on-disk", own.join("on-disk"));
    println!("linked: {:?}", linked.map_err(|e| e.kind()));
    println!(
        "copied: {:?}",
        {
            let data = fs::read("on-disk").unwrap();
            fs::write(own.join("on-disk"), &data).unwrap();
            data.len()
        }
    );
    fs::remove_file("on-disk").unwrap();

    fs::remove_dir_all(own).unwrap();
    println!(
        "removed: {}",
        File::open(own).unwrap_err().kind() == ErrorKind::NotFound
    );
}
