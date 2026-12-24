// SPDX-License-Identifier: MIT OR Apache-2.0

//! Sockets that programs find by name: a path or an abstract name. Prints every answer.

// The system reads and writes what the compiler does not see.
#![allow(unused_assignments)]

#[macro_use]
mod call;

use call::call;
use std::time::Duration;

const READ: usize = 0;
const WRITE: usize = 1;
const OPEN: usize = 2;
const CLOSE: usize = 3;
const STAT: usize = 4;
const FSTAT: usize = 5;
const POLL: usize = 7;
const IOCTL: usize = 16;
const GETPID: usize = 39;
const SOCKET: usize = 41;
const CONNECT: usize = 42;
const ACCEPT: usize = 43;
const SENDTO: usize = 44;
const RECVFROM: usize = 45;
const SHUTDOWN: usize = 48;
const BIND: usize = 49;
const LISTEN: usize = 50;
const GETSOCKNAME: usize = 51;
const GETPEERNAME: usize = 52;
const GETSOCKOPT: usize = 55;
const FORK: usize = 57;
const EXIT: usize = 60;
const WAIT4: usize = 61;
const FCNTL: usize = 72;
const TRUNCATE: usize = 76;
const RENAME: usize = 82;
const LINK: usize = 86;
const UNLINK: usize = 87;
const SYMLINK: usize = 88;
const CHMOD: usize = 90;
const ACCEPT4: usize = 288;
const EPOLL_CREATE1: usize = 291;
const EPOLL_WAIT: usize = 232;
const EPOLL_CTL: usize = 233;

const NONBLOCK: usize = 0o4000;
const CLOEXEC: usize = 0o2000000;
const NOSIGNAL: usize = 0x4000;

/// `struct sockaddr_un` and its size.
struct Address([u8; 110], usize);

impl Address {
    /// The bytes go in as they are.
    fn new(name: &[u8]) -> Address {
        let mut bytes = [0; 110];
        bytes[0] = 1;
        bytes[2..2 + name.len()].copy_from_slice(name);
        Address(bytes, 2 + name.len())
    }

    fn call(&self, number: usize, fd: usize) -> isize {
        call(number, [fd, self.0.as_ptr() as usize, self.1, 0, 0, 0])
    }
}

fn bind(fd: usize, name: &[u8]) -> isize {
    Address::new(name).call(BIND, fd)
}

fn connect(fd: usize, name: &[u8]) -> isize {
    Address::new(name).call(CONNECT, fd)
}

fn socket(flags: usize) -> usize {
    let fd = call(SOCKET, [1, 1 | flags, 0, 0, 0, 0]);
    assert!(fd > 2);
    fd as usize
}

fn listen(name: &[u8], backlog: usize) -> usize {
    let fd = socket(NONBLOCK);
    assert_eq!(bind(fd, name), 0);
    assert_eq!(call(LISTEN, [fd, backlog, 0, 0, 0, 0]), 0);
    fd
}

fn accept(fd: usize) -> isize {
    call(ACCEPT, [fd, 0, 0, 0, 0, 0])
}

fn close(fd: usize) {
    assert_eq!(call(CLOSE, [fd, 0, 0, 0, 0, 0]), 0);
}

fn write(fd: usize, text: &[u8]) -> isize {
    call(
        SENDTO,
        [fd, text.as_ptr() as usize, text.len(), NOSIGNAL, 0, 0],
    )
}

fn read(fd: usize) -> String {
    let mut buf = [0u8; 64];
    match call(READ, [fd, buf.as_mut_ptr() as usize, 64, 0, 0, 0]) {
        n if n < 0 => n.to_string(),
        n => format!("{:?}", String::from_utf8_lossy(&buf[..n as usize])),
    }
}

/// What `poll` says about a descriptor.
fn state(fd: usize) -> String {
    let mut entry = [fd as u64 | 0x21C7 << 32];
    call(POLL, [entry.as_mut_ptr() as usize, 1, 0, 0, 0, 0]);
    format!("{:x}", entry[0] >> 48)
}

