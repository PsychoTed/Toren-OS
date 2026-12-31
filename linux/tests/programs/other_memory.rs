// SPDX-License-Identifier: MIT OR Apache-2.0

//! The memory of another program: `process_vm_readv` and `process_vm_writev`. With `toren` as its argument it also shows
//! what a Linux without Yama allows.

#[macro_use]
mod call;

use call::call;
use std::sync::atomic::{AtomicU32, Ordering::SeqCst};

const READ: usize = 0;
const WRITE: usize = 1;
const MMAP: usize = 9;
const MPROTECT: usize = 10;
const MUNMAP: usize = 11;
const SIGACTION: usize = 13;
const PIPE: usize = 22;
const NANOSLEEP: usize = 35;
const GETPID: usize = 39;
const FORK: usize = 57;
const EXIT: usize = 60;
const WAIT4: usize = 61;
const KILL: usize = 62;
const PRCTL: usize = 157;
const READV: usize = 310;
const WRITEV: usize = 311;

const DUMPABLE: usize = 4;
const LET_IN: usize = 0x5961_6d61;
const PAGE: usize = 4096;
const SIGUSR1: usize = 10;

static HEARD: AtomicU32 = AtomicU32::new(0);

fn map(pages: usize) -> usize {
    let at = call(MMAP, [0, pages * PAGE, 3, 0x22, usize::MAX, 0]);
    assert!(at > 0);
    at as usize
}

fn set(at: usize, bytes: &[u8]) {
    // SAFETY: the callers pass addresses in their own mappings.
    unsafe { std::ptr::copy(bytes.as_ptr(), at as *mut u8, bytes.len()) };
}

fn word(at: usize) -> &'static AtomicU32 {
    // SAFETY: as in `set`, and they are never unmapped.
    unsafe { &*(at as *const AtomicU32) }
}

fn pid() -> usize {
    call(GETPID, [0; 6]) as usize
}

/// A pipe on which one program lets another go on.
struct Turn([u32; 2]);

impl Turn {
    fn new() -> Turn {
        let mut ends = [0u32; 2];
        call(PIPE, [ends.as_mut_ptr() as usize, 0, 0, 0, 0, 0]);
        Turn(ends)
    }

    fn give(&self) {
        call(WRITE, [self.0[1] as usize, b"x".as_ptr() as usize, 1, 0, 0, 0]);
    }

    fn wait(&self) {
        let mut byte = 0u8;
        let at = &raw mut byte as usize;
        assert_eq!(call(READ, [self.0[0] as usize, at, 1, 0, 0, 0]), 1);
    }
}

fn fork(child: impl FnOnce() -> usize) -> usize {
    match call(FORK, [0; 6]) {
        0 => {
            call(EXIT, [child(), 0, 0, 0, 0, 0]);
            unreachable!()
        }
        pid => pid as usize,
    }
}

fn ended(pid: usize) -> i32 {
    let mut status = 0i32;
    call(WAIT4, [pid, &raw mut status as usize, 0, 0, 0, 0]);
    status
}

/// One of the two calls, with these places here and there.
fn move_all(number: usize, pid: usize, here: &[[usize; 2]], there: &[[usize; 2]]) -> isize {
    let [near, far] = [here, there].map(|table| table.as_ptr() as usize);
    call(number, [pid, near, here.len(), far, there.len(), 0])
}

fn read(pid: usize, at: usize, len: usize) -> (isize, Vec<u8>) {
    let mut bytes = vec![0u8; len];
    let n = move_all(READV, pid, &[[bytes.as_mut_ptr() as usize, len]], &[[at, len]]);
    bytes.truncate(n.max(0) as usize);
    (n, bytes)
}

fn write(pid: usize, at: usize, bytes: &[u8]) -> isize {
    move_all(WRITEV, pid, &[[bytes.as_ptr() as usize, bytes.len()]], &[[at, bytes.len()]])
}

