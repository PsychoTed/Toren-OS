// SPDX-License-Identifier: MIT OR Apache-2.0

//! Timers that are files (`timerfd`), as programs with an event loop use them. Prints every answer, but no times:
//! only whether they are right. On a busy computer any pause can be long, so what is not to ring yet is far away.

// The system reads and writes what the compiler does not see.
#![allow(unused_assignments)]

#[macro_use]
mod call;

use call::call;
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

const READ: usize = 0;
const WRITE: usize = 1;
const CLOSE: usize = 3;
const POLL: usize = 7;
const PREAD: usize = 17;
const FCNTL: usize = 72;
const FORK: usize = 57;
const EXIT: usize = 60;
const WAIT4: usize = 61;
const EPOLL_CREATE: usize = 213;
const EPOLL_WAIT: usize = 232;
const EPOLL_CTL: usize = 233;
const CREATE: usize = 283;
const SET: usize = 286;
const GET: usize = 287;

const REAL: usize = 0;
const MONOTONIC: usize = 1;
const BOOT: usize = 7;
const NONBLOCK: usize = 0o4000;
const CLOEXEC: usize = 0o2000000;
const ABSOLUTE: usize = 1;
const CANCEL_ON_SET: usize = 2;

const MS: u64 = 1_000_000;
const SEC: u64 = 1000 * MS;
/// Does not come while this runs.
const FAR: u64 = 1000 * SEC;

/// `struct itimerspec`: the interval and the first time.
type Times = [u64; 4];

fn times(interval: u64, first: u64) -> Times {
    [interval / SEC, interval % SEC, first / SEC, first % SEC]
}

fn at<T>(value: &T) -> usize {
    std::ptr::from_ref(value) as usize
}

fn create(clock: usize, flags: usize) -> usize {
    let fd = call(CREATE, [clock, flags, 0, 0, 0, 0]);
    assert!(fd >= 0, "timerfd_create: {fd}");
    fd as usize
}

fn set(fd: usize, flags: usize, new: Times) {
    let done = call(SET, [fd, flags, at(&new), 0, 0, 0]);
    assert_eq!(done, 0, "timerfd_settime");
}

/// Nanoseconds of the interval and until it rings.
fn left(fd: usize) -> (u64, u64) {
    let mut now = [9u64; 4];
    let done = call(GET, [fd, now.as_mut_ptr() as usize, 0, 0, 0, 0]);
    assert_eq!(done, 0, "timerfd_gettime");
    (now[0] * SEC + now[1], now[2] * SEC + now[3])
}

/// How often it has rung, or the error.
fn read(fd: usize) -> i64 {
    let mut rings = 0u64;
    let done = call(READ, [fd, &raw mut rings as usize, 8, 0, 0, 0]);
    if done == 8 { rings as i64 } else { done as i64 }
}

/// The answer and the events of one descriptor.
fn poll(fd: usize, milliseconds: usize) -> (isize, u32) {
    let mut entry = [fd as u32, 5];
    let done = call(
        POLL,
        [entry.as_mut_ptr() as usize, 1, milliseconds, 0, 0, 0],
    );
    (done, entry[1] >> 16)
}

fn sleep(milliseconds: u64) {
    std::thread::sleep(Duration::from_millis(milliseconds));
}

fn mistakes() {
    show!("no such clock", CREATE, 99, 0);
    show!("processor time", CREATE, 2, 0);
    show!("no such flag", CREATE, MONOTONIC, 1);
    let fd = create(MONOTONIC, NONBLOCK | CLOEXEC);
    show!("closed by exec", FCNTL, fd, 1);
    show!("flags", FCNTL, fd, 3);
    println!("off: {} {:?} {:?}", read(fd), left(fd), poll(fd, 0));
    let mut buffer = [0u64; 2];
    let to = buffer.as_mut_ptr() as usize;
    show!("a short read", READ, fd, to, 7);
    show!("write", WRITE, fd, to, 8);
    show!("read at a place", PREAD, fd, to, 8, 0);
    let good = times(0, SEC);
    let bad = [0, SEC, 0, 0];
    let negative = [0, 0, u64::MAX, 0];
    show!("too many nanoseconds", SET, fd, 0, at(&bad));
    show!("before the beginning", SET, fd, 0, at(&negative));
    show!("no such flag", SET, fd, 8, at(&good));
    show!("a bad address", SET, fd, 0, 8);
    show!("standard input", SET, 0, 0, at(&good));
    show!("standard input", GET, 0, to);
    show!("not open", SET, 99, 0, at(&good));
    println!("still off: {:?}", left(fd));
    show!("nowhere to put the old one", SET, fd, 0, at(&good), 8);
    println!("but it is on: {}", left(fd).1 > 0);
    show!("close", CLOSE, fd);
}