/// The name of this side or the other one.
fn name(number: usize, fd: usize) -> String {
    let mut name = [7u8; 128];
    let mut size = 128u32;
    let result = call(
        number,
        [
            fd,
            name.as_mut_ptr() as usize,
            &raw mut size as usize,
            0,
            0,
            0,
        ],
    );
    let text = name[..(size as usize).min(128)].escape_ascii();
    format!("{result} {size} {text}")
}

/// The number, user and group on the other side: whether each is ours.
fn peer(fd: usize) -> String {
    let mut who = [9u32; 3];
    let mut size = 12u32;
    let at = who.as_mut_ptr() as usize;
    let result = call(GETSOCKOPT, [fd, 1, 17, at, &raw mut size as usize, 0]);
    let own = call(GETPID, [0; 6]) as u32;
    if who[0] == 0 {
        return format!("{result} {who:?}");
    }
    format!("{result} {}", who[0] == own)
}

fn alone() {
    show!("another family", SOCKET, 99, 1);
    show!("no such kind", SOCKET, 1, 9);
    show!("another protocol", SOCKET, 1, 1, 7);
    show!("unknown flag", SOCKET, 1, 1 | 0x100_0000);
    let s = call(SOCKET, [1, 1 | CLOEXEC | NONBLOCK, 0, 0, 0, 0]) as usize;
    show!("closed by exec", FCNTL, s, 1);
    show!("flags", FCNTL, s, 3);
    println!(
        "{} {} {}",
        state(s),
        name(GETSOCKNAME, s),
        name(GETPEERNAME, s)
    );
    println!("{} {}", read(s), write(s, b"x"));
    let text = b"text".as_ptr() as usize;
    show!("write", WRITE, s, text, 4);
    show!("write nothing", WRITE, s, text, 0);
    show!("read nothing", READ, s, text, 0);
    show!("receive", RECVFROM, s, text, 4);
    show!("shut down", SHUTDOWN, s, 1);
    show!("listen", LISTEN, s, 1);
    show!("accept", ACCEPT, s, 0, 0);
    println!("peer {}", peer(s));
    let mut bytes = 9u32;
    show!("how much", IOCTL, s, 0x541B, &raw mut bytes as usize);
    println!("{bytes}");
    let mut stat = [0u64; 18];
    show!("fstat", FSTAT, s, stat.as_mut_ptr() as usize);
    println!("mode {:o}", stat[3] as u32);
    let to = Address::new(b"name\0");
    show!(
        "send to",
        SENDTO,
        s,
        text,
        4,
        NOSIGNAL,
        to.0.as_ptr() as usize,
        to.1
    );
    show!("bad address", BIND, s, 8, 10);
    show!("too short", BIND, s, to.0.as_ptr() as usize, 1);
    show!("too long", BIND, s, to.0.as_ptr() as usize, 111);
    show!("too short", CONNECT, s, to.0.as_ptr() as usize, 1);
    show!("too short", CONNECT, s, to.0.as_ptr() as usize, 2);
    show!("too long", CONNECT, s, to.0.as_ptr() as usize, 111);
    let mut other = Address::new(b"name\0");
    other.0[0] = 2;
    println!("family {} {}", other.call(BIND, s), other.call(CONNECT, s));
    other.0[0] = 0;
    println!("no family {}", other.call(CONNECT, s));
    println!("no folder {}", bind(s, b"nowhere/name\0"));
    println!("nobody {} {}", connect(s, b"name\0"), connect(s, b"\0name"));
    show!("not a socket", LISTEN, 1, 1);
    println!("{} {}", bind(1, b"name\0"), connect(1, b"name\0"));
    close(s);
    show!("not open", LISTEN, s, 1);
}

