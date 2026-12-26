// SPDX-License-Identifier: MIT OR Apache-2.0

//! The network interfaces, as the C library asks for them and as `ioctl` tells them. Prints every answer about the
//! loopback: a machine of the tests has others too.

// The system reads and writes what the compiler does not see.
#![allow(unused_assignments)]

#[macro_use]
mod call;

use call::call;
use std::ffi::{CStr, c_char, c_int};

const POLL: usize = 7;
const IOCTL: usize = 16;
const SOCKET: usize = 41;
const CONNECT: usize = 42;
const SENDTO: usize = 44;
const RECVFROM: usize = 45;
const RECVMSG: usize = 47;
const SHUTDOWN: usize = 48;
const BIND: usize = 49;
const SOCKNAME: usize = 51;
const PEERNAME: usize = 52;
const SETSOCKOPT: usize = 54;
const GETSOCKOPT: usize = 55;

const NETLINK: usize = 16;
const RAW: usize = 3;
const DONTWAIT: usize = 0x40;

const GETLINK: u16 = 18;
const GETADDR: u16 = 22;
const REQUEST: u16 = 1;
const ACK: u16 = 4;
const DUMP: u16 = 0x300;

#[repr(C)]
struct Interface {
    next: *const Interface,
    name: *const c_char,
    flags: u32,
    address: *const u16,
}

unsafe extern "C" {
    fn getifaddrs(first: *mut *const Interface) -> c_int;
    fn freeifaddrs(first: *const Interface);
    fn if_nametoindex(name: *const c_char) -> u32;
}

fn at<T: ?Sized>(value: &T) -> usize {
    std::ptr::from_ref(value).cast::<u8>() as usize
}

fn open() -> usize {
    call(SOCKET, [NETLINK, RAW, 0, 0, 0, 0]) as usize
}

fn ask(fd: usize, kind: u16, flags: u16, body: &[u8]) -> isize {
    let mut bytes = (16 + body.len() as u32).to_le_bytes().to_vec();
    bytes.extend(kind.to_le_bytes());
    bytes.extend(flags.to_le_bytes());
    bytes.extend(77u32.to_le_bytes());
    bytes.extend(0u32.to_le_bytes());
    bytes.extend(body);
    call(SENDTO, [fd, at(&bytes[..]), bytes.len(), 0, 0, 0])
}

fn word(bytes: &[u8], at: usize) -> u32 {
    u32::from_le_bytes(bytes[at..at + 4].try_into().expect("a word"))
}

fn half(bytes: &[u8], at: usize) -> u16 {
    u16::from_le_bytes(bytes[at..at + 2].try_into().expect("two bytes"))
}

/// Print the messages that came, without those about others than the loopback. How many of them come together depends on
/// how many interfaces the machine has, so where they came from is only told with something else to tell.
fn hear(fd: usize) {
    loop {
        let mut buf = vec![0u8; 32768];
        let mut from = [9u32; 3];
        let mut size = 12u32;
        let args = [fd, at(&mut buf[..]), buf.len(), DONTWAIT, at(&mut from), at(&mut size)];
        let n = call(RECVFROM, args);
        if n < 0 {
            return println!("  {n}");
        }
        let mut rest = &std::hint::black_box(&buf)[..n as usize];
        let mut told = false;
        while rest.len() >= 16 {
            let len = word(rest, 0) as usize;
            let (kind, flags) = (half(rest, 4), half(rest, 6));
            let own = i64::from(word(rest, 12)) == i64::from(std::process::id());
            let body = &rest[16..len];
            let about = (kind == 16 || kind == 20).then(|| word(body, 4));
            if about.is_none_or(|index| index == 1) {
                if !std::mem::replace(&mut told, true) {
                    println!("  from {from:?} {size}");
                }
                println!("  kind {kind}, flags {flags:x}, {}, own {own}", word(rest, 8));
            }
            match kind {
                2 | 3 => println!("    {}", word(body, 0) as i32),
                16 if about == Some(1) => link(body),
                _ => {}
            }
            rest = rest.get(len.next_multiple_of(4)..).unwrap_or_default();
        }
    }
}

fn link(body: &[u8]) {
    println!("    type {}, loopback {}", half(body, 2), word(body, 8) & 8);
    let mut rest = &body[16..];
    while rest.len() >= 4 {
        let len = usize::from(half(rest, 0));
        // The hardware address, everybody's, the name and the largest packet.
        if let 1..=4 = half(rest, 2) {
            println!("    {} {:?}", half(rest, 2), &rest[4..len]);
        }
        rest = rest.get(len.next_multiple_of(4)..).unwrap_or_default();
    }
}

fn state(fd: usize) -> String {
    let mut entry = [fd as u64 | 5 << 32];
    call(POLL, [at(&mut entry), 1, 0, 0, 0, 0]);
    format!("{:x}", std::hint::black_box(entry)[0] >> 48)
}

