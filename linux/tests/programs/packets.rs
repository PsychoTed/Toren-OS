// SPDX-License-Identifier: MIT OR Apache-2.0

//! Sockets that keep messages apart: `SOCK_SEQPACKET`, which browsers use between their processes, and pairs of
//! `SOCK_DGRAM`. Prints every answer.

// The system reads and writes what the compiler does not see.
#![allow(unused_assignments)]

#[macro_use]
mod call;

use call::call;

const READ: usize = 0;
const WRITE: usize = 1;
const CLOSE: usize = 3;
const POLL: usize = 7;
const SIGACTION: usize = 13;
const IOCTL: usize = 16;
const READV: usize = 19;
const WRITEV: usize = 20;
const PIPE: usize = 22;
const SOCKET: usize = 41;
const CONNECT: usize = 42;
const ACCEPT: usize = 43;
const SENDTO: usize = 44;
const RECVFROM: usize = 45;
const SENDMSG: usize = 46;
const RECVMSG: usize = 47;
const SHUTDOWN: usize = 48;
const BIND: usize = 49;
const LISTEN: usize = 50;
const SOCKETPAIR: usize = 53;
const GETSOCKOPT: usize = 55;
const FORK: usize = 57;
const EXIT: usize = 60;
const WAIT4: usize = 61;
const FCNTL: usize = 72;
const UNLINK: usize = 87;

const STREAM: usize = 1;
const DATAGRAMS: usize = 2;
const PACKETS: usize = 5;
const NONBLOCK: usize = 0o4000;
const PEEK: usize = 2;
const TRUNC: usize = 0x20;
const DONTWAIT: usize = 0x40;
const EOR: usize = 0x80;
const WAITALL: usize = 0x100;
const NOSIGNAL: usize = 0x4000;

fn at<T: ?Sized>(value: &T) -> usize {
    std::ptr::from_ref(value).cast::<u8>() as usize
}

fn pair(kind: usize) -> [usize; 2] {
    let mut fds = [0u32; 2];
    let done = call(SOCKETPAIR, [1, kind, 0, at(&mut fds), 0, 0]);
    assert_eq!(done, 0, "socketpair");
    fds.map(|fd| fd as usize)
}

fn close(fd: usize) {
    assert_eq!(call(CLOSE, [fd, 0, 0, 0, 0, 0]), 0);
}

fn send(fd: usize, text: &[u8], flags: usize) -> isize {
    call(SENDTO, [fd, at(text), text.len(), flags | NOSIGNAL, 0, 0])
}

/// The answer, and what came if something did.
fn receive(fd: usize, room: usize, flags: usize) -> String {
    let mut buf = vec![0u8; room.max(1)];
    let n = call(RECVFROM, [fd, buf.as_mut_ptr() as usize, room, flags, 0, 0]);
    let came = buf.get(..n.max(0) as usize).unwrap_or(&buf);
    format!("{n} {:?}", String::from_utf8_lossy(came))
}

/// What `poll` says about a descriptor.
fn state(fd: usize) -> String {
    let mut entry = [fd as u64 | 0x21C7 << 32];
    call(POLL, [at(&mut entry), 1, 0, 0, 0, 0]);
    format!("{:x}", entry[0] >> 48)
}

fn waiting(fd: usize) -> u32 {
    let mut bytes = 9u32;
    assert_eq!(call(IOCTL, [fd, 0x541B, at(&mut bytes), 0, 0, 0]), 0);
    bytes
}

/// `sendmsg` with these parts and open files.
fn send_parts(fd: usize, parts: &[&[u8]], files: &[usize]) -> isize {
    let vectors: Vec<[usize; 2]> = parts.iter().map(|part| [at(*part), part.len()]).collect();
    let mut control = vec![16 + 4 * files.len() as u64, 1 | 1 << 32];
    for pair in files.chunks(2) {
        let second = pair.get(1).copied().unwrap_or(0) as u64;
        control.push(pair[0] as u64 | second << 32);
    }
    let size = if files.is_empty() { 0 } else { control.len() * 8 };
    let message = [0, 0, at(&vectors[..]), vectors.len(), at(&control[..]), size, 0];
    call(SENDMSG, [fd, at(&message), NOSIGNAL | DONTWAIT, 0, 0, 0])
}