fn files() {
    let s = socket(0);
    println!("bind {}", bind(s, b"door\0rest"));
    println!("{}", name(GETSOCKNAME, s));
    println!("again {}", bind(s, b"other\0"));
    println!("again there {}", bind(s, b"door"));
    println!("again without a file {}", bind(s, b"\0other"));
    let mut stat = [0u64; 18];
    let door = c"door".as_ptr() as usize;
    show!("stat", STAT, door, stat.as_mut_ptr() as usize);
    println!("mode {:o}, size {}", stat[3] as u32, stat[6]);
    show!("open", OPEN, door, 0);
    show!("truncate", TRUNCATE, door, 0);
    let t = socket(0);
    println!("taken {}", bind(t, b"door"));
    println!("not listening {} {}", connect(t, b"door"), state(s));
    show!("listen", LISTEN, s, 1);
    show!("again", LISTEN, s, 5);
    println!("{}", state(s));
    println!("listening connects {}", connect(s, b"door"));
    println!("{} {}", read(s), write(s, b"x"));
    println!("peer {}", name(GETPEERNAME, s));

    println!("bind the client {}", bind(t, b"./client"));
    println!("connect {} {}", connect(t, b"door"), state(s));
    println!("again {}", connect(t, b"door"));
    println!("{} {}", name(GETSOCKNAME, t), name(GETPEERNAME, t));
    show!("listen", LISTEN, t, 1);
    println!("before accept {} {}", write(t, b"early"), state(t));
    let mut from = [7u8; 20];
    let mut size = 20u32;
    let (f, n) = (from.as_mut_ptr() as usize, &raw mut size as usize);
    show!("bad flags", ACCEPT4, s, f, n, 1);
    show!("accept", ACCEPT4, s, f, n, CLOEXEC | NONBLOCK);
    println!("{size} {}", from.escape_ascii());
    let c = t + 1;
    show!("closed by exec", FCNTL, c, 1);
    show!("flags", FCNTL, c, 3);
    println!("{} {}", name(GETSOCKNAME, c), name(GETPEERNAME, c));
    println!("{} {} {}", read(c), read(c), state(s));
    println!("peers {} {}", peer(c), peer(t));
    println!("{} {}", write(c, b"answer"), read(t));
    close(c);
    println!("{} {}", read(t), write(t, b"x"));
    close(t);

    // Any path to the file will do.
    show!("symlink", SYMLINK, door, c"window".as_ptr() as usize);
    show!("link", LINK, door, c"gate".as_ptr() as usize);
    show!("rename", RENAME, door, c"moved".as_ptr() as usize);
    for path in [&b"window"[..], b"gate", b"./moved", b"door"] {
        let t = socket(0);
        println!("{}", connect(t, path));
        close(t);
    }
    show!("chmod", CHMOD, c"moved".as_ptr() as usize, 0o444);
    std::fs::write("file", "text").unwrap();
    let t = socket(0);
    println!("not a socket {} {}", connect(t, b"file"), connect(t, b"."));
    println!("a dangling link {}", bind(t, b"window"));
    close(s);
    println!("closed {}", connect(t, b"gate"));
    println!("still there {}", bind(t, b"gate"));
    for path in [c"moved", c"gate", c"window", c"client", c"file"] {
        show!("unlink", UNLINK, path.as_ptr() as usize);
    }
    println!("free {}", bind(t, b"gate"));
    show!("unlink", UNLINK, c"gate".as_ptr() as usize);
    close(t);
}

fn queue() {
    let s = listen(b"\0queue", 1);
    println!("{}", name(GETSOCKNAME, s));
    println!("nobody yet {}", accept(s));
    let clients: Vec<_> = (0..4).map(|_| socket(NONBLOCK)).collect();
    for c in &clients {
        println!("{}", connect(*c, b"\0queue"));
    }
    println!("another name {}", connect(clients[2], b"\0queue\0"));
    let first = accept(s) as usize;
    println!("{}", connect(clients[2], b"\0queue"));
    write(clients[0], b"first");
    println!("{}", read(first));
    println!("{}", name(GETPEERNAME, first));
    // Those that wait in the queue can already send, and others wait for room.
    let blocking = socket(0);
    std::thread::scope(|scope| {
        let connects = scope.spawn(|| connect(blocking, b"\0queue"));
        std::thread::sleep(Duration::from_millis(5));
        let second = accept(s) as usize;
        println!("waited {}", connects.join().unwrap());
        close(second);
    });
    let t = socket(0);
    println!("taken {}", bind(t, b"\0queue"));
    // Somebody waits while the queue is empty.
    while let next @ 0.. = accept(s) {
        close(next as usize);
    }
    call(FCNTL, [s, 4, 0, 0, 0, 0]);
    std::thread::scope(|scope| {
        let accepts = scope.spawn(|| accept(s) as usize);
        std::thread::sleep(Duration::from_millis(5));
        println!("connect {}", connect(t, b"\0queue"));
        close(accepts.join().unwrap());
    });
    println!("{}", read(t));
    show!("shut down", SHUTDOWN, s, 2);
    // Nobody looks at the other bits: the socket is of no use any more.
    let ended = u32::from_str_radix(&state(s), 16).unwrap() & 0x10;
    println!("{} {ended}", accept(s));
    close(t);
    let t = socket(0);
    println!("{}", connect(t, b"\0queue"));
    close(s);
    println!("free {}", bind(t, b"\0queue"));
    close(t);
    clients.into_iter().chain([first, blocking]).for_each(close);
}