fn once() {
    let fd = create(MONOTONIC, 0);
    set(fd, 0, times(0, FAR));
    let (interval, rest) = left(fd);
    println!(
        "once: {interval}, {}, {:?}",
        rest > 0 && rest <= FAR,
        poll(fd, 0)
    );
    println!("too short a wait: {:?}", poll(fd, 1));
    let start = Instant::now();
    set(fd, 0, times(0, 30 * MS));
    println!("long enough: {:?}", poll(fd, 10_000));
    println!("on time: {}", start.elapsed() >= Duration::from_millis(30));
    println!("over: {:?}, rang {}", left(fd), read(fd));
    println!("not again: {:?}", poll(fd, 40));

    // `read` waits too.
    set(fd, 0, times(0, 10 * MS));
    println!("rang {}", read(fd));

    // Turned off, and what it was.
    set(fd, 0, times(5 * SEC, FAR));
    let mut old = times(9, 9);
    let off = times(0, 0);
    show!("off", SET, fd, 0, at(&off), old.as_mut_ptr() as usize);
    println!(
        "it was {:?}, {}",
        &old[..2],
        old[2] <= 1000 && old[2..] != [0; 2]
    );
    println!("now {:?} {:?}", left(fd), poll(fd, 5));

    // What it rang before counts no more.
    set(fd, 0, times(0, MS));
    sleep(5);
    set(fd, 0, times(0, FAR));
    println!("set again: {:?}", poll(fd, 0));
    show!("close", CLOSE, fd);
}

fn often() {
    let fd = create(BOOT, NONBLOCK);
    set(fd, 0, times(10 * MS, 20 * MS));
    sleep(55);
    println!("again and again: {}", read(fd) >= 4);
    println!("the next: {:?}", poll(fd, 10_000));
    set(fd, 0, times(FAR, MS));
    println!("rang: {:?}, {}, {}", poll(fd, 10_000), read(fd), read(fd));
    let (interval, rest) = left(fd);
    println!("{interval}, {}", rest > 0 && rest <= FAR);
    show!("close", CLOSE, fd);
}

/// Times of the clock, some of which are over.
fn absolute() {
    for (clock, now) in [
        (REAL, SystemTime::now().duration_since(UNIX_EPOCH).unwrap()),
        (MONOTONIC, Duration::from_nanos(1)),
    ] {
        let now = now.as_nanos() as u64;
        let fd = create(clock, 0);
        set(fd, ABSOLUTE, times(0, now));
        println!("a time that is over: rang {}, {:?}", read(fd), left(fd));
        if clock == REAL {
            set(fd, ABSOLUTE | CANCEL_ON_SET, times(0, now + FAR));
            println!("far away: {:?}, {}", poll(fd, 0), left(fd).1 <= FAR);
            set(fd, ABSOLUTE, times(0, now + 60 * MS));
            println!("one to come: rang {}", read(fd));
            let later = SystemTime::now().duration_since(UNIX_EPOCH).unwrap();
            println!("on time: {}", later.as_nanos() as u64 >= now + 60 * MS);
        }
        show!("close", CLOSE, fd);
    }
}

fn epoll() {
    let ep = call(EPOLL_CREATE, [1, 0, 0, 0, 0, 0]) as usize;
    let fd = create(MONOTONIC, NONBLOCK);
    // Input, and only what is new.
    let mut event = [1u32 | 1 << 31, 7, 0];
    let place = event.as_mut_ptr() as usize;
    show!("watch", EPOLL_CTL, ep, 1, fd, place);
    show!("nothing yet", EPOLL_WAIT, ep, place, 1, 0);
    set(fd, 0, times(0, 10 * MS));
    show!("it rings", EPOLL_WAIT, ep, place, 1, 10_000);
    println!("{} {}", event[0], event[1]);
    show!("only once", EPOLL_WAIT, ep, place, 1, 20);
    // It was not read, and is set again.
    set(fd, 0, times(0, 10 * MS));
    show!("again", EPOLL_WAIT, ep, place, 1, 10_000);
    println!("rang {}", read(fd));
    show!("read", EPOLL_WAIT, ep, place, 1, 0);
    show!("close", CLOSE, fd);
    show!("close", CLOSE, ep);
}

/// Another thread and another program that have the same timer.
fn shared() {
    let fd = create(MONOTONIC, 0);
    let waits = std::thread::spawn(move || read(fd));
    sleep(20);
    set(fd, 0, times(0, 5 * MS));
    println!("set by another thread: rang {}", waits.join().unwrap());

    let child = call(FORK, [0; 6]);
    if child == 0 {
        set(fd, 0, times(0, 5 * MS));
        call(EXIT, [0; 6]);
    }
    println!("set by a child: rang {}", read(fd));
    let mut status = 0u32;
    let gone = call(
        WAIT4,
        [child as usize, &raw mut status as usize, 0, 0, 0, 0],
    );
    println!("{} {status}", gone == child);
}

fn main() {
    mistakes();
    once();
    often();
    absolute();
    epoll();
    shared();
}
