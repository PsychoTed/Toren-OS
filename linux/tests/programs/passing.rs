// SPDX-License-Identifier: MIT OR Apache-2.0

//! Open files that go from one program to another through a socket (`SCM_RIGHTS`). Prints every answer.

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
const FSTAT: usize = 5;
const LSEEK: usize = 8;
const PIPE: usize = 22;
const DUP: usize = 32;
const GETPID: usize = 39;
const SHUTDOWN: usize = 48;
const SETSOCKOPT: usize = 54;
const GETSOCKOPT: usize = 55;
const SENDMSG: usize = 46;
const RECVMSG: usize = 47;
const SOCKETPAIR: usize = 53;
const FORK: usize = 57;
const EXIT: usize = 60;
const WAIT4: usize = 61;
const FCNTL: usize = 72;
const GETDENTS: usize = 217;
const OPENAT: usize = 257;
const GETUID: usize = 102;
const EVENTFD2: usize = 290;
const PRLIMIT: usize = 302;

const DONTWAIT: usize = 0x40;
const NOSIGNAL: usize = 0x4000;
const CMSG_CLOEXEC: usize = 0x4000_0000;

fn two(number: usize) -> [usize; 2] {
    let mut fds = [0u32; 2];
    let at = fds.as_mut_ptr() as usize;
    let args = if number == PIPE {
        [at, 0, 0, 0, 0, 0]
    } else {
        [1, 1, 0, at, 0, 0]
    };
    assert_eq!(call(number, args), 0);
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

/// One control message.
fn control(level: u32, kind: u32, numbers: &[usize]) -> Vec<u8> {
    let mut bytes = (16 + 4 * numbers.len() as u64).to_ne_bytes().to_vec();
    bytes.extend(level.to_ne_bytes());
    bytes.extend(kind.to_ne_bytes());
    numbers
        .iter()
        .for_each(|fd| bytes.extend((*fd as u32).to_ne_bytes()));
    bytes.resize(bytes.len().next_multiple_of(8), 0);
    bytes
}

fn send_control(socket: usize, text: &[u8], control: &[u8]) -> isize {
    let vector = [text.as_ptr() as usize, text.len()];
    let vectors = vector.as_ptr() as usize;
    let message = [
        0,
        0,
        vectors,
        1,
        control.as_ptr() as usize,
        control.len(),
        0,
    ];
    let at = message.as_ptr() as usize;
    call(SENDMSG, [socket, at, NOSIGNAL | DONTWAIT, 0, 0, 0])
}

fn send(socket: usize, text: &[u8], fds: &[usize]) -> isize {
    send_control(socket, text, &control(1, 1, fds))
}

/// Receive with this much room for control data. Prints everything but the numbers, which are returned.
fn receive(socket: usize, len: usize, room: usize, flags: usize) -> Vec<usize> {
    let mut buf = [0u8; 64];
    let mut control = [0u32; 64];
    let vector = [buf.as_mut_ptr() as usize, len];
    let place = if room == 0 {
        0
    } else {
        control.as_mut_ptr() as usize
    };
    let mut message = [0, 0, vector.as_ptr() as usize, 1, place, room, 0xFFFF];
    let at = message.as_mut_ptr() as usize;
    let n = call(RECVMSG, [socket, at, flags, 0, 0, 0]);
    if n < 0 {
        println!("received {n}");
        return Vec::new();
    }
    let text = String::from_utf8_lossy(&buf[..n as usize]);
    println!(
        "received {text:?}, control {}, flags {:x}",
        message[5], message[6]
    );
    if message[5] < 16 {
        return Vec::new();
    }
    println!("{} {} {}", control[0], control[2], control[3]);
    let count = (control[0] as usize - 16) / 4;
    control[4..4 + count]
        .iter()
        .map(|fd| *fd as usize)
        .collect()
}

/// Receive, and print all control data with words for the programs: this one, and its `child`.
fn receive_from(socket: usize, len: usize, room: usize, child: usize) {
    let mut buf = [0u8; 64];
    let mut control = [0u32; 32];
    let vector = [buf.as_mut_ptr() as usize, len];
    let place = control.as_mut_ptr() as usize;
    let mut message = [0, 0, vector.as_ptr() as usize, 1, place, room, 0];
    let at = message.as_mut_ptr() as usize;
    let n = call(RECVMSG, [socket, at, DONTWAIT, 0, 0, 0]);
    if n < 0 {
        return println!("received {n}");
    }
    let me = call(GETPID, [0; 6]) as u32;
    let user = call(GETUID, [0; 6]) as u32;
    // The kind and the first number, which is the program.
    let is_name = control[3] == 2;
    let who = match control[4] {
        _ if !is_name => "",
        id if id == me => "from this one",
        id if id as usize == child => "from the child",
        0 => "from nobody",
        _ => "from somebody",
    };
    let users = control[5..7].iter().map(|id| match *id {
        id if is_name && id == user => "me".into(),
        id => id.to_string(),
    });
    let users: Vec<String> = users.collect();
    let text = String::from_utf8_lossy(&buf[..n as usize]);
    println!(
        "{text:?} {who} {users:?}, control {} {:?}, more {:?}, flags {:x}",
        message[5],
        &control[..4],
        &control[8..12],
        message[6]
    );
}

/// Sockets that tell which program sent something (`SO_PASSCRED`).
fn senders(kind: usize, file: usize) {
    let mut fds = [0u32; 2];
    let at = fds.as_mut_ptr() as usize;
    show!("pair", SOCKETPAIR, 1, kind, 0, at);
    let [a, b] = fds.map(|fd| fd as usize);
    let (mut value, mut size) = (7u32, 4u32);
    let (value_at, size_at) = (&raw mut value as usize, &raw mut size as usize);
    let get = || {
        show!("get", GETSOCKOPT, b, 1, 16, value_at, size_at);
        // SAFETY: both are numbers of this function.
        println!("{}", unsafe { (&raw const value).read_volatile() });
    };
    get();
    println!("{}", write(a, b"early"));
    let (on, off) = (1u32, 0u32);
    show!("on", SETSOCKOPT, b, 1, 16, &raw const on as usize, 4);
    get();
    receive_from(b, 64, 64, 0);
    receive_from(b, 64, 64, 0);

    println!("{} {}", write(a, b"one "), write(a, b"two "));
    let child = call(FORK, [0; 6]) as usize;
    if child == 0 {
        write(a, b"child");
        call(EXIT, [0; 6]);
    }
    call(WAIT4, [child, 0, 0, 0, 0, 0]);
    println!("{}", write(a, b"three"));
    receive_from(b, 2, 64, child);
    (0..5).for_each(|_| receive_from(b, 64, 64, child));

    println!("{}", send(a, b"file", &[file]));
    receive_from(b, 64, 64, 0);
    for room in [0, 15, 16, 20, 28, 32, 40, 52] {
        send(a, b"room", &[file]);
        println!("room {room}");
        receive_from(b, 64, room, 0);
    }
    write(a, b"for read");
    println!("{}", read(b));

    write(a, b"before");
    show!("off", SETSOCKOPT, b, 1, 16, &raw const off as usize, 4);
    receive_from(b, 64, 64, 0);
    get();
    show!("on", SETSOCKOPT, b, 1, 16, &raw const on as usize, 4);
    show!("end", SHUTDOWN, a, 1);
    receive_from(b, 64, 64, 0);
    close(a);
    close(b);
}

fn main() {
    std::fs::write("file", "contents of the file").unwrap();
    std::fs::create_dir("folder").unwrap();
    std::fs::write("folder/inside", "inside").unwrap();
    let [a, b] = two(SOCKETPAIR);
    let file = call(OPEN, [c"file".as_ptr() as usize, 2, 0, 0, 0, 0]) as usize;

    println!("one {}", send(a, b"x", &[file]));
    let got = receive(b, 64, 24, CMSG_CLOEXEC);
    println!("{} {:?}", got.len(), got);
    show!("closed by exec", FCNTL, got[0], 1);
    // The position is shared.
    let mut buf = [0u8; 64];
    let buffer = buf.as_mut_ptr() as usize;
    show!("read", READ, file, buffer, 9);
    println!("{}", read(got[0]));
    show!("seek", LSEEK, got[0], 0, 0);
    close(file);
    println!("{}", read(got[0]));
    show!("closed by exec", FCNTL, got[0], 1);
    let file = got[0];

    println!("wrong");
    println!("{}", send(a, b"x", &[file, 99]));
    println!("{}", send(a, b"x", &[1000, file]));
    println!("nothing {}", send(a, b"", &[file]));
    receive(b, 64, 24, DONTWAIT);
    println!("none {}", send(a, b"x", &[]));
    receive(b, 64, 24, DONTWAIT);
    println!(
        "another level {}",
        send_control(a, b"x", &control(6, 1, &[file]))
    );
    receive(b, 64, 24, DONTWAIT);
    println!(
        "unknown {}",
        send_control(a, b"x", &control(1, 77, &[file]))
    );
    println!("too many {}", send(a, b"x", &vec![file; 254]));
    let mut bad = control(1, 1, &[file]);
    println!("short {}", send_control(a, b"x", &bad[..12]));
    bad[0] = 15;
    println!("short {}", send_control(a, b"x", &bad));
    bad[0] = 100;
    println!("long {}", send_control(a, b"x", &bad));
    receive(b, 64, 24, DONTWAIT);
    let own = call(GETPID, [0; 6]) as usize;
    let user = call(GETUID, [0; 6]) as usize;
    for who in [[own, user, user], [own + 1, user, user], [own, 0, 0]] {
        println!("who {}", send_control(a, b"x", &control(1, 2, &who)));
    }

    println!("no room");
    receive(b, 64, 24, DONTWAIT);
    for room in [0, 8, 16, 19, 20, 24, 28] {
        send(a, b"x", &[file, file]);
        receive(b, 64, room, DONTWAIT).into_iter().for_each(close);
    }
    send(a, b"x", &[file]);
    println!("{}", read(b));
    let next = call(DUP, [0; 6]) as usize;
    println!("nothing is left open {}", next == file + 1 || next < file);
    close(next);

    println!("parts");
    write(a, b"before ");
    send(a, b"with", &[file]);
    write(a, b" after");
    receive(b, 64, 64, 0).into_iter().for_each(close);
    receive(b, 64, 64, 0);
    send(a, b"first", &[file]);
    send(a, b"second", &[file, file]);
    receive(b, 2, 64, 0).into_iter().for_each(close);
    receive(b, 64, 64, 0).into_iter().for_each(close);
    println!("two in one");
    let both = [control(1, 1, &[file]), control(1, 1, &[file, file])].concat();
    println!("{}", send_control(a, b"x", &both));
    receive(b, 64, 64, 0).into_iter().for_each(close);

    println!("all kinds");
    let [r, w] = two(PIPE);
    let [c, d] = two(SOCKETPAIR);
    let counter = call(EVENTFD2, [7, 0, 0, 0, 0, 0]) as usize;
    let folder = call(OPEN, [c"folder".as_ptr() as usize, 0, 0, 0, 0, 0]) as usize;
    let null = call(OPEN, [c"/dev/null".as_ptr() as usize, 2, 0, 0, 0, 0]) as usize;
    let child = call(FORK, [0; 6]);
    if child == 0 {
        [a, r, w, c, d, counter, folder, null]
            .into_iter()
            .for_each(close);
        let got = receive(b, 64, 64, 0);
        let [w, d, counter, folder, null, out] = got[..] else {
            panic!("{got:?}");
        };
        write(w, b"through the pipe");
        write(d, b"through the socket");
        let mut value = 0u64;
        show!("counter", READ, counter, &raw mut value as usize, 8);
        println!("{value}, null {}", read(null));
        let inside = call(OPENAT, [folder, c"inside".as_ptr() as usize, 0, 0, 0, 0]) as usize;
        println!("{}", read(inside));
        let up = call(OPENAT, [folder, c"../file".as_ptr() as usize, 0, 0, 0, 0]) as usize;
        println!("{}", read(up));
        let mut entries = [0u8; 512];
        show!("list", GETDENTS, folder, entries.as_mut_ptr() as usize, 512);
        write(out, b"output\n");
        // One that comes back.
        send(b, b"back", &[inside]);
        call(EXIT, [0; 6]);
    }
    // The child prints too: nothing here until it has ended.
    let sent = send(a, b"take", &[w, d, counter, folder, null, 1]);
    [w, d, counter, folder, null].into_iter().for_each(close);
    call(WAIT4, [child as usize, 0, 0, 0, 0, 0]);
    println!("sent {sent}");
    println!("{} {}", read(r), read(r));
    println!("{} {}", read(c), read(c));
    let back = receive(a, 64, 64, 0);
    let mut stat = [0u64; 18];
    show!("fstat", FSTAT, back[0], stat.as_mut_ptr() as usize);
    println!("size {}", stat[6]);
    [r, c, back[0]].into_iter().for_each(close);

    println!("on the way");
    // Open as long as the message exists.
    let [r, w] = two(PIPE);
    let [c, d] = two(SOCKETPAIR);
    send(c, b"x", &[w]);
    close(w);
    show!("nothing yet", FCNTL, r, 4, 0o4000);
    println!("{}", read(r));
    close(d);
    println!("{}", read(r));
    close(c);
    close(r);

    println!("no more descriptors");
    let mut old = [0u64; 2];
    show!("limit", PRLIMIT, 0, 7, 0, old.as_mut_ptr() as usize);
    let limit = [file as u64 + 2, old[1]];
    show!("limit", PRLIMIT, 0, 7, limit.as_ptr() as usize);
    send(a, b"x", &[file, file, file]);
    receive(b, 64, 64, 0).into_iter().for_each(close);
    show!("limit", PRLIMIT, 0, 7, old.as_ptr() as usize);

    // A large message whose reader comes later.
    let big = vec![b'b'; 300_000];
    std::thread::scope(|scope| {
        scope.spawn(|| {
            std::thread::sleep(Duration::from_millis(5));
            let got = receive(b, 1, 64, 0);
            println!("{} with the first byte", got.len());
            got.into_iter().for_each(close);
            let (mut n, mut more) = (1, vec![0u8; 100_000]);
            while n < 300_000 {
                let place = more.as_mut_ptr() as usize;
                n += call(READ, [b, place, 100_000, 0, 0, 0]);
            }
            println!("{n}");
        });
        let vector = [big.as_ptr() as usize, big.len()];
        let extra = control(1, 1, &[file]);
        let vectors = vector.as_ptr() as usize;
        let message = [0, 0, vectors, 1, extra.as_ptr() as usize, extra.len(), 0];
        let n = call(SENDMSG, [a, message.as_ptr() as usize, 0, 0, 0, 0]);
        assert_eq!(n, 300_000);
    });
    [1, 5].into_iter().for_each(|kind| senders(kind, file));
    [a, b, file].into_iter().for_each(close);
}
