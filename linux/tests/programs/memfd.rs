// SPDX-License-Identifier: MIT OR Apache-2.0

//! Files that are only memory (`memfd_create`), as programs use them to give pictures to a window server.

#[macro_use]
mod call;

use call::call;
use std::fs::{File, OpenOptions};
use std::io::{Read, Seek, SeekFrom, Write};
use std::os::fd::{AsRawFd, FromRawFd};
use std::os::unix::fs::{FileExt, MetadataExt, PermissionsExt};

const MMAP: usize = 9;
const MPROTECT: usize = 10;
const MUNMAP: usize = 11;
const FORK: usize = 57;
const EXIT: usize = 60;
const WAIT4: usize = 61;
const FCNTL: usize = 72;
const FTRUNCATE: usize = 77;
const FALLOCATE: usize = 285;
const MEMFD_CREATE: usize = 319;

const CLOSE_ON_EXEC: usize = 1;
const ALLOW_SEALING: usize = 2;
const NO_EXECUTE: usize = 8;
const EXECUTE: usize = 16;

const GET_FLAGS: usize = 3;
const ADD_SEALS: usize = 1033;
const GET_SEALS: usize = 1034;
const SEAL: usize = 1;
const SHRINK: usize = 2;
const GROW: usize = 4;
const WRITE: usize = 8;
const FUTURE_WRITE: usize = 16;

const PAGE: usize = 4096;
const READ: usize = 1;
const READ_WRITE: usize = 3;
const SHARED: usize = 1;
const PRIVATE: usize = 2;
const ANONYMOUS: usize = 0x20;

fn create(flags: usize) -> File {
    let fd = call(MEMFD_CREATE, [c"pixels".as_ptr() as usize, flags, 0, 0, 0, 0]);
    assert!(fd >= 0, "memfd_create: {fd}");
    // SAFETY: the descriptor is new.
    unsafe { File::from_raw_fd(fd as i32) }
}

fn fd(file: &File) -> usize {
    file.as_raw_fd() as usize
}

fn seal(file: &File, seals: usize) -> isize {
    call(FCNTL, [fd(file), ADD_SEALS, seals, 0, 0, 0])
}

fn seals(file: &File) -> isize {
    call(FCNTL, [fd(file), GET_SEALS, 0, 0, 0, 0])
}

fn resize(file: &File, size: usize) -> isize {
    call(FTRUNCATE, [fd(file), size, 0, 0, 0, 0])
}

fn allocate(file: &File, mode: usize, offset: isize, len: isize) -> isize {
    let args = [fd(file), mode, offset as usize, len as usize, 0, 0];
    call(FALLOCATE, args)
}

/// Zero for success, so that addresses are not in the output.
fn map(file: &File, len: usize, access: usize, how: usize) -> Result<usize, isize> {
    match call(MMAP, [0, len, access, how, fd(file), 0]) {
        at @ 1.. => Ok(at as usize),
        e => Err(e),
    }
}

fn unmap(at: usize, len: usize) {
    assert_eq!(call(MUNMAP, [at, len, 0, 0, 0, 0]), 0);
}

fn get(at: usize) -> u8 {
    // SAFETY: the callers pass addresses in their own mappings.
    unsafe { (at as *const u8).read_volatile() }
}

fn set(at: usize, value: u8) {
    // SAFETY: as in `get`.
    unsafe { (at as *mut u8).write_volatile(value) };
}

fn error<T>(result: std::io::Result<T>) -> Option<i32> {
    result.err().and_then(|e| e.raw_os_error())
}

fn child(run: impl FnOnce() -> u8) -> i32 {
    match call(FORK, [0; 6]) {
        0 => {
            call(EXIT, [run().into(), 0, 0, 0, 0, 0]);
            unreachable!()
        }
        pid => {
            assert!(pid > 0);
            let mut status = 0i32;
            call(WAIT4, [pid as usize, &raw mut status as usize, 0, 0, 0, 0]);
            status
        }
    }
}

