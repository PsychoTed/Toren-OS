// SPDX-License-Identifier: MIT OR Apache-2.0

//! Pairs of sockets, `eventfd`, and waiting for many descriptors with `select` and `epoll`. Prints every
//! answer.

// The system reads and writes what the compiler does not see.
#![allow(unused_assignments, unused_braces)]

#[macro_use]
mod call;

use call::call;
use std::sync::atomic::{AtomicBool, Ordering::SeqCst};
use std::time::{Duration, Instant};

const READ: usize = 0;
const WRITE: usize = 1;
const CLOSE: usize = 3;
const FSTAT: usize = 5;
const POLL: usize = 7;
const LSEEK: usize = 8;
const SIGPROCMASK: usize = 14;
const IOCTL: usize = 16;
const PREAD: usize = 17;
const READV: usize = 19;
const SELECT: usize = 23;
const PIPE: usize = 22;
const DUP: usize = 32;
const GETPID: usize = 39;
const CONNECT: usize = 42;
const ACCEPT: usize = 43;
const SENDTO: usize = 44;
const RECVFROM: usize = 45;
const SENDMSG: usize = 46;
const RECVMSG: usize = 47;
const SHUTDOWN: usize = 48;
const GETSOCKNAME: usize = 51;
const GETPEERNAME: usize = 52;
const SOCKETPAIR: usize = 53;
const SETSOCKOPT: usize = 54;
const GETSOCKOPT: usize = 55;
const FORK: usize = 57;
const EXIT: usize = 60;
const WAIT4: usize = 61;
const FCNTL: usize = 72;
const EPOLL_CREATE: usize = 213;
const EPOLL_WAIT: usize = 232;
const EPOLL_CTL: usize = 233;
const PSELECT: usize = 270;
const EPOLL_PWAIT: usize = 281;
const EVENTFD: usize = 284;
const EVENTFD2: usize = 290;
const EPOLL_CREATE1: usize = 291;
const EPOLL_PWAIT2: usize = 441;

const NONBLOCK: usize = 0o4000;
const CLOEXEC: usize = 0o2000000;
const DONTWAIT: usize = 0x40;
const NOSIGNAL: usize = 0x4000;
const WAITALL: usize = 0x100;
const PEEK: usize = 2;
const SHORT: [u64; 2] = [0, 1_000_000];

fn pair(flags: usize) -> [usize; 2] {
    let mut fds = [0u32; 2];
    assert_eq!(call(SOCKETPAIR, [1, 1 | flags, 0, fds.as_mut_ptr() as usize, 0, 0]), 0);
    fds.map(|fd| fd as usize)
}

fn close(fd: usize) {
    assert_eq!(call(CLOSE, [fd, 0, 0, 0, 0, 0]), 0);
}

