// SPDX-License-Identifier: MIT OR Apache-2.0

//! Locks on files, between processes and within one.

#[macro_use]
mod call;

use call::call;
use std::io::{Read, Write};
use std::os::fd::AsRawFd;
use std::process::{Child, Command, Stdio};

const CLOSE: usize = 3;
const DUP: usize = 32;
const ALARM: usize = 37;
const FCNTL: usize = 72;
const FLOCK: usize = 73;

const GETLK: usize = 5;
const SETLK: usize = 6;
const SETLKW: usize = 7;
const OFD_GETLK: usize = 36;
const OFD_SETLK: usize = 37;

const READ: i16 = 0;
const WRITE: i16 = 1;
const NONE: i16 = 2;

const SHARED: usize = 1;
const EXCLUSIVE: usize = 2;
const UNLOCK: usize = 8;
const NOW: usize = 4;

#[repr(C)]
#[derive(Clone, Copy, Debug)]
struct Flock {
    kind: i16,
    whence: i16,
    start: i64,
    len: i64,
    pid: i32,
}

fn lock(fd: usize, command: usize, kind: i16, whence: i16, start: i64, len: i64) -> (isize, Flock) {
    let mut lock = Flock { kind, whence, start, len, pid: 0 };
    let result = call(FCNTL, [fd, command, &raw mut lock as usize, 0, 0, 0]);
    (result, lock)
}

/// What another process would meet: it tries each byte.
fn map(kind: &str) -> String {
    let me = std::env::args().next().unwrap();
    let out = Command::new(me).args(["map", kind]).output().unwrap();
    String::from_utf8(out.stdout).unwrap()
}

/// Another process that does this to the file, and then waits until it is told to end.
fn other(what: &str) -> Child {
    let me = std::env::args().next().unwrap();
    let mut child = Command::new(me).arg(what).stdin(Stdio::piped()).stdout(Stdio::piped()).spawn().unwrap();
    let mut ready = [0];
    child.stdout.as_mut().unwrap().read_exact(&mut ready).unwrap();
    child
}

fn end(mut child: Child) {
    drop(child.stdin.take());
    println!("the other: {}", child.wait().unwrap());
}

fn open(write: bool) -> std::fs::File {
    std::fs::File::options().read(true).write(write).open("file").unwrap()
}

fn parts() {
    let file = open(true);
    let fd = file.as_raw_fd() as usize;
    for (kind, start, len) in [
        (WRITE, 10, 10),
        (READ, 14, 2),
        (NONE, 12, 1),
        (WRITE, 20, 5),
        (READ, 0, 3),
        (READ, 3, 4),
        (WRITE, 30, -3),
        (NONE, 9, 3),
        (WRITE, 90, 0),
        (NONE, 95, 0),
        (READ, 17, 100),
        (NONE, 0, 0),
    ] {
        println!("{kind} {start} {len}: {}", lock(fd, SETLK, kind, 0, start, len).0);
        println!("  {}\n  {}", map("read"), map("write"));
    }
    call(8, [fd, 50, 0, 0, 0, 0]);
    println!("from here: {}", lock(fd, SETLK, WRITE, 1, -5, 10).0);
    println!("from the end: {}", lock(fd, SETLK, WRITE, 2, -5, 0).0);
    println!("  {}", map("write"));

    for (what, command, kind, whence, start, len) in [
        ("kind", SETLK, 3, 0, 0, 1),
        ("ask for none", GETLK, NONE, 0, 0, 1),
        ("whence", SETLK, READ, 3, 0, 1),
        ("before the start", SETLK, READ, 0, -1, 1),
        ("reaches before the start", SETLK, READ, 0, 5, -6),
        ("the start itself", SETLK, READ, 0, 5, -5),
        ("too far", SETLK, READ, 0, i64::MAX, 2),
        ("the last byte", SETLK, READ, 0, i64::MAX, 1),
        ("too far from here", SETLK, READ, 1, i64::MAX, 1),
        ("least length", SETLK, READ, 0, 5, i64::MIN),
        ("nothing in the way", GETLK, WRITE, 0, 0, 0),
    ] {
        println!("{what}: {:?}", lock(fd, command, kind, whence, start, len));
    }
    show!("a bad address", FCNTL, fd, SETLK, usize::MAX - 8);
    println!("not open: {}", lock(77, SETLK, READ, 0, 0, 0).0);
    let only = open(false);
    println!("not for writing: {}", lock(only.as_raw_fd() as usize, SETLK, WRITE, 0, 0, 0).0);
    println!("asked: {}", lock(only.as_raw_fd() as usize, GETLK, WRITE, 0, 0, 0).0);
}

