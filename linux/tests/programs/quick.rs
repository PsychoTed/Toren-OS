// SPDX-License-Identifier: MIT OR Apache-2.0

//! Calls that a host may answer without looking at what the other threads do (`rt_sigprocmask`, `getrusage` and
//! `sched_yield`), while the others send signals and take memory away. With an argument that says how many
//! times, there are pauses.

mod call;

use call::call;
use std::hint::spin_loop;
use std::sync::atomic::{AtomicBool, AtomicU32, AtomicUsize, Ordering::SeqCst};
use std::time::{Duration, Instant};

const MMAP: usize = 9;
const MPROTECT: usize = 10;
const MUNMAP: usize = 11;
const SIGACTION: usize = 13;
const SIGPROCMASK: usize = 14;
const YIELD: usize = 24;
const GETPID: usize = 39;
const FORK: usize = 57;
const EXIT: usize = 60;
const WAIT4: usize = 61;
const GETRUSAGE: usize = 98;
const GETTID: usize = 186;
const TGKILL: usize = 234;

const BLOCK: usize = 0;
const UNBLOCK: usize = 1;
const SETMASK: usize = 2;

const EFAULT: isize = -14;
const EINVAL: isize = -22;
const PAGE: usize = 4096;
const SIGUSR1: usize = 10;
const SET: u64 = 1 << (SIGUSR1 - 1);
const THREADS: usize = 3;
const LONG: Duration = Duration::from_secs(20);

static HEARD: [AtomicU32; THREADS] = [const { AtomicU32::new(0) }; THREADS];
static IDS: [AtomicUsize; THREADS] = [const { AtomicUsize::new(0) }; THREADS];
static BLOCKED: [AtomicBool; THREADS] = [const { AtomicBool::new(false) }; THREADS];
static WRONG: AtomicU32 = AtomicU32::new(0);
static SLOWLY: AtomicBool = AtomicBool::new(false);
static DONE: AtomicBool = AtomicBool::new(false);

fn change(how: usize, set: Option<&u64>, old: Option<&mut u64>) -> isize {
    let set = set.map_or(0, |set| set as *const u64 as usize);
    let old = old.map_or(0, |old| old as *mut u64 as usize);
    call(SIGPROCMASK, [how, set, old, 8, 0, 0])
}

/// The host of the tests looks at one thread at a time, and finds the others only while this one sleeps. Everywhere else
/// the threads get no pause.
fn pause() {
    if SLOWLY.load(SeqCst) {
        std::thread::sleep(Duration::from_millis(1));
    }
}

/// The mask that the calling thread has now.
fn mask() -> u64 {
    let mut old = !0;
    assert_eq!(change(SETMASK, None, Some(&mut old)), 0);
    old
}

fn own() -> Option<usize> {
    let id = call(GETTID, [0; 6]) as usize;
    IDS.iter().position(|other| other.load(SeqCst) == id)
}

extern "C" fn heard(_: i32) {
    let Some(i) = own() else { return };
    if BLOCKED[i].load(SeqCst) {
        WRONG.fetch_add(1, SeqCst);
    }
    HEARD[i].fetch_add(1, SeqCst);
}

core::arch::global_asm!(
    ".globl quick_restore",
    "quick_restore:",
    "mov eax, 15",
    "syscall"
);

unsafe extern "C" {
    fn quick_restore();
}

fn handle() {
    const RESTORER: usize = 0x0400_0000;
    const RESTART: usize = 0x1000_0000;
    let function = heard as *const () as usize;
    let action = [function, RESTORER | RESTART, quick_restore as *const () as usize, 0];
    let at = action.as_ptr() as usize;
    assert_eq!(call(SIGACTION, [SIGUSR1, at, 0, 8, 0, 0]), 0);
}

/// One thread after the other gets signals, and does nothing but block and unblock them. The one that sends them makes no
/// call while it waits, so nobody else reminds the thread of a signal.
fn signals(rounds: u32) {
    DONE.store(false, SeqCst);
    let run = |i: usize| {
        IDS[i].store(call(GETTID, [0; 6]) as usize, SeqCst);
        let mut turns = 0u32;
        while !DONE.load(SeqCst) {
            let (mut before, mut between) = (0, 0);
            let mut ok = change(BLOCK, Some(&SET), Some(&mut before)) == 0;
            BLOCKED[i].store(true, SeqCst);
            ok &= mask() == SET;
            if turns % 16 == 0 {
                ok &= call(YIELD, [0; 6]) == 0;
            }
            BLOCKED[i].store(false, SeqCst);
            ok &= change(UNBLOCK, Some(&SET), Some(&mut between)) == 0;
            if !ok || (before, between) != (0, SET) {
                WRONG.fetch_add(1, SeqCst);
            }
            turns = turns.wrapping_add(1);
            pause();
        }
    };
    let lost = std::thread::scope(|scope| {
        for i in 0..THREADS {
            scope.spawn(move || run(i));
        }
        while IDS.iter().any(|id| id.load(SeqCst) == 0) {
            std::thread::sleep(Duration::from_millis(1));
        }
        let pid = call(GETPID, [0; 6]) as usize;
        let mut lost = 0;
        for round in 1..=rounds {
            for (id, heard) in IDS.iter().zip(&HEARD) {
                assert_eq!(call(TGKILL, [pid, id.load(SeqCst), SIGUSR1, 0, 0, 0]), 0);
                let start = Instant::now();
                while heard.load(SeqCst) < round && start.elapsed() < LONG {
                    spin_loop();
                }
                lost += u32::from(heard.load(SeqCst) != round);
            }
            if lost > 0 {
                break;
            }
        }
        DONE.store(true, SeqCst);
        lost
    });
    println!("signals lost: {lost}, wrong: {}", WRONG.load(SeqCst));
}