fn places(at: usize) {
    set(at, b"of the parent");
    let (ready, go) = (Turn::new(), Turn::new());
    let child = fork(|| {
        set(at, b"of the child!");
        set(at + PAGE, b"here too");
        call(MPROTECT, [at + PAGE, PAGE, 1, 0, 0, 0]);
        call(MPROTECT, [at + 2 * PAGE, PAGE, 0, 0, 0, 0]);
        call(MUNMAP, [at + 4 * PAGE, PAGE, 0, 0, 0, 0]);
        ready.give();
        // It waits in a call, or it runs: that is the same to the one who asks.
        go.wait();
        while word(at + 64).load(SeqCst) != 7 {}
        (word(at + 68).load(SeqCst) + word(at + 3 * PAGE - 4 + PAGE).load(SeqCst)) as usize
    });
    ready.wait();
    let text = |(n, bytes): (isize, Vec<u8>)| format!("{n} {}", String::from_utf8_lossy(&bytes));
    println!("read: {}", text(read(child, at, 13)));
    println!("where it may only read: {}", text(read(child, at + PAGE, 8)));
    println!("  write: {}", write(child, at + PAGE, b"no"));
    println!("no access: {}", text(read(child, at + 2 * PAGE, 8)));
    println!("nothing: {} {}", text(read(child, at + 4 * PAGE, 8)), write(child, at + 4 * PAGE, b"no"));
    println!("up to there: {}", read(child, at, 3 * PAGE).0);
    println!("  write: {}", write(child, at + 3 * PAGE + 100, &[1; PAGE]));
    println!("the kernel's: {}", text(read(child, usize::MAX - 100, 8)));
    println!("code: {}", write(child, places as *const () as usize, b"no"));
    println!("to nowhere: {}", move_all(READV, child, &[[at + 4 * PAGE + 8, 0], [8, 8]], &[[at, 8]]));

    let (mut a, mut b) = ([0u8; 5], [0u8; 9]);
    let here = [[a.as_mut_ptr() as usize, 5], [0, 0], [b.as_mut_ptr() as usize, 9]];
    let there = [[at + 7, 6], [at + PAGE, 5], [at + PAGE + 5, 100]];
    println!("in pieces: {}", move_all(READV, child, &here, &there));
    println!("  {}{}", String::from_utf8_lossy(&a), String::from_utf8_lossy(&b));

    println!("mine is as it was: {}", text(read(pid(), at, 13)));
    println!("write: {}", write(child, at + 68, &5u32.to_le_bytes()));
    println!("write: {}", write(child, at + 4 * PAGE - 4, &6u32.to_le_bytes()));
    go.give();
    println!("while it runs: {}", text(read(child, at, 13)));
    println!("write: {}", write(child, at + 64, &7u32.to_le_bytes()));
    println!("it ended with {:x}", ended(child));
    println!("gone: {}", text(read(child, at, 13)));
}

fn arguments(at: usize) {
    let own = [[at, 8]];
    let table = own.as_ptr() as usize;
    show!("flags", READV, pid(), table, 1, table, 1, 1);
    show!("no table", READV, pid(), 8, 1, table, 1);
    show!("no other table", READV, pid(), table, 1, 8, 1);
    show!("too many", READV, pid(), table, 1025, table, 1);
    show!("nothing here", READV, 0x3FFF_FFF0, table, 0, table, 1);
    show!("nothing there", READV, pid(), table, 1, table, 0);
    show!("nobody", READV, 0x3FFF_FFF0, table, 1, table, 1);
}

/// More than fits in one message, of which most was never touched.
fn much(at: usize, pages: usize) {
    let ready = Turn::new();
    let child = fork(|| {
        for page in (0..pages).step_by(7) {
            word(at + page * PAGE + 40).store(page as u32 + 1, SeqCst);
        }
        ready.give();
        loop {
            std::hint::spin_loop();
        }
    });
    ready.wait();
    let (n, bytes) = read(child, at, pages * PAGE);
    let right = (0..pages).all(|page| {
        let there = &bytes[page * PAGE + 40..][..4];
        there == (if page % 7 == 0 { page as u32 + 1 } else { 0 }).to_le_bytes()
    });
    println!("much: {n} {right}");
    println!("  write: {}", write(child, at, &vec![3; pages * PAGE]));
    let (n, bytes) = read(child, at, pages * PAGE);
    println!("  {n} {}", bytes.iter().all(|byte| *byte == 3));
    call(KILL, [child, 9, 0, 0, 0, 0]);
    ended(child);
}