fn ownership() {
    let file = open(true);
    let fd = file.as_raw_fd() as usize;
    println!("lock: {}", lock(fd, SETLK, WRITE, 0, 0, 0).0);
    let copy = call(DUP, [fd, 0, 0, 0, 0, 0]) as usize;
    println!("again: {}", lock(copy, SETLK, WRITE, 0, 5, 5).0);
    println!("with one more: {}", map("read"));
    show!("close the copy", CLOSE, copy);
    println!("which ends all: {}", map("read"));

    println!("open file: {}", lock(fd, OFD_SETLK, WRITE, 0, 10, 10).0);
    let second = open(true);
    let fd2 = second.as_raw_fd() as usize;
    println!("another: {}", lock(fd2, OFD_SETLK, READ, 0, 15, 10).0);
    println!("beside it: {}", lock(fd2, OFD_SETLK, READ, 0, 20, 10).0);
    println!("found: {:?}", lock(fd2, OFD_GETLK, READ, 0, 0, 0));
    println!("the process: {}", lock(fd, SETLK, READ, 0, 10, 1).0);
    println!("found: {:?}", lock(fd, GETLK, READ, 0, 0, 0));
    let mut named = Flock { kind: READ, whence: 0, start: 0, len: 0, pid: 5 };
    show!("with a process", FCNTL, fd, OFD_SETLK, &raw mut named as usize);
    drop(second);
    println!("{}", map("write"));
    drop(file);
    println!("{}", map("write"));
}

fn between() {
    let file = open(true);
    let fd = file.as_raw_fd() as usize;
    let child = other("part");
    let (result, found) = lock(fd, GETLK, READ, 0, 0, 0);
    println!("{result} {} {} {} {}", found.kind, found.start, found.len, found.pid as u32 == child.id());
    println!("in the way: {}", lock(fd, SETLK, READ, 0, 5, 1).0);
    // SAFETY: the handler does nothing.
    unsafe { signal(14, nothing as extern "C" fn(i32) as usize) };
    call(ALARM, [1, 0, 0, 0, 0, 0]);
    println!("interrupted: {}", lock(fd, SETLKW, READ, 0, 5, 1).0);
    end(child);
    println!("free: {}", lock(fd, SETLK, READ, 0, 5, 1).0);

    lock(fd, SETLK, NONE, 0, 0, 0);
    let child = other("short");
    println!("waited: {}", lock(fd, SETLKW, WRITE, 0, 0, 0).0);
    end(child);

    let child = other("shared");
    show!("exclusive", FLOCK, fd, EXCLUSIVE | NOW);
    show!("shared", FLOCK, fd, SHARED | NOW);
    show!("up", FLOCK, fd, EXCLUSIVE | NOW);
    end(child);
    let child = other("exclusive");
    show!("shared", FLOCK, fd, SHARED | NOW);
    end(child);
    let second = open(false);
    let fd2 = second.as_raw_fd() as usize;
    show!("exclusive without writing", FLOCK, fd2, EXCLUSIVE);
    show!("two opens", FLOCK, fd, SHARED | NOW);
    show!("unlock", FLOCK, fd2, UNLOCK);
    show!("free", FLOCK, fd, SHARED);
    show!("shared too", FLOCK, fd2, SHARED);
    show!("unlock", FLOCK, fd, UNLOCK);
    show!("alone", FLOCK, fd2, EXCLUSIVE | NOW);
    show!("bad", FLOCK, fd, 0);
    show!("bad", FLOCK, fd, SHARED | EXCLUSIVE);
    show!("not open", FLOCK, 77, SHARED);
    let folder = std::fs::File::open(".").unwrap();
    show!("a folder", FLOCK, folder.as_raw_fd() as usize, EXCLUSIVE);

    // A child has the parent's open files, and so their locks.
    drop(second);
    show!("exclusive", FLOCK, fd, EXCLUSIVE);
    // SAFETY: the descriptor stays open.
    let borrowed = unsafe { std::os::fd::BorrowedFd::borrow_raw(fd as i32) };
    let me = std::env::args().next().unwrap();
    let given = Stdio::from(borrowed.try_clone_to_owned().unwrap());
    let mut child = Command::new(me).arg("given").stdin(given).spawn().unwrap();
    child.wait().unwrap();
    show!("now free", FLOCK, open(true).as_raw_fd() as usize, EXCLUSIVE | NOW);
}