/// `recvmsg` into parts of these sizes. Returns the first open file that came.
fn receive_parts(fd: usize, rooms: &[usize], flags: usize) -> Option<usize> {
    let mut parts: Vec<Vec<u8>> = rooms.iter().map(|room| vec![b'.'; *room]).collect();
    let vectors: Vec<[usize; 2]> = parts
        .iter_mut()
        .map(|part| [part.as_mut_ptr() as usize, part.len()])
        .collect();
    let mut control = [0u64; 8];
    let mut message = [
        0,
        0,
        at(&vectors[..]),
        vectors.len(),
        at(&mut control),
        64,
        0,
    ];
    let n = call(RECVMSG, [fd, at(&mut message), flags | DONTWAIT, 0, 0, 0]);
    let texts: Vec<_> = parts.iter().map(|part| String::from_utf8_lossy(part)).collect();
    if n < 0 {
        println!("  {n}");
        return None;
    }
    println!("  {n} {texts:?}, flags {:x}, control {}", message[6], message[5]);
    (message[5] > 0).then(|| (control[2] as u32) as usize)
}

fn pairs(kind: usize) {
    println!("-- kind {kind}");
    let [a, b] = pair(kind);
    let (mut value, mut size) = (0u32, 4u32);
    show!("option", GETSOCKOPT, a, 1, 3, at(&mut value), at(&mut size));
    println!("type {value}");
    println!("{} {}", state(a), state(b));
    println!("send {} {} {}", send(a, b"first", 0), send(a, b"second", EOR), send(a, b"3", 0));
    println!("{} {}, {} bytes", state(a), state(b), waiting(b));
    println!("look {}", receive(b, 3, PEEK));
    println!("look at the length {}", receive(b, 3, PEEK | TRUNC));
    println!("receive {}", receive(b, 64, 0));
    println!("cut {}", receive(b, 3, 0));
    println!("wait for all {}", receive(b, 64, WAITALL));
    println!("nothing {} {}", receive(b, 64, DONTWAIT), receive(b, 64, DONTWAIT | PEEK));
    send(a, b"a longer one", 0);
    println!("its length {}", receive(b, 4, TRUNC));

    println!("empty {}", send(a, b"", 0));
    println!("{} {} bytes", state(b), waiting(b));
    send(a, b"after it", 0);
    println!("look {}", receive(b, 64, PEEK));
    println!("receive {} {}", receive(b, 64, 0), receive(b, 64, 0));
    send(a, b"no room", 0);
    show!("read without room", READ, b, at(&value), 0);
    println!("receive without room {}", receive(b, 0, 0));
    println!("then {}", receive(b, 64, DONTWAIT));
    show!("write nothing", WRITE, a, at(&value), 0);
    println!("then {}", receive(b, 64, DONTWAIT));

    // Several parts are one message.
    let mut text = *b"one two three";
    let start = text.as_mut_ptr() as usize;
    let vectors = [[start, 4], [start + 4, 0], [start + 4, 9]];
    show!("writev", WRITEV, a, at(&vectors), 3);
    show!("write", WRITE, a, start, 3);
    let vectors = [[start, 2], [start + 6, 5]];
    show!("readv", READV, b, at(&vectors), 2);
    println!("{:?}", String::from_utf8_lossy(&text));
    show!("readv", READV, b, at(&vectors), 2);
    println!("{:?}", String::from_utf8_lossy(&text));
    println!("sendmsg {}", send_parts(a, &[b"ab", b"", b"cdefgh"], &[]));
    println!("sendmsg {}", send_parts(a, &[b"next"], &[]));
    println!("sendmsg {}", send_parts(a, &[], &[]));
    receive_parts(b, &[3, 2], 0);
    receive_parts(b, &[3, 9], 0);
    receive_parts(b, &[3], 0);
    receive_parts(b, &[3], 0);
    send(a, b"0123456789", 0);
    receive_parts(b, &[3, 2], TRUNC);

    // Open files belong to one message, also to an empty one.
    let mut pipe = [0u32; 2];
    assert_eq!(call(PIPE, [at(&mut pipe), 0, 0, 0, 0, 0]), 0);
    let [from, to] = pipe.map(|fd| fd as usize);
    println!("with a file {}", send_parts(a, &[b"file"], &[to]));
    println!("only a file {}", send_parts(a, &[], &[to]));
    println!("without {}", send_parts(a, &[b"plain"], &[]));
    println!("lost {}", send_parts(a, &[b"lost"], &[to]));
    for _ in 0..3 {
        if let Some(copy) = receive_parts(b, &[8], 0) {
            show!("write to it", WRITE, copy, start, 2);
            close(copy);
        }
    }
    println!("plain receive {}", receive(b, 2, 0));
    close(to);
    let mut buf = [0u8; 9];
    show!("both came", READ, from, buf.as_mut_ptr() as usize, 9);
    show!("nobody has it", READ, from, buf.as_mut_ptr() as usize, 9);
    close(from);

    let large = vec![b'x'; 60_000];
    println!("large {}", send(a, &large, DONTWAIT));
    let mut into = vec![0u8; 70_000];
    show!("received", RECVFROM, b, into.as_mut_ptr() as usize, 70_000);
    println!("whole {}", into[..60_000] == large[..]);
    println!("too large {}", send(a, &vec![0; 10 << 20], DONTWAIT));

    // A full one, and who waits for room.
    let mut sent = 0;
    while send(a, &large[..9000], DONTWAIT) == 9000 {
        sent += 1;
    }
    println!("{} {}", send(a, &large[..9000], DONTWAIT), sent > 3);
    let child = call(FORK, [0; 6]);
    if child == 0 {
        std::thread::sleep(std::time::Duration::from_millis(30));
        for _ in 0..sent {
            call(READ, [b, into.as_mut_ptr() as usize, 9000, 0, 0, 0]);
        }
        call(EXIT, [0; 6]);
    }
    println!("waits {}", send(a, &large[..9000], 0));
    call(WAIT4, [child as usize, 0, 0, 0, 0, 0]);
    println!("then {}", call(READ, [b, into.as_mut_ptr() as usize, 9000, 0, 0, 0]));

    send(a, b"last", 0);
    show!("no more", SHUTDOWN, a, 1);
    println!("{} {}", state(a), state(b));
    println!("send {}", send(a, b"x", 0));
    println!("{} {}", receive(b, 64, DONTWAIT), receive(b, 64, DONTWAIT));
    println!("the other way {} {}", send(b, b"back", 0), receive(a, 64, DONTWAIT));
    let [c, d] = pair(kind);
    send(c, b"left", 0);
    close(c);
    println!("closed {}", state(d));
    println!("{}, {}", receive(d, 64, DONTWAIT), receive(d, 64, DONTWAIT));
    println!("send {} {}", send(d, b"x", 0), send(d, b"x", 0));
    let ignore = [1usize, 0, 0, 0];
    call(SIGACTION, [13, at(&ignore), 0, 8, 0, 0]);
    show!("write", WRITE, d, start, 1);
    let [c, d] = pair(kind);
    send(c, b"unread", 0);
    close(d);
    if kind == DATAGRAMS {
        // The other kind tells once that its message was lost, which Toren's does not.
        println!("nobody reads {} {}", state(c), receive(c, 64, DONTWAIT));
    }
}