fn as_a_file() {
    let mut file = create(CLOSE_ON_EXEC);
    let metadata = file.metadata().unwrap();
    println!(
        "new: size {}, mode {:o}, links {}, file {}, flags {:#x}",
        metadata.len(),
        metadata.permissions().mode(),
        metadata.nlink(),
        metadata.is_file(),
        call(FCNTL, [fd(&file), GET_FLAGS, 0, 0, 0, 0]),
    );
    file.write_all(b"some text").unwrap();
    file.seek(SeekFrom::Start(5)).unwrap();
    let mut text = String::new();
    file.read_to_string(&mut text).unwrap();
    println!("{text}, at {}", file.stream_position().unwrap());
    file.write_all_at(b"far", 200_000).unwrap();
    let mut whole = vec![1; 200_010];
    let n = file.read_at(&mut whole, 0).unwrap();
    let zeros = whole[9..200_000].iter().filter(|b| **b == 0).count();
    println!("{n} bytes, {zeros} zeros");
    // Another open file, with a position of its own.
    let path = format!("/proc/self/fd/{}", file.as_raw_fd());
    let mut other = OpenOptions::new().append(true).open(path).unwrap();
    other.write_all(b"ther").unwrap();
    println!("{} bytes", file.metadata().unwrap().len());
    resize(&file, 3);
    resize(&file, 9);
    let mut text = [1; 10];
    println!("{:?} {text:?}", file.read_at(&mut text, 0).unwrap());
    file.set_permissions(PermissionsExt::from_mode(0o640))
        .unwrap();
    println!("{:o}", file.metadata().unwrap().permissions().mode());
    println!("too large: {}", resize(&file, usize::MAX));
}

fn arguments() {
    let long = [b'x'; 250];
    let name = |len: usize| {
        let mut name = long[..len].to_vec();
        name.push(0);
        let fd = call(MEMFD_CREATE, [name.as_ptr() as usize, 0, 0, 0, 0, 0]);
        fd.min(0)
    };
    println!("names: {} {} {}", name(0), name(249), name(250));
    let flags = |flags| call(MEMFD_CREATE, [c"x".as_ptr() as usize, flags, 0, 0, 0, 0]).min(0);
    println!("flags: {} {}", flags(64), flags(NO_EXECUTE | EXECUTE));
    println!("no name: {}", call(MEMFD_CREATE, [8, 0, 0, 0, 0, 0]));
}

/// Two programs with a picture that grows.
fn pixels() {
    const FIRST: usize = 250 * 250 * 4;
    const SECOND: usize = 2_000_000;
    let file = create(ALLOW_SEALING);
    println!("allocate: {}", allocate(&file, 0, 0, FIRST as isize));
    let all = map(&file, FIRST, READ_WRITE, SHARED).unwrap();
    (0..FIRST).step_by(1000).for_each(|at| set(all + at, 7));
    let status = child(|| {
        let same = (0..FIRST).step_by(1000).all(|at| get(all + at) == 7);
        set(all + FIRST - 1, 9);
        file.write_all_at(b"!", 1).unwrap();
        u8::from(same)
    });
    println!("{status:#x} {} {}", get(all + FIRST - 1), get(all + 1));
    println!("grow: {}", allocate(&file, 0, 0, SECOND as isize));
    let more = map(&file, SECOND, READ_WRITE, SHARED).unwrap();
    println!("{} {}", get(more + 1000), get(more + SECOND - 1));
    set(more + SECOND - 1, 5);
    set(all + 2000, 6);
    let mut end = [0];
    file.read_exact_at(&mut end, SECOND as u64 - 1).unwrap();
    println!("{} {end:?}", get(more + 2000));
    let copy = map(&file, SECOND, READ_WRITE, PRIVATE).unwrap();
    set(copy, 1);
    println!("{} {}", get(more), get(copy + 2000));
    unmap(all, FIRST);
    // The pages are there without the file.
    drop(file);
    println!("{}", get(more + 2000));
    unmap(more, SECOND);
    unmap(copy, SECOND);
}

/// Memory without a file that a child shares.
fn anonymous() {
    const LEN: usize = 100_000;
    let new = |access, how| {
        let at = call(MMAP, [0, LEN, access, how | ANONYMOUS, usize::MAX, 0]);
        assert!(at > 0, "mmap: {at}");
        at as usize
    };
    let (shared, private) = (new(READ_WRITE, SHARED), new(READ_WRITE, PRIVATE));
    let later = new(0, SHARED);
    set(shared, 1);
    let status = child(|| {
        assert_eq!(call(MPROTECT, [later, LEN, READ_WRITE, 0, 0, 0]), 0);
        set(shared + LEN, get(shared) + 1);
        set(private, 3);
        set(later, 4);
        // And its own child.
        (child(|| get(shared + LEN)) >> 8) as u8
    });
    println!("{status:#x} {} {}", get(shared + LEN), get(private));
    assert_eq!(call(MPROTECT, [later, LEN, READ, 0, 0, 0]), 0);
    println!("{}", get(later));
    for at in [shared, private, later] {
        unmap(at, LEN);
    }
}