/// Several processes add to one number.
fn counting() {
    std::fs::write("number", "0").unwrap();
    let me = std::env::args().next().unwrap();
    for how in ["fcntl", "flock"] {
        let start = |_| Command::new(&me).args(["count", how]).spawn().unwrap();
        let children: Vec<Child> = (0..4).map(start).collect();
        for mut child in children {
            println!("{}", child.wait().unwrap());
        }
        println!("{}", std::fs::read_to_string("number").unwrap());
    }
}

extern "C" fn nothing(_: i32) {}

unsafe extern "C" {
    // musl's `signal` sets `SA_RESTART`, so that this would wait on; `sigaction` does not.
    fn siginterrupt(signal: i32, on: i32) -> i32;
    #[link_name = "signal"]
    fn set(signal: i32, handler: usize) -> usize;
}

unsafe fn signal(number: i32, handler: usize) {
    // SAFETY: passed on to the caller.
    unsafe {
        set(number, handler);
        siginterrupt(number, 1);
    }
}

fn main() {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let Some(what) = args.first() else {
        parts();
        ownership();
        between();
        counting();
        return;
    };
    if what == "given" {
        show!("unlock for the parent", FLOCK, 0, UNLOCK);
        return;
    }
    let file = open(true);
    let fd = file.as_raw_fd() as usize;
    match what.as_str() {
        "map" => {
            let kind = if args[1] == "read" { READ } else { WRITE };
            let free = |at| lock(fd, GETLK, kind, 0, at, 1).1.kind == NONE;
            print!("{}", (0..101).map(|at| if free(at) { '.' } else { '#' }).collect::<String>());
            return;
        }
        "count" => {
            for _ in 0..50 {
                if args[1] == "fcntl" {
                    assert_eq!(lock(fd, SETLKW, WRITE, 0, 0, 0).0, 0);
                } else {
                    assert_eq!(call(FLOCK, [fd, EXCLUSIVE, 0, 0, 0, 0]), 0);
                }
                let number: u32 = std::fs::read_to_string("number").unwrap().parse().unwrap();
                std::fs::write("number", (number + 1).to_string()).unwrap();
                call(FLOCK, [fd, UNLOCK, 0, 0, 0, 0]);
                lock(fd, SETLK, NONE, 0, 0, 0);
            }
            return;
        }
        "part" | "short" => assert_eq!(lock(fd, SETLK, WRITE, 0, 3, 7).0, 0),
        "shared" => assert_eq!(call(FLOCK, [fd, SHARED, 0, 0, 0, 0]), 0),
        _ => assert_eq!(call(FLOCK, [fd, EXCLUSIVE, 0, 0, 0, 0]), 0),
    }
    std::io::stdout().write_all(b"!").unwrap();
    std::io::stdout().flush().unwrap();
    if what == "short" {
        std::thread::sleep(std::time::Duration::from_millis(200));
        return;
    }
    std::io::stdin().read_to_end(&mut Vec::new()).unwrap();
}
