// SPDX-License-Identifier: MIT OR Apache-2.0

//! Long messages between processes that are copies of each other, in both directions at once: on Toren they go through memory
//! that each process has together with the service. A copy of a process does not have its parent's.

use std::io::{Read, Write};
use std::os::unix::net::{UnixDatagram, UnixStream};
use std::thread;

#[macro_use]
mod call;
use call::call;

const FORK: usize = 57;
const EXIT: usize = 231;
const WAIT4: usize = 61;
/// Around what fits in one of Toren's messages and in the memory of a pipe, and the most that goes at once.
const SIZES: [usize; 12] = [
    1, 4000, 4040, 4060, 4080, 4100, 16_000, 16_200, 33_333, 65_000, 65_536, 200_000,
];

/// Different ones for each size and side.
fn bytes(size: usize, side: u8) -> Vec<u8> {
    let byte = |i: usize| (i * 7 + i / 251 + size) as u8 ^ side;
    (0..size).map(byte).collect()
}

/// Returns 0 in the copy.
fn fork() -> usize {
    let pid = call(FORK, [0; 6]);
    assert!(pid >= 0, "fork: {pid}");
    pid as usize
}

fn ended_well(pid: usize) -> bool {
    let mut status = 7u32;
    let ended = call(WAIT4, [pid, (&raw mut status) as usize, 0, 0, 0, 0]);
    ended == pid as isize && status == 0
}

/// Send what belongs to `side`, and expect the other's meanwhile.
fn talk(stream: &UnixStream, side: u8) {
    for size in SIZES {
        thread::scope(|s| {
            let writer = s.spawn(|| (&*stream).write_all(&bytes(size, side)).unwrap());
            let mut got = vec![0; size];
            (&*stream).read_exact(&mut got).unwrap();
            assert!(got == bytes(size, side ^ 1), "{size}");
            // Until it is really gone, which the scope does not wait for: what it holds of the C library stays held in a copy.
            writer.join().unwrap();
        });
    }
}

/// Each message stays whole.
fn send_all(socket: &UnixDatagram) {
    for size in SIZES.into_iter().filter(|size| *size <= 65_000) {
        assert_eq!(socket.send(&bytes(size, 2)).unwrap(), size);
    }
}

fn receive_all(socket: &UnixDatagram) {
    let mut buf = vec![0; 70_000];
    for size in SIZES.into_iter().filter(|size| *size <= 65_000) {
        let n = socket.recv(&mut buf).unwrap();
        assert!(buf[..n] == bytes(size, 2), "{size}: {n}");
    }
}

/// With a copy of this process, `left` more of them below that.
fn with_a_copy(left: u32) {
    let (ours, theirs) = UnixStream::pair().unwrap();
    let (sender, receiver) = UnixDatagram::pair().unwrap();
    let copy = fork();
    if copy == 0 {
        talk(&theirs, 1);
        receive_all(&receiver);
        if left > 0 {
            with_a_copy(left - 1);
        }
        call(EXIT, [0; 6]);
    }
    talk(&ours, 0);
    send_all(&sender);
    println!("{left}: {}", ended_well(copy));
}

fn main() {
    with_a_copy(2);
    // Once more, with what this one has by now.
    with_a_copy(0);
}