fn address(name: &[u8]) -> ([u8; 32], usize) {
    let mut address = [0; 32];
    address[0] = 1;
    address[2..][..name.len()].copy_from_slice(name);
    (address, 2 + name.len())
}

fn servers() {
    println!("-- servers");
    let socket = |kind| call(SOCKET, [1, kind, 0, 0, 0, 0]) as usize;
    for name in [&b"\0packets"[..], b"door"] {
        let (address, len) = address(name);
        let server = socket(PACKETS | NONBLOCK);
        println!("{} {}", state(server), receive(server, 9, 0));
        println!("not connected {}", send(server, b"x", 0));
        show!("bind", BIND, server, at(&address), len);
        show!("listen", LISTEN, server, 5);
        let stream = socket(STREAM);
        show!("a stream", CONNECT, stream, at(&address), len);
        let client = socket(PACKETS);
        show!("connect", CONNECT, client, at(&address), len);
        show!("connect again", CONNECT, client, at(&address), len);
        println!("send {} {}", send(client, b"one", 0), send(client, b"two", 0));
        let own = call(ACCEPT, [server, 0, 0, 0, 0, 0]) as usize;
        show!("flags", FCNTL, own, 3);
        let (mut value, mut size) = (0u32, 4u32);
        show!("option", GETSOCKOPT, own, 1, 3, at(&mut value), at(&mut size));
        println!("type {value}");
        println!("{} {}", receive(own, 64, 0), receive(own, 64, 0));
        println!("answer {} {}", send(own, b"three", 0), receive(client, 2, 0));
        close(client);
        println!("end {} {}", state(own), receive(own, 64, 0));
        [server, stream, own].into_iter().for_each(close);
    }
    show!("unlink", UNLINK, at(c"door".to_bytes()));
}

fn main() {
    pairs(PACKETS);
    pairs(DATAGRAMS);
    servers();
}