fn from_the_library() {
    let mut first = std::ptr::null();
    // SAFETY: as the C library wants it.
    let done = unsafe { getifaddrs(&mut first) };
    println!("getifaddrs {done}");
    let mut next = first;
    // SAFETY: the list ends with a null pointer.
    while let Some(interface) = unsafe { next.as_ref() } {
        // SAFETY: a name with a zero at the end.
        let name = unsafe { CStr::from_ptr(interface.name) };
        // SAFETY: an address begins with its family.
        let family = unsafe { interface.address.as_ref() };
        if name == c"lo" && family == Some(&17) {
            println!("{name:?} {}", interface.flags & 8);
        }
        next = interface.next;
    }
    // SAFETY: the list is not used any more.
    unsafe { freeifaddrs(first) };
    // SAFETY: names with a zero at the end.
    let numbers = unsafe { [if_nametoindex(c"lo".as_ptr()), if_nametoindex(c"nobody".as_ptr())] };
    println!("numbers {numbers:?}");
}

fn main() {
    from_the_library();

    let (fd, other) = (open(), open());
    println!("{}", state(fd));
    let mut name = [9u32; 3];
    let mut size = 12u32;
    show!("name", SOCKNAME, fd, at(&mut name), at(&mut size));
    println!("{name:?} {size}");
    println!("list {}", ask(fd, GETLINK, REQUEST | DUMP, &[0]));
    println!("{}", state(fd));
    hear(fd);
    println!("{}", state(fd));
    show!("name", SOCKNAME, fd, at(&mut name), at(&mut size));
    println!("own {}", name[1] == std::process::id());
    show!("name of the other side", PEERNAME, fd, at(&mut name), at(&mut size));
    println!("{name:?} {size}");

    println!("one {}", ask(fd, GETLINK, REQUEST, &[0, 0, 0, 0, 1, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0]));
    hear(fd);
    let mut named = vec![0; 16];
    named.extend([7, 0, 3, 0, b'l', b'o', 0, 0]);
    println!("by name {}", ask(fd, GETLINK, REQUEST | ACK, &named));
    hear(fd);
    named[21] = b'x';
    println!("nobody {}", ask(fd, GETLINK, REQUEST, &named));
    hear(fd);
    println!("not a request {}", ask(fd, GETLINK, DUMP, &[0; 16]));
    println!("a kind that is not there {}", ask(fd, 0x3FE, REQUEST, &[0; 16]));
    hear(fd);
    println!("addresses {}", ask(fd, GETADDR, REQUEST | DUMP, &[7, 0, 0, 0, 0, 0, 0, 0]));

    // Cut, and the rest of the message is lost.
    println!("list {}", ask(other, GETLINK, REQUEST | DUMP, &[0]));
    let mut buf = [0u8; 20];
    let vector = [at(&mut buf), 20];
    let mut source = [9u32; 3];
    let mut message = [at(&mut source), 12, at(&vector), 1, 0, 0, 0];
    show!("part", RECVMSG, other, at(&mut message), DONTWAIT);
    println!("{source:?} {} {:x} {}", message[1], message[6], half(&buf, 4));
    // More of the list comes first on a machine with many interfaces.
    let end = loop {
        let n = call(RECVMSG, [other, at(&mut message), DONTWAIT, 0, 0, 0]);
        if n < 0 || half(&std::hint::black_box(buf), 4) != 16 {
            break n;
        }
    };
    println!("end {end}");
    println!("{:x} {}", message[6], half(&buf, 4));
    show!("nothing", RECVMSG, other, at(&mut message), DONTWAIT);

    let nobody = [16u32, 0, 0];
    show!("bind again", BIND, fd, at(&nobody), 12);
    show!("short", BIND, fd, at(&nobody), 11);
    show!("another family", BIND, fd, at(&[2u32, 0, 0]), 12);
    let mine = [16u32, std::process::id(), 0];
    show!("taken", BIND, open(), at(&mine), 12);
    show!("to change", BIND, fd, at(&[16u32, 7, 0]), 12);
    show!("the system", CONNECT, fd, at(&nobody), 12);
    show!("shutdown", SHUTDOWN, fd, 2);
    show!("stream", SOCKET, NETLINK, 1, 0);
    show!("protocol", SOCKET, NETLINK, RAW, 99);
    let mut value = 9u32;
    let mut size = 4u32;
    for option in [3, 39] {
        show!("option", GETSOCKOPT, fd, 1, option, at(&mut value), at(&mut size));
        println!("{value}");
    }
    let group = 1u32;
    show!("join", SETSOCKOPT, fd, 270, 1, at(&group), 4);
    show!("join nothing", SETSOCKOPT, fd, 270, 1, at(&0u32), 4);
    show!("name", SOCKNAME, fd, at(&mut name), at(&mut size));
    println!("{:x}", name[2]);
    show!("leave", SETSOCKOPT, fd, 270, 2, at(&group), 4);

    for request in [0x8913, 0x8921, 0x8927, 0x8933, 0x8910] {
        for name in [&b"lo"[..], b"nobody"] {
            let mut bytes = [0u8; 40];
            bytes[..name.len()].copy_from_slice(name);
            if request == 0x8910 {
                bytes[16] = name.len() as u8 / 2;
            }
            if name.len() > 2 && request == 0x8910 {
                bytes[17] = 0x70;
            }
            let n = call(IOCTL, [fd, request, at(&mut bytes), 0, 0, 0]);
            if request == 0x8913 {
                // Whether it is on depends on the machine.
                (bytes[16], bytes[17]) = (bytes[16] & 8, 0);
            }
            println!("{request:x} {n} {:?}", std::hint::black_box(&bytes));
        }
    }
}