/// A program for each client, and two that answer them.
fn programs() {
    let s = listen(b"service", 20);
    call(FCNTL, [s, 4, 0, 0, 0, 0]);
    let fork = |work: &dyn Fn()| {
        let child = call(FORK, [0; 6]);
        if child == 0 {
            work();
            call(EXIT, [0; 6]);
        }
        child as usize
    };
    let servers = [0; 2].map(|_| {
        fork(&|| {
            loop {
                let c = accept(s) as usize;
                let text = read(c);
                write(c, format!("you said {text}").as_bytes());
                close(c);
                if text == "\"stop\"" {
                    break;
                }
            }
        })
    });
    close(s);
    let clients: Vec<_> = (0..10)
        .map(|i| {
            fork(&|| {
                let c = socket(0);
                let result = connect(c, b"service");
                write(c, format!("{i}").as_bytes());
                let expected = format!("{:?}", format!("you said \"{i}\""));
                let answer = read(c);
                if result != 0 || answer != expected || peer(c) != "0 false" {
                    println!("{i}: {result} {answer} {}", peer(c));
                }
            })
        })
        .collect();
    let wait = |child| call(WAIT4, [child, 0, 0, 0, 0, 0]);
    let ended = clients
        .iter()
        .filter(|child| wait(**child) == **child as isize);
    println!("{} clients", ended.count());
    for _ in &servers {
        let c = socket(0);
        connect(c, b"service");
        write(c, b"stop");
        println!("{}", read(c));
        close(c);
    }
    servers
        .into_iter()
        .for_each(|child| assert!(wait(child) > 0));
    let c = socket(0);
    println!("nobody any more {}", connect(c, b"service"));
    close(c);
    show!("unlink", UNLINK, c"service".as_ptr() as usize);
}

fn epoll() {
    let e = call(EPOLL_CREATE1, [0; 6]) as usize;
    let s = listen(b"\0watched", 5);
    // Only news of the listener, everything about the connection.
    let events = || {
        let mut found = [[0u32; 3]; 4];
        let n = call(EPOLL_WAIT, [e, found.as_mut_ptr() as usize, 4, 0, 0, 0]);
        let mut all: Vec<_> = found[..n as usize]
            .iter()
            .map(|[events, number, _]| format!("{number}:{events:x}"))
            .collect();
        all.sort();
        format!("{all:?}")
    };
    let add = |fd: usize, events: u32, number: u32| {
        let event = [events, number, 0];
        call(EPOLL_CTL, [e, 1, fd, event.as_ptr() as usize, 0, 0])
    };
    println!("{} {}", add(s, 1 | 1 << 31, 1), events());
    let c = socket(0);
    println!("{} {}", add(c, 5, 2), events());
    println!("{} {}", connect(c, b"\0watched"), events());
    println!("{}", events());
    let d = socket(0);
    println!("{} {}", connect(d, b"\0watched"), events());
    close(d);
    let a = accept(s) as usize;
    write(a, b"x");
    println!("{}", events());
    println!("{}", events());
    [a, c, s, e].into_iter().for_each(close);
}

fn main() {
    alone();
    files();
    queue();
    programs();
    epoll();
}