fn sealing() {
    let file = create(0);
    println!("without: {} {}", seals(&file), seal(&file, GROW));
    println!("mapped: {}", map(&file, PAGE, READ_WRITE, SHARED).is_ok());
    println!("not one: {} {}", seals(&File::open("/dev/null").unwrap()), {
        let (_, pipe) = std::io::pipe().unwrap();
        call(FCNTL, [pipe.as_raw_fd() as usize, GET_SEALS, 0, 0, 0, 0])
    });

    let file = create(ALLOW_SEALING);
    file.write_all_at(b"keys", 0).unwrap();
    println!("unknown: {} {}", seals(&file), seal(&file, 1 << 10));
    println!("grow: {} {}", seal(&file, GROW), seals(&file));
    println!(
        "{:?} {:?} {} {}",
        error(file.write_all_at(b"xy", 3)),
        error(file.write_all_at(b"s", 3)),
        resize(&file, 5),
        allocate(&file, 0, 0, 5),
    );
    println!("shrink: {} {}", seal(&file, SHRINK), seals(&file));
    println!("{} {}", resize(&file, 3), resize(&file, 4));
    let at = map(&file, PAGE, READ_WRITE, SHARED).unwrap();
    println!("write, mapped: {}", seal(&file, WRITE));
    unmap(at, PAGE);
    println!("write: {} {}", seal(&file, WRITE), seals(&file));
    println!("{:?}", error(file.write_all_at(b"x", 0)));
    println!("{:?}", map(&file, PAGE, READ_WRITE, SHARED));
    let path = format!("/proc/self/fd/{}", file.as_raw_fd());
    let reader = File::open(path).unwrap();
    let at = map(&reader, PAGE, READ, SHARED).unwrap();
    println!("read: {}", get(at));
    println!("{}", call(MPROTECT, [at, PAGE, READ_WRITE, 0, 0, 0]));
    println!("reader: {} {}", seal(&reader, SEAL), seals(&reader));
    println!("last: {} {}", seal(&file, SEAL), seals(&file));
    println!("after: {} {}", seal(&file, SEAL), seal(&file, WRITE));

    let file = create(ALLOW_SEALING);
    resize(&file, PAGE);
    let at = map(&file, PAGE, READ_WRITE, SHARED).unwrap();
    println!("future: {} {}", seal(&file, FUTURE_WRITE), seals(&file));
    set(at, 3);
    let mut byte = [0];
    file.read_exact_at(&mut byte, 0).unwrap();
    println!("{byte:?} {:?}", error(file.write_all_at(b"x", 0)));
    println!("{:?}", map(&file, PAGE, READ_WRITE, SHARED));
    println!("{:#x}", child(|| get(at)));

    let file = create(NO_EXECUTE);
    let mode = |mode| error(file.set_permissions(PermissionsExt::from_mode(mode)));
    println!("no execute: {} {:?} {:?}", seals(&file), mode(0o600), mode(0o700));
    println!("{:o}", file.metadata().unwrap().permissions().mode());
}

fn allocating() {
    let file = File::create_new("allocated").unwrap();
    println!("{} {}", allocate(&file, 0, 1000, 500), file.metadata().unwrap().len());
    println!("{} {}", allocate(&file, 0, 0, 5), file.metadata().unwrap().len());
    println!("{} {}", allocate(&file, 0, 0, 0), allocate(&file, 0, -1, 5));
    println!("{}", allocate(&file, 0, isize::MAX, 5));
    let reader = File::open("allocated").unwrap();
    println!("{} {}", allocate(&reader, 0, 0, 5), allocate(&reader, 0, 0, 0));
    println!("{}", allocate(&reader, 1 << 20, 0, 5));
    let (input, pipe) = std::io::pipe().unwrap();
    let pipe = File::from(std::os::fd::OwnedFd::from(pipe));
    println!("{}", allocate(&pipe, 0, 0, 5));
    drop(input);
    let null = File::create("/dev/null").unwrap();
    println!("{}", allocate(&null, 0, 0, 5));
    println!("{}", call(FALLOCATE, [99, 0, 0, 5, 0, 0]));
    std::fs::remove_file("allocated").unwrap();
}

fn main() {
    as_a_file();
    arguments();
    pixels();
    anonymous();
    sealing();
    allocating();
}