/// A thread uses a page for its calls that another one takes away and puts back.
fn memory(rounds: u32) {
    let at = call(MMAP, [0, PAGE, 3, 0x22, usize::MAX, 0]) as usize;
    DONE.store(false, SeqCst);
    let used = || {
        let mut answers = [0u32; 3];
        while !DONE.load(SeqCst) {
            for answer in [
                call(SIGPROCMASK, [SETMASK, 0, at + 8, 8, 0, 0]),
                call(SIGPROCMASK, [BLOCK, at + 16, 0, 8, 0, 0]),
                call(GETRUSAGE, [0, at + 1024, 0, 0, 0, 0]),
            ] {
                answers[match answer {
                    0 => 0,
                    EFAULT => 1,
                    _ => 2,
                }] += 1;
            }
            pause();
        }
        answers
    };
    let answers = std::thread::scope(|scope| {
        let threads = [(); 2].map(|()| scope.spawn(used));
        for i in 0..rounds * 4 {
            match i % 3 {
                0 => {
                    assert_eq!(call(MUNMAP, [at, PAGE, 0, 0, 0, 0]), 0);
                    let again = call(MMAP, [at, PAGE, 3, 0x32, usize::MAX, 0]);
                    assert_eq!(again as usize, at);
                }
                access => {
                    assert_eq!(call(MPROTECT, [at, PAGE, access as usize - 1, 0, 0, 0]), 0);
                    assert_eq!(call(MPROTECT, [at, PAGE, 3, 0, 0, 0]), 0);
                }
            }
            // Long enough for some calls with the page there.
            let start = Instant::now();
            while start.elapsed() < Duration::from_micros(200) {
                spin_loop();
            }
        }
        DONE.store(true, SeqCst);
        threads.map(|thread| thread.join().unwrap())
    });
    println!("other answers: {}", answers[0][2] + answers[1][2]);
    println!("some worked: {}", answers.iter().all(|all| all[0] > 0));
}

fn main() {
    // Twice each: a host may know better the second time.
    for _ in 0..2 {
        let (all, mut old) = (!0u64, 0);
        println!("block all: {}", change(BLOCK, Some(&all), Some(&mut old)));
        println!("before {old:x}, now {:x}", mask());
        println!("unblock: {}", change(UNBLOCK, Some(&SET), None));
        println!("now {:x}", mask());
        println!("set: {}", change(SETMASK, Some(&old), None));
        println!("no such way: {}", change(7, Some(&all), None) == EINVAL);
        println!("only asked: {}", change(7, None, Some(&mut old)));
        println!("nowhere: {}", call(SIGPROCMASK, [0, 8, 0, 8, 0, 0]) == EFAULT);
        println!("a wrong size: {}", call(SIGPROCMASK, [0, 0, 0, 4, 0, 0]) == EINVAL);
        let mut usage = [!0u64; 18];
        let at = usage.as_mut_ptr() as usize;
        for who in [0, 1, usize::MAX, 9] {
            println!("usage of {}: {}", who as isize, call(GETRUSAGE, [who, at, 0, 0, 0, 0]));
        }
        println!("a time: {}", usage[1] < 1_000_000);
        println!("yield: {}", call(YIELD, [0; 6]));
    }
    handle();
    let rounds = std::env::args().nth(1).and_then(|n| n.parse().ok());
    SLOWLY.store(rounds.is_some(), SeqCst);
    let rounds = rounds.unwrap_or(100);
    signals(rounds);
    memory(rounds);
    // A child has a mask of its own.
    assert_eq!(change(BLOCK, Some(&SET), None), 0);
    let child = call(FORK, [0; 6]);
    if child == 0 {
        let same = mask() == SET;
        let changed = change(SETMASK, Some(&0), None) == 0 && mask() == 0;
        call(EXIT, [usize::from(same && changed), 0, 0, 0, 0, 0]);
    }
    let mut status = 0u32;
    let at = &raw mut status as usize;
    assert_eq!(call(WAIT4, [child as usize, at, 0, 0, 0, 0]), child);
    println!("child: {}, still {:x}", status >> 8, mask());
}
