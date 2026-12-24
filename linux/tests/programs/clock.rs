// SPDX-License-Identifier: MIT OR Apache-2.0

//! The clock, once as the C library reads it, which should need no system call, and once with the system call. Both
//! are the same clock, on every processor.

#[allow(unused_macros)]
mod call;

use call::call;
use std::ffi::{c_int, c_ulong};
use std::thread;

unsafe extern "C" {
    fn clock_gettime(clock: c_int, time: *mut [i64; 2]) -> c_int;
    fn gettimeofday(time: *mut [i64; 2], zone: *mut u8) -> c_int;
    fn time(time: *mut i64) -> i64;
    fn getauxval(kind: c_ulong) -> c_ulong;
}

const CLOCK_GETTIME: usize = 228;
/// Where the functions that read the clock are.
const AT_SYSINFO_EHDR: c_ulong = 33;
const REALTIME: c_int = 0;
const MONOTONIC: c_int = 1;
/// How far the two ways may be apart for the time since 1970, which can be set, in nanoseconds.
const NEAR: i64 = 5_000_000;

fn ns([seconds, rest]: [i64; 2]) -> i64 {
    seconds * 1_000_000_000 + rest
}

fn library(clock: c_int) -> i64 {
    let mut time = [0; 2];
    // SAFETY: there is room for a `struct timespec`.
    assert_eq!(unsafe { clock_gettime(clock, &mut time) }, 0);
    assert!((0..1_000_000_000).contains(&time[1]));
    ns(time)
}

fn system(clock: c_int) -> i64 {
    let mut time = [0_i64; 2];
    assert_eq!(call(CLOCK_GETTIME, [clock as usize, time.as_mut_ptr() as usize, 0, 0, 0, 0]), 0);
    ns(time)
}

/// Whether the C library's time is always between two of the system's.
fn agrees() -> bool {
    (0..3000).all(|_| {
        let (before, ours, after) = (system(MONOTONIC), library(MONOTONIC), system(MONOTONIC));
        before <= ours && ours <= after
    })
}

fn main() {
    // SAFETY: it only looks at what the program got.
    println!("functions: {}", unsafe { getauxval(AT_SYSINFO_EHDR) } != 0);

    let threads: Vec<_> = (0..4).map(|_| thread::spawn(agrees)).collect();
    let agree = threads.into_iter().all(|thread| thread.join().unwrap());
    println!("monotonic: {agree}");

    let near = (0..3000).all(|_| {
        let (before, ours, after) = (system(REALTIME), library(REALTIME), system(REALTIME));
        before - NEAR <= ours && ours <= after + NEAR
    });
    println!("since 1970: {near}");

    let mut last = 0;
    let forward = (0..100_000).all(|_| {
        let now = library(REALTIME);
        core::mem::replace(&mut last, now) <= now
    });
    println!("forward: {forward}");

    let start = library(REALTIME);
    let (mut micro, mut seconds) = ([0; 2], 0);
    // SAFETY: there is room for a `struct timeval` and a `time_t`, and nobody asks for a time zone.
    let same = unsafe { gettimeofday(&mut micro, std::ptr::null_mut()) == 0 && time(&mut seconds) == seconds };
    let micro = micro[0] * 1_000_000 + micro[1];
    // On Linux `time` is a few milliseconds late, so a new second may not have begun there.
    let near = micro >= start / 1000 && micro - start / 1000 < 1_000_000 && (-1..2).contains(&(seconds - start / 1_000_000_000));
    println!("others: {same} {near}");

    for clock in [2, 3, 4, 5, 6, 7, 99, -1] {
        let mut time = [-1; 2];
        // SAFETY: as above.
        let result = unsafe { clock_gettime(clock, &mut time) };
        println!("clock {clock}: {result} {}", time[0] >= 0);
    }
}