extern "C" fn hear(_: i32) {
    HEARD.fetch_add(1, SeqCst);
}

#[cfg(target_arch = "x86_64")]
std::arch::global_asm!(".globl go_back", "go_back:", "mov eax, 15", "syscall");

unsafe extern "C" {
    fn go_back();
}

/// Signals that arrive meanwhile are handled, and nothing gets lost.
fn with_signals(at: usize) {
    let handler = hear as extern "C" fn(i32) as usize;
    // Without `SA_RESTART`.
    let action = [handler, 0x0400_0000, go_back as *const () as usize, 0];
    call(SIGACTION, [SIGUSR1, action.as_ptr() as usize, 0, 8, 0, 0]);
    let parent = pid();
    set(at, b"steady");
    let pause = [0usize, 200_000];
    let child = fork(|| loop {
        call(KILL, [parent, SIGUSR1, 0, 0, 0, 0]);
        call(NANOSLEEP, [pause.as_ptr() as usize, 0, 0, 0, 0, 0]);
    });
    let mut wrong = 0;
    let mut turns = 0;
    while turns < 200 || HEARD.load(SeqCst) < 9 {
        wrong += u32::from(read(child, at, 6) != (6, b"steady".to_vec()));
        turns += 1;
    }
    println!("with signals: {wrong} wrong");
    call(KILL, [child, 9, 0, 0, 0, 0]);
    ended(child);
}

/// Both want something of each other at the same time.
fn each_other(at: usize) {
    set(at, b"both");
    let (ready, go) = (Turn::new(), Turn::new());
    call(PRCTL, [LET_IN, usize::MAX, 0, 0, 0, 0]);
    let parent = pid();
    let child = fork(|| {
        call(PRCTL, [LET_IN, usize::MAX, 0, 0, 0, 0]);
        ready.give();
        let wrong = (0..300).filter(|_| read(parent, at, 4).1 != b"both").count();
        // The other one is not done.
        go.wait();
        wrong.min(99)
    });
    ready.wait();
    let wrong = (0..100).filter(|_| read(child, at, 4).1 != b"both").count();
    go.give();
    println!("each other: {wrong} wrong, {:x}", ended(child));
    call(PRCTL, [LET_IN, 0, 0, 0, 0, 0]);
}

fn who_may(at: usize, only_toren: bool) {
    set(at, b"mine");
    let (ready, go) = (Turn::new(), Turn::new());
    let parent = pid();
    let locked = fork(|| {
        show!("hide", PRCTL, DUMPABLE, 0);
        ready.give();
        go.wait();
        0
    });
    ready.wait();
    println!("one that hides: {:?} {}", read(locked, at, 4), write(locked, at, b"x"));
    go.give();
    ended(locked);

    // It lets its parent in and all that this one starts, so also its brother.
    let brother = fork(|| {
        call(PRCTL, [LET_IN, parent, 0, 0, 0, 0]);
        ready.give();
        go.wait();
        0
    });
    ready.wait();
    let other = fork(|| {
        println!("its brother: {:?}", read(brother, at, 4));
        0
    });
    ended(other);
    go.give();
    ended(brother);

    if only_toren {
        let child = fork(|| {
            println!("its parent: {:?} {}", read(parent, at, 4), write(parent, at, b"x"));
            0
        });
        ended(child);
        let nobody = call(PRCTL, [LET_IN, 0x3FFF_FFF0, 0, 0, 0, 0]);
        println!("let in nobody: {nobody}");
    }
}

fn main() {
    let only_toren = std::env::args().nth(1).is_some_and(|arg| arg == "toren");
    arguments(map(1));
    places(map(5));
    much(map(400), 400);
    with_signals(map(1));
    each_other(map(1));
    who_may(map(1), only_toren);
}