fn write(fd: usize, text: &[u8]) -> isize {
    call(WRITE, [fd, text.as_ptr() as usize, text.len(), 0, 0, 0])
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

fn sockets() {
    let mut fds = [0u32; 2];
    let at = fds.as_mut_ptr() as usize;
    show!("another family", SOCKETPAIR, 99, 1, 0, at);
    show!("another protocol", SOCKETPAIR, 1, 1, 5, at);
    show!("no such kind", SOCKETPAIR, 1, 9, 0, at);
    show!("bad address", SOCKETPAIR, 1, 1, 0, 8);
    show!("pair", SOCKETPAIR, 1, 1 | CLOEXEC, 1, at);
    println!("{fds:?}");
    let [a, b] = fds.map(|fd| fd as usize);
    show!("closed by exec", FCNTL, a, 1);
    show!("flags", FCNTL, a, 3);
    let mut buf = [0u8; 64];
    let buffer = buf.as_mut_ptr() as usize;
    let text = b"hello socket".as_ptr() as usize;

    show!("write", WRITE, a, text, 12);
    let mut bytes = 0u32;
    show!("how much", IOCTL, b, 0x541B, &raw mut bytes as usize);
    println!("{bytes}, {} {}", state(a), state(b));
    show!("look", RECVFROM, b, buffer, 5, PEEK);
    show!("receive", RECVFROM, b, buffer, 5);
    println!("{:?}, {:?}", std::str::from_utf8(&buf[..5]), read(b));
    show!("nothing there", RECVFROM, b, buffer, 5, DONTWAIT);
    show!("nothing to see", RECVFROM, b, buffer, 5, DONTWAIT | PEEK);
    show!("the other way", SENDTO, b, text, 5, NOSIGNAL);
    let mut name = [7u8; 16];
    let mut size = 16u32;
    let (n, s) = (name.as_mut_ptr() as usize, &raw mut size as usize);
    show!("from whom", RECVFROM, a, buffer, 64, 0, n, s);
    println!("{size}, {:?}", &name[..4]);
    size = 16;
    show!("own name", GETSOCKNAME, a, n, s);
    println!("{size}, {:?}", &name[..4]);
    size = 1;
    show!("other name", GETPEERNAME, a, n, s);
    println!("{size}");
    size = u32::MAX;
    show!("bad size", GETSOCKNAME, a, n, s);
    show!("to an address", SENDTO, a, text, 5, 0, n, 2);
    show!("connect again", CONNECT, 1000, n, 2);
    show!("accept", ACCEPT, a, 0, 0);

    for (what, option) in [("type", 3), ("error", 4), ("domain", 39), ("protocol", 38), ("listens", 30)] {
        let mut value = [9u32; 3];
        size = 12;
        let result = call(GETSOCKOPT, [a, 1, option, value.as_mut_ptr() as usize, s, 0]);
        println!("{what}: {result}, {size}, {}", value[0]);
    }
    let mut who = [0u32; 3];
    size = 12;
    show!("who is it", GETSOCKOPT, a, 1, 17, who.as_mut_ptr() as usize, s);
    println!("{}, {size}", who[0] as isize == call(GETPID, [0; 6]));
    show!("no such option", GETSOCKOPT, a, 1, 999, buffer, s);
    let one = 1u32;
    show!("an option", SETSOCKOPT, a, 1, 7, &raw const one as usize, 4);
    show!("too short", SETSOCKOPT, a, 1, 7, &raw const one as usize, 2);
    show!("no such option", SETSOCKOPT, a, 1, 999, &raw const one as usize, 4);
    show!("another level", SETSOCKOPT, a, 6, 1, &raw const one as usize, 4);

    let mut out = [[text, 5], [text + 5, 7]];
    let mut message = [0usize, 0, out.as_mut_ptr() as usize, 2, 0, 0, 0];
    show!("send parts", SENDMSG, a, message.as_ptr() as usize, 0);
    out = [[buffer, 3], [buffer + 32, 32]];
    message[6] = 77;
    show!("receive parts", RECVMSG, b, message.as_mut_ptr() as usize, 0);
    println!("{:?} {:?}, {:?}", &buf[..3], &buf[32..41], &message[4..]);
    show!("seek", LSEEK, a, 0, 0);
    let mut stat = [0u64; 18];
    show!("fstat", FSTAT, a, stat.as_mut_ptr() as usize);
    println!("mode {:o}", stat[3] as u32);
    show!("not a socket", SHUTDOWN, 1, 0);
    show!("not a socket", SENDTO, 1, text, 1);
    show!("not open", SHUTDOWN, 99, 0);

    show!("bad way", SHUTDOWN, a, 3);
    write(a, b"last");
    show!("no more from here", SHUTDOWN, a, 1);
    println!("{} {}", state(a), state(b));
    println!("{} {} {}", read(b), read(b), state(b));
    show!("closed for writing", SENDTO, a, text, 1, NOSIGNAL);
    println!("{} {}", write(b, b"back"), read(a));
    show!("no more at all", SHUTDOWN, b, 1);
    println!("{} {} {}", state(a), state(b), read(a));
    close(a);
    println!("{}", state(b));
    close(b);

    let [a, b] = pair(NONBLOCK);
    println!("empty {}", read(a));
    write(a, b"kept");
    close(a);
    println!("{}, {} {}", state(b), read(b), read(b));
    show!("nobody there", SENDTO, b, text, 1, NOSIGNAL);
    close(b);

    // Everything that was asked for, in parts that come later.
    let [a, b] = pair(0);
    std::thread::scope(|scope| {
        scope.spawn(|| {
            for part in b"0123456789".chunks(3) {
                write(a, part);
                std::thread::sleep(Duration::from_millis(2));
            }
        });
        show!("wait for all", RECVFROM, b, buffer, 10, WAITALL);
        println!("{:?}", std::str::from_utf8(&buf[..10]));
    });
    // Across `fork`, and closing in one program does not end the other one's side.
    let child = call(FORK, [0; 6]);
    if child == 0 {
        close(a);
        let text = read(b);
        let ok = text == "\"to the child\"";
        write(b, if ok { b"good" } else { b"bad" });
        call(SHUTDOWN, [b, 1, 0, 0, 0, 0]);
        call(EXIT, [0; 6]);
    }
    write(a, b"to the child");
    println!("{} {}", read(a), read(a));
    call(WAIT4, [child as usize, 0, 0, 0, 0, 0]);
    // Also for us, since we have the same socket.
    show!("the child has ended this", SENDTO, b, text, 1, NOSIGNAL);
    close(a);
    close(b);
}

fn counters() {
    let mut value = 0u64;
    let at = &raw mut value as usize;
    show!("unknown flags", EVENTFD2, 0, 2);
    let e = call(EVENTFD2, [3, NONBLOCK | CLOEXEC, 0, 0, 0, 0]) as usize;
    println!("{}", state(e));
    show!("too little room", READ, e, at, 7);
    show!("read", READ, e, at, 100);
    println!("{value}, {}", state(e));
    show!("nothing", READ, e, at, 8);
    let mut add = |n: u64| {
        value = n;
        call(WRITE, [e, &raw const value as usize, 8, 0, 0, 0])
    };
    println!("{} {} {} {}", add(5), add(0), add(u64::MAX), add(u64::MAX - 6));
    println!("full: {} {}", add(1), state(e));
    show!("too short", WRITE, e, at, 4);
    show!("read", READ, e, at, 8);
    println!("{value:x}");
    show!("seek", LSEEK, e, 0, 0);
    show!("at a position", PREAD, e, at, 8, 0);
    let mut stat = [0u64; 18];
    show!("fstat", FSTAT, e, stat.as_mut_ptr() as usize);
    println!("mode {:o}", stat[3] as u32);
    close(e);
    let e = call(EVENTFD2, [2, 1 | NONBLOCK, 0, 0, 0, 0]) as usize;
    for _ in 0..3 {
        show!("one by one", READ, e, at, 8);
        println!("{value}");
    }
    close(e);
    let e = call(EVENTFD, [0; 6]) as usize;
    std::thread::scope(|scope| {
        let reader = scope.spawn(|| {
            let mut value = 0u64;
            let n = call(READ, [e, &raw mut value as usize, 8, 0, 0, 0]);
            (n, value)
        });
        std::thread::sleep(Duration::from_millis(5));
        let value = 9u64;
        call(WRITE, [e, &raw const value as usize, 8, 0, 0, 0]);
        println!("woken {:?}", reader.join().unwrap());
    });
    close(e);
}

fn select() {
    let [a, b] = pair(0);
    let [c, d] = pair(0);
    let set = |fds: &[usize]| fds.iter().fold([0u64; 2], |s, fd| [s[0] | 1 << fd, 0]);
    let mut input = set(&[a, c]);
    let mut output = set(&[a]);
    let (i, o) = (input.as_mut_ptr() as usize, output.as_mut_ptr() as usize);
    show!("output only", SELECT, d + 1, i, o, 0, 0);
    println!("{} {}", input == [0; 2], output == set(&[a]));
    input = set(&[a, c]);
    let mut time = [0u64, 2000];
    let t = time.as_mut_ptr() as usize;
    show!("too long", SELECT, d + 1, i, 0, 0, t);
    println!("{input:?} {time:?}");
    write(b, b"x");
    input = set(&[a, c]);
    time = [5, 0];
    show!("one", SELECT, d + 1, i, 0, i, t);
    println!("time left {}", time[0] == 4 && time[1] < 1_000_000);
    input = set(&[a, c]);
    show!("one", SELECT, d + 1, i, 0, 0, t);
    println!("{}", input == set(&[a]));
    time = [0, 1000];
    show!("number too low", SELECT, a, i, 0, 0, t);
    show!("negative", SELECT, usize::MAX, i, 0, 0, t);
    input = set(&[60]);
    show!("not open", SELECT, 61, i, 0, 0, t);
    time = [u64::MAX, 0];
    show!("bad time", SELECT, 0, 0, 0, 0, t);
    show!("bad set", SELECT, 5, 8, 0, 0, 0);
    let mut time = SHORT;
    let t = time.as_mut_ptr() as usize;
    show!("no descriptors", PSELECT, 0, 0, 0, 0, t);
    println!("{time:?}");
    time = [0, 1_000_000_000];
    show!("bad time", PSELECT, 0, 0, 0, 0, t);
    close(b);
    input = set(&[a]);
    output = set(&[a]);
    show!("ended", SELECT, d + 1, i, o, 0, 0);
    [a, c, d].into_iter().for_each(close);
}

/// `struct epoll_event`.
#[repr(C, packed)]
#[derive(Clone, Copy, Default)]
struct Event {
    events: u32,
    data: u64,
}

fn control(e: usize, operation: usize, fd: usize, events: u32) -> isize {
    let event = Event { events, data: fd as u64 };
    call(EPOLL_CTL, [e, operation, fd, &raw const event as usize, 0, 0])
}

const ADD: usize = 1;
const DELETE: usize = 2;
const MODIFY: usize = 3;
const IN: u32 = 1;
const OUT: u32 = 4;
const RDHUP: u32 = 0x2000;
const ONESHOT: u32 = 1 << 30;
const EDGE: u32 = 1 << 31;

/// What is ready now, by name.
fn events(e: usize, names: &[(usize, &str)]) -> String {
    let mut found = [Event::default(); 8];
    let n = call(EPOLL_WAIT, [e, found.as_mut_ptr() as usize, 8, 0, 0, 0]);
    let mut all: Vec<String> = found[..n.max(0) as usize]
        .iter()
        .map(|event| {
            let (fd, events) = (event.data as usize, event.events);
            let name = names.iter().find(|(own, _)| *own == fd).unwrap().1;
            format!("{name}:{events:x}")
        })
        .collect();
    all.sort();
    format!("{n} {all:?}")
}

fn epoll() {
    show!("no size", EPOLL_CREATE, 0);
    show!("unknown flags", EPOLL_CREATE1, 1);
    let e = call(EPOLL_CREATE1, [CLOEXEC, 0, 0, 0, 0, 0]) as usize;
    let [a, b] = pair(0);
    let names = &[(a, "a"), (b, "b")];
    println!("add {}, again {}", control(e, ADD, a, IN), control(e, ADD, a, IN));
    println!("not there {} {}", control(e, MODIFY, b, IN), control(e, DELETE, b, IN));
    println!("itself {}, not one {}", control(e, ADD, e, IN), control(a, ADD, b, IN));
    println!("not open {} {}", control(e, ADD, 99, IN), control(99, ADD, a, IN));
    println!("unknown {}", control(e, 7, a, IN));
    let file = std::fs::File::create("file").unwrap();
    println!("a file {}", control(e, ADD, std::os::fd::AsRawFd::as_raw_fd(&file) as usize, IN));
    std::fs::remove_file("file").unwrap();
    show!("no event", EPOLL_CTL, e, ADD, b, 8);
    let mut one = Event::default();
    let at = &raw mut one as usize;
    show!("read", READ, e, at, 8);
    show!("write", WRITE, e, at, 8);
    show!("seek", LSEEK, e, 0, 0);
    show!("at a position", PREAD, e, at, 8, 0);
    show!("no room", EPOLL_WAIT, e, at, 0, 0);
    show!("not one", EPOLL_WAIT, a, at, 1, 0);
    show!("nothing yet", EPOLL_WAIT, e, at, 1, 2);
    show!("nothing yet", EPOLL_PWAIT2, e, at, 1, SHORT.as_ptr() as usize);
    println!("ready {}", state(e));

    write(b, b"xy");
    println!("ready {}", state(e));
    show!("bad place", EPOLL_WAIT, e, 8, 1, 0);
    println!("{} {}", events(e, names), events(e, names));
    println!("change {}: {}", control(e, MODIFY, a, IN | OUT | RDHUP), events(e, names));
    println!("add {}: {}", control(e, ADD, b, IN | OUT), events(e, names));
    // One at a time, they take turns.
    let mut turns: Vec<_> = (0..2)
        .map(|_| {
            call(EPOLL_WAIT, [e, at, 1, 0, 0, 0]);
            { one.data as usize }
        })
        .collect();
    turns.sort_unstable();
    println!("both had a turn {}", turns == [a, b]);
    println!("delete {}: {}", control(e, DELETE, b, 0), events(e, names));

    println!("once");
    println!("{}: {}", control(e, MODIFY, a, IN | ONESHOT), events(e, names));
    println!("{} {}", events(e, names), state(e));
    println!("{}: {}", control(e, MODIFY, a, IN | ONESHOT), events(e, names));

    println!("only news");
    println!("{}: {}", control(e, MODIFY, a, IN | EDGE), events(e, names));
    println!("{}", events(e, names));
    write(b, b"z");
    println!("{} {}", events(e, names), events(e, names));
    println!("{} {}", read(a), events(e, names));
    write(b, b"!");
    println!("{} {}", events(e, names), events(e, names));

    write(b, b"input");
    println!("{}", events(e, names));
    write(a, b"output");
    println!("{} {}", read(b), events(e, names));
    println!("{}: {}", control(e, MODIFY, a, OUT | EDGE), events(e, names));
    write(b, b"more input");
    println!("{}", events(e, names));
    write(a, b"output");
    println!("{} {}", read(b), events(e, names));
    write(b, b"!");

    println!("the end");
    control(e, MODIFY, a, IN | RDHUP);
    read(a);
    call(SHUTDOWN, [b, 1, 0, 0, 0, 0]);
    println!("{}", events(e, names));
    control(e, MODIFY, a, 0);
    println!("{}", events(e, names));
    close(b);
    println!("{}", events(e, names));

    // Watched as long as anybody has the open file.
    let copy = call(DUP, [a, 0, 0, 0, 0, 0]) as usize;
    close(a);
    println!("{}, delete {}", events(e, names), control(e, DELETE, a, 0));
    close(copy);
    println!("{}", events(e, names));
    let [a, b] = pair(0);
    println!("the same number again {}", control(e, ADD, a, IN));
    let names = &[(a, "a"), (b, "b")];

    // Waiting threads notice what is added, and what becomes ready.
    let waiting = AtomicBool::new(false);
    std::thread::scope(|scope| {
        let waiter = scope.spawn(|| {
            let mut found = Event::default();
            waiting.store(true, SeqCst);
            let n = call(EPOLL_WAIT, [e, &raw mut found as usize, 1, usize::MAX, 0, 0]);
            (n, { found.events }, found.data as usize == b)
        });
        while !waiting.load(SeqCst) {
            std::thread::yield_now();
        }
        std::thread::sleep(Duration::from_millis(5));
        control(e, ADD, b, OUT);
        println!("{:?}", waiter.join().unwrap());
        control(e, DELETE, b, 0);
        let waiter = scope.spawn(|| {
            let mut found = Event::default();
            let n = call(EPOLL_WAIT, [e, &raw mut found as usize, 1, 10_000, 0, 0]);
            (n, { found.events }, found.data as usize == a)
        });
        std::thread::sleep(Duration::from_millis(5));
        write(b, b"now");
        println!("{:?}", waiter.join().unwrap());
    });
    println!("{}", events(e, names));

    // Pipes and counters.
    let mut fds = [0u32; 2];
    call(PIPE, [fds.as_mut_ptr() as usize, 0, 0, 0, 0, 0]);
    let [r, w] = fds.map(|fd| fd as usize);
    let c = call(EVENTFD2, [0; 6]) as usize;
    let names = &[(r, "r"), (w, "w"), (c, "c"), (a, "a")];
    control(e, DELETE, a, 0);
    for fd in [r, w, c] {
        control(e, ADD, fd, IN | OUT);
    }
    println!("{}", events(e, names));
    write(w, b"x");
    write(c, &1u64.to_ne_bytes());
    println!("{}", events(e, names));
    control(e, DELETE, w, 0);
    close(w);
    println!("{} {} {}", events(e, names), read(r), events(e, names));
    close(r);
    control(e, MODIFY, c, IN | EDGE);
    println!("{} {}", events(e, names), events(e, names));
    write(c, &1u64.to_ne_bytes());
    println!("{} {}", events(e, names), events(e, names));
    [c, a, b].into_iter().for_each(close);

    // A signal ends a wait only when the mask lets it.
    let set = 1u64 << 13;
    call(SIGPROCMASK, [0, &raw const set as usize, 0, 8, 0, 0]);
    let begin = Instant::now();
    show!("a mask", EPOLL_PWAIT, e, at, 1, 20, &raw const set as usize, 8);
    println!("waited {}", begin.elapsed() >= Duration::from_millis(19));
    show!("a bad mask", EPOLL_PWAIT, e, at, 1, 0, &raw const set as usize, 4);
    close(e);
}

/// One inside another, as Electron waits for what Node waits for.
fn nested() {
    let new = || call(EPOLL_CREATE1, [0; 6]) as usize;
    let count = |fd| write(fd, &1u64.to_ne_bytes());
    let [outer, inner] = [new(), new()];
    let c = call(EVENTFD2, [0; 6]) as usize;
    let names = &[(outer, "outer"), (inner, "inner"), (c, "c")];
    println!("inside {}", control(outer, ADD, inner, IN));
    println!("again {}", control(outer, ADD, inner, IN));
    println!("a ring {}", control(inner, ADD, outer, IN));
    println!("exclusive {}", control(inner, ADD, new(), IN | 1 << 28));
    println!("{} {}", events(outer, names), events(inner, names));
    println!("add {}: {}", control(inner, ADD, c, IN), events(outer, names));
    count(c);
    println!("{} {}", events(outer, names), events(outer, names));
    println!("{} {}", events(inner, names), state(outer));
    println!("{} {}", read(c).len() > 2, events(outer, names));
    println!("other events {}", control(inner, MODIFY, c, OUT));
    println!("{}", events(outer, names));
    println!("less {}: {}", control(inner, DELETE, c, 0), events(outer, names));

    println!("only news");
    control(outer, MODIFY, inner, IN | EDGE);
    control(inner, ADD, c, IN);
    count(c);
    println!("{} {}", events(outer, names), events(outer, names));
    read(c);
    println!("{}", events(outer, names));
    count(c);
    println!("{} {}", events(outer, names), events(outer, names));
    read(c);
    control(outer, MODIFY, inner, IN);

    // Others change what is inside while a thread waits, in each way to wait.
    for way in 0..3 {
        control(inner, DELETE, c, 0);
        std::thread::scope(|scope| {
            let waiter = scope.spawn(|| match way {
                0 => {
                    let mut found = Event::default();
                    let n = call(EPOLL_WAIT, [outer, &raw mut found as usize, 1, 10_000, 0, 0]);
                    (n, found.data as usize == inner)
                }
                1 => {
                    let mut fds = [outer as u64 | 1 << 32];
                    let n = call(POLL, [fds.as_mut_ptr() as usize, 1, 10_000, 0, 0, 0]);
                    (n, fds[0] >> 48 == 1)
                }
                _ => {
                    let mut bits = [0u64; 16];
                    bits[outer / 64] |= 1 << (outer % 64);
                    let at = bits.as_mut_ptr() as usize;
                    let time = [10usize, 0];
                    let n = call(SELECT, [outer + 1, at, 0, 0, time.as_ptr() as usize, 0]);
                    (n, bits[outer / 64] != 0)
                }
            });
            std::thread::sleep(Duration::from_millis(5));
            control(inner, ADD, c, IN);
            std::thread::sleep(Duration::from_millis(5));
            count(c);
            println!("{:?}", waiter.join().unwrap());
        });
        read(c);
    }

    // How many in a row.
    let row: Vec<_> = (0..8).map(|_| new()).collect();
    for two in row.windows(2) {
        print!("{} ", control(two[0], ADD, two[1], IN));
    }
    println!();
    let row: Vec<_> = (0..8).map(|_| new()).collect();
    for two in row.windows(2).rev() {
        print!("{} ", control(two[0], ADD, two[1], IN));
    }
    println!();
    close(inner);
    println!("gone {}", events(outer, names));
    [outer, c].into_iter().for_each(close);
}

fn many() {
    // A ring: every byte goes through all sockets, which are watched in one place.
    let e = call(EPOLL_CREATE1, [0; 6]) as usize;
    let pairs: Vec<_> = (0..20).map(|_| pair(NONBLOCK)).collect();
    for (i, [from, _]) in pairs.iter().enumerate() {
        let event = Event { events: IN | OUT | EDGE, data: i as u64 };
        assert_eq!(call(EPOLL_CTL, [e, ADD, *from, &raw const event as usize, 0, 0]), 0);
    }
    write(pairs[0][1], b"ring");
    let mut steps = 0;
    while steps < 100 {
        let mut found = [Event::default(); 7];
        let n = call(EPOLL_WAIT, [e, found.as_mut_ptr() as usize, 7, usize::MAX, 0, 0]);
        for event in &found[..n as usize] {
            let i = event.data as usize;
            if read(pairs[i][0]) == "\"ring\"" {
                write(pairs[(i + 1) % 20][1], b"ring");
                steps += 1;
            }
        }
    }
    println!("around {steps}");
    pairs.into_iter().flatten().for_each(close);
    close(e);
    let mut vectors = [[8usize, 1]; 1];
    show!("reading from nowhere", READV, 99, vectors.as_mut_ptr() as usize, 1);
}

fn main() {
    sockets();
    counters();
    select();
    epoll();
    nested();
    many();
}
