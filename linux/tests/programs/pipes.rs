// SPDX-License-Identifier: MIT OR Apache-2.0

//! Pipes within one program. Prints every result.

#[macro_use]
mod call;

use call::call;

const READ: usize = 0;
const WRITE: usize = 1;
const CLOSE: usize = 3;
const FSTAT: usize = 5;
const POLL: usize = 7;
const LSEEK: usize = 8;
const IOCTL: usize = 16;
const PREAD: usize = 17;
const WRITEV: usize = 20;
const PIPE: usize = 22;
const DUP: usize = 32;
const SENDFILE: usize = 40;
const FCNTL: usize = 72;
const FSYNC: usize = 74;
const FTRUNCATE: usize = 77;
const PIPE2: usize = 293;

const NONBLOCK: usize = 0o4000;
const CLOEXEC: usize = 0o2000000;

fn main() {
    let mut fds = [0u32; 2];
    let at = fds.as_mut_ptr() as usize;
    let mut buf = vec![0u8; 100_000];
    let b = buf.as_mut_ptr() as usize;
    show!("pipe to a bad address", PIPE, usize::MAX - 8);
    show!("unknown flags", PIPE2, at, 1);
    show!("pipe", PIPE, at);
    println!("{fds:?}");
    let [r, w] = fds.map(|fd| fd as usize);

    show!("write", WRITE, w, b"hello pipe".as_ptr() as usize, 10);
    let mut bytes = 0u32;
    show!("how much is in it", IOCTL, r, 0x541B, &raw mut bytes as usize);
    println!("{bytes}");
    show!("read a part", READ, r, b, 5);
    show!("read the rest", READ, r, b + 5, 100);
    println!("{:?}", std::str::from_utf8(&buf[..10]));
    show!("write nothing", WRITE, w, b, 0);
    show!("read nothing", READ, r, b, 0);
    show!("read from the wrong end", READ, w, b, 1);
    show!("write to the wrong end", WRITE, r, b, 1);
    show!("write from a bad address", WRITE, w, usize::MAX - 8, 1);
    show!("seek", LSEEK, r, 0, 0);
    show!("read at a position", PREAD, r, b, 1, 0);
    show!("cut", FTRUNCATE, w, 0);
    show!("sync", FSYNC, w);
    show!("window size", IOCTL, r, 0x5413, b);
    let mut stat = [0u64; 18];
    show!("fstat", FSTAT, r, stat.as_mut_ptr() as usize);
    println!("mode {:o}, links {}, size {}", stat[3] as u32, stat[2], stat[6]);

    println!("without waiting");
    let (zero, one) = (0u32, 1u32);
    show!("flags", FCNTL, r, 3);
    show!("flags", FCNTL, w, 3);
    show!("set", FCNTL, r, 4, NONBLOCK);
    show!("set", FCNTL, w, 4, NONBLOCK);
    show!("flags", FCNTL, w, 3);
    show!("read", READ, r, b, 1);
    show!("a part", WRITE, w, b, 100_000);
    show!("make a little room", READ, r, b, 4096);
    show!("wait again", IOCTL, w, 0x5421, &raw const zero as usize);
    show!("flags", FCNTL, w, 3);
    show!("do not wait", IOCTL, w, 0x5421, &raw const one as usize);
    show!("flags", FCNTL, w, 3);
    show!("fill it", WRITE, w, b, 4096);
    show!("full", WRITE, w, b, 1);

    println!("parts together");
    let parts = |parts: [[usize; 2]; 3]| call(WRITEV, [w, parts.as_ptr() as usize, 3, 0, 0, 0]);
    show!("empty it", READ, r, b, 100_000);
    println!("all: {}", parts([[b"one ".as_ptr() as usize, 4], [0, 0], [b"two".as_ptr() as usize, 3]]));
    show!("read", READ, r, b, 100);
    println!("{:?}", std::str::from_utf8(&buf[..7]));
    println!("a bad address: {}", parts([[b, 4], [usize::MAX / 4, 4], [b, 4]]));
    println!("an address without memory: {}", parts([[b, 4], [4096, 4], [b, 4]]));
    show!("read", READ, r, b, 100);
    show!("leave little room", WRITE, w, b, 61_440);
    show!("less", WRITE, w, b, 3000);
    println!("the first fits: {}", parts([[b, 1000], [b, 500], [b, 500]]));
    println!("all fit: {}", parts([[b, 500], [b, 300], [b, 200]]));

    let entry = |fd: usize, events: u32| fd as u64 | u64::from(events) << 32;
    let poll = |what: &str| {
        let mut table = [entry(r, 5), entry(w, 5)];
        let ready = call(POLL, [table.as_mut_ptr() as usize, 2, 0, 0, 0, 0]);
        println!("poll {what}: {ready}, {:x} {:x}", table[0] >> 48, table[1] >> 48);
    };
    poll("nearly full");
    show!("empty it", READ, r, b, 100_000);
    poll("empty");
    show!("write", WRITE, w, b, 3);
    poll("with a little");
    let mut table = [entry(r, 1)];
    show!("poll without limit", POLL, table.as_mut_ptr() as usize, 1, usize::MAX);

    println!("ends");
    let copy = call(DUP, [w, 0, 0, 0, 0, 0]) as usize;
    show!("close one", CLOSE, w);
    show!("read what is there", READ, r, b, 10);
    show!("not the end yet", READ, r, b, 10);
    show!("close the other", CLOSE, copy);
    show!("the end", READ, r, b, 10);
    let mut table = [entry(r, 1)];
    show!("poll at the end", POLL, table.as_mut_ptr() as usize, 1, usize::MAX);
    println!("{:x}", table[0] >> 48);
    show!("close", CLOSE, r);

    show!("pipe", PIPE2, at, NONBLOCK | CLOEXEC);
    let [r, w] = fds.map(|fd| fd as usize);
    show!("close-on-exec", FCNTL, r, 1);
    show!("flags", FCNTL, r, 3);
    show!("close the reader", CLOSE, r);
    // The Rust runtime ignores SIGPIPE.
    show!("write to nobody", WRITE, w, b, 1);
    let mut table = [entry(w, 4)];
    show!("poll without a reader", POLL, table.as_mut_ptr() as usize, 1, usize::MAX);
    println!("{:x}", table[0] >> 48);
    show!("close", CLOSE, w);

    std::fs::write("file", "from a file to a pipe").unwrap();
    let file = std::fs::File::open("file").unwrap();
    let from = std::os::fd::AsRawFd::as_raw_fd(&file) as usize;
    show!("pipe", PIPE, at);
    let [r, w] = fds.map(|fd| fd as usize);
    show!("send a file", SENDFILE, w, from, 0, 100);
    show!("read it", READ, r, b, 100);
    println!("{:?}", std::str::from_utf8(&buf[..21]));
    show!("send from a pipe", SENDFILE, w, r, 0, 100);
}
