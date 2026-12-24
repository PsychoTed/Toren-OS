// SPDX-License-Identifier: MIT OR Apache-2.0

//! Stops programs and continues them, with signals and with a terminal, as a shell does with its jobs.

// The system reads and writes what the compiler does not see.
#![allow(unused_assignments)]

#[macro_use]
mod call;

use call::call;
use std::sync::atomic::{AtomicU32, Ordering};

const READ: usize = 0;
const WRITE: usize = 1;
const OPEN: usize = 2;
const MMAP: usize = 9;
const IOCTL: usize = 16;
const PIPE: usize = 22;
const PAUSE: usize = 34;
const GETPID: usize = 39;
const FORK: usize = 57;
const WAIT4: usize = 61;
const KILL: usize = 62;
const SETPGID: usize = 109;
const GETPPID: usize = 110;
const SETSID: usize = 112;
const EXIT_GROUP: usize = 231;
const WAITID: usize = 247;

const HUP: usize = 1;
const KILLED: usize = 9;
const TERM: usize = 15;
const CHLD: usize = 17;
const CONT: usize = 18;
const STOP: usize = 19;
const TSTP: usize = 20;
const TTIN: usize = 21;
const TTOU: usize = 22;

const NOHANG: usize = 1;
const UNTRACED: usize = 2;
const EXITED: usize = 4;
const CONTINUED: usize = 8;
const NOWAIT: usize = 0x100_0000;

const TCGETS: usize = 0x5401;
const TCSETS: usize = 0x5402;
const TIOCGPGRP: usize = 0x540F;
const TIOCSPGRP: usize = 0x5410;
const TIOCGPTN: usize = 0x8004_5430;
const TIOCSPTLCK: usize = 0x4004_5431;
const TOSTOP: u32 = 0o400;

const IGNORE: usize = 1;
const RESTART: i32 = 0x1000_0000;
const NO_STOPS: i32 = 1;

static SEEN: [AtomicU32; 32] = [const { AtomicU32::new(0) }; 32];

#[repr(C)]
struct Action {
    handler: usize,
    mask: [u64; 16],
    flags: i32,
    restorer: usize,
}

unsafe extern "C" {
    fn sigaction(number: i32, new: *const Action, old: *mut Action) -> i32;
}

extern "C" fn note(number: i32) {
    SEEN[number as usize].fetch_add(1, Ordering::SeqCst);
}

fn seen(number: usize) -> u32 {
    SEEN[number].swap(0, Ordering::SeqCst)
}

fn handle(number: usize, handler: usize, flags: i32) {
    let action = Action { handler, mask: [0; 16], flags, restorer: 0 };
    // SAFETY: the handler only counts.
    assert_eq!(unsafe { sigaction(number as i32, &raw const action, std::ptr::null_mut()) }, 0);
}

fn count(number: usize, flags: i32) {
    handle(number, note as extern "C" fn(i32) as usize, flags);
}

/// A child in a group of its own.
fn job(child: impl FnOnce() -> usize) -> usize {
    match call(FORK, [0; 6]) {
        0 => {
            call(SETPGID, [0; 6]);
            call(EXIT_GROUP, [child(), 0, 0, 0, 0, 0]);
            unreachable!()
        }
        pid => {
            // Whoever is first.
            call(SETPGID, [pid as usize, pid as usize, 0, 0, 0, 0]);
            pid as usize
        }
    }
}

fn pause() -> usize {
    -call(PAUSE, [0; 6]) as usize
}

fn myself() -> usize {
    call(GETPID, [0; 6]) as usize
}

fn kill(pid: usize, signal: usize) {
    assert_eq!(call(KILL, [pid, signal, 0, 0, 0, 0]), 0);
}

/// Wait with `waitid` and print what it says.
fn news(what: &str, pid: usize, options: usize) {
    let mut info = [-1i32; 32];
    let result = call(WAITID, [1, pid, info.as_mut_ptr() as usize, options, 0, 0]);
    let same = info[4] as usize == pid;
    println!("{what}: {result} {:?} {same} {}", &info[..3], info[6]);
}

/// Wait with `wait4` and print what it says.
fn status(what: &str, pid: usize, options: usize) {
    let mut status = -1i32;
    let result = call(WAIT4, [pid, &raw mut status as usize, options, 0, 0, 0]);
    println!("{what}: {} {status:#x}", if result as usize == pid { 1 } else { result });
}

fn pipe() -> [usize; 2] {
    let mut ends = [0i32; 2];
    assert_eq!(call(PIPE, [ends.as_mut_ptr() as usize, 0, 0, 0, 0, 0]), 0);
    ends.map(|end| end as usize)
}

fn write(fd: usize, text: &[u8]) -> isize {
    call(WRITE, [fd, text.as_ptr() as usize, text.len(), 0, 0, 0])
}

fn read(fd: usize) -> String {
    let mut buf = [0u8; 256];
    let n = call(READ, [fd, buf.as_mut_ptr() as usize, buf.len(), 0, 0, 0]);
    usize::try_from(n).map_or(format!("{n}"), |n| buf[..n].escape_ascii().to_string())
}

/// What was written with several calls may also come in several pieces.
fn read_until(fd: usize, end: &str) -> String {
    let mut text = String::new();
    while !text.ends_with(end) {
        text += &read(fd);
    }
    text
}

fn signals() {
    let a = job(pause);
    news("still running", a, UNTRACED | CONTINUED | NOHANG);
    for signal in [TSTP, STOP, TTIN, TTOU] {
        kill(a, signal);
        news("look at it", a, UNTRACED | NOWAIT);
        news("stopped", a, UNTRACED | EXITED);
        news("only once", a, UNTRACED | NOHANG);
        kill(a, signal);
        kill(a, CONT);
        news("continued", a, CONTINUED);
        news("only once", a, CONTINUED | NOHANG);
        // It cancelled the one before.
        news("not stopped", a, UNTRACED | NOHANG);
    }
    kill(a, STOP);
    status("not asked for", a, NOHANG);
    status("stopped", a, UNTRACED);
    kill(a, CONT);
    status("continued", a, CONTINUED);
    kill(a, STOP);
    status("stopped", a, UNTRACED);
    kill(a, KILLED);
    status("ended", a, 0);

    let b = job(|| {
        kill(myself(), STOP);
        7
    });
    news("stops itself", b, UNTRACED);
    kill(b, TERM);
    news("waits with other signals", b, EXITED | NOHANG);
    kill(b, CONT);
    news("ended", b, EXITED);

    let c = job(|| {
        count(TSTP, 0);
        count(CONT, 0);
        let result = pause();
        kill(myself(), STOP);
        result + 100 * seen(TSTP) as usize + 10 * seen(CONT) as usize
    });
    // Until it has its handlers.
    news("stopped", c, UNTRACED | NOHANG);
    std::thread::sleep(std::time::Duration::from_millis(100));
    kill(c, TSTP);
    news("its own handler", c, UNTRACED);
    kill(c, CONT);
    news("ended", c, EXITED);

    // Nobody in this session watches over the first group: only one signal stops a program there.
    let d = call(FORK, [0; 6]) as usize;
    if d == 0 {
        for signal in [TSTP, TTIN, TTOU] {
            kill(myself(), signal);
        }
        kill(myself(), STOP);
        call(EXIT_GROUP, [3, 0, 0, 0, 0, 0]);
    }
    news("without a parent that watches", d, UNTRACED);
    kill(d, CONT);
    news("ended", d, EXITED);
}

fn waits() {
    let [from, to] = pipe();
    let [heard, tell] = pipe();
    let reader = job(|| {
        write(tell, b"ready");
        let text = read(from);
        write(tell, text.as_bytes());
        0
    });
    println!("{}", read(heard));
    kill(reader, STOP);
    news("stopped", reader, UNTRACED);
    write(to, b"for you");
    std::thread::sleep(std::time::Duration::from_millis(30));
    println!("bytes that it left: {}", {
        let mut n = 0i32;
        call(IOCTL, [from, 0x541B, &raw mut n as usize, 0, 0, 0]);
        n
    });
    kill(reader, CONT);
    println!("goes on to read: {}", read(heard));
    news("ended", reader, EXITED);

    // Two threads that count.
    let shared = call(MMAP, [0, 4096, 3, 0x21, usize::MAX, 0]) as usize;
    // SAFETY: the page stays, and starts with zeroes.
    let counts = unsafe { &*(shared as *const [AtomicU32; 2]) };
    let busy = job(|| {
        std::thread::spawn(|| loop {
            counts[0].fetch_add(1, Ordering::Relaxed);
        });
        loop {
            counts[1].fetch_add(1, Ordering::Relaxed);
        }
    });
    let now = || counts.each_ref().map(|count| count.load(Ordering::Relaxed));
    while now().contains(&0) {
        std::thread::yield_now();
    }
    kill(busy, STOP);
    news("stopped", busy, UNTRACED);
    // The other thread needs a moment.
    std::thread::sleep(std::time::Duration::from_millis(50));
    let before = now();
    std::thread::sleep(std::time::Duration::from_millis(50));
    println!("both stand still: {}", before == now());
    kill(busy, CONT);
    news("continued", busy, CONTINUED);
    while now().iter().zip(before).any(|(now, before)| *now == before) {
        std::thread::yield_now();
    }
    kill(busy, KILLED);
    news("ended", busy, EXITED);
}

fn parents() {
    for flags in [RESTART, RESTART | NO_STOPS] {
        count(CHLD, flags);
        let a = job(pause);
        kill(a, STOP);
        news("stopped", a, UNTRACED);
        let stopped = seen(CHLD);
        kill(a, CONT);
        news("continued", a, CONTINUED);
        // Linux tells it a little later.
        std::thread::sleep(std::time::Duration::from_millis(30));
        let continued = seen(CHLD);
        kill(a, KILLED);
        news("ended", a, EXITED);
        println!("told {stopped} {continued} {}", seen(CHLD));
    }
    handle(CHLD, 0, 0);

    // A program that has stopped, and whose parent ends.
    let [from, to] = pipe();
    let a = job(|| {
        let b = job(|| {
            count(HUP, 0);
            count(CONT, 0);
            kill(myself(), STOP);
            let text = format!("hangup {} continued {}", seen(HUP), seen(CONT));
            write(to, text.as_bytes());
            0
        });
        news("stopped", b, UNTRACED);
        0
    });
    news("the parent ends", a, EXITED);
    println!("{}", read(from));
}

fn ioctl(fd: usize, request: usize, arg: usize) -> isize {
    call(IOCTL, [fd, request, arg, 0, 0, 0])
}

fn front(fd: usize, group: usize) -> isize {
    let group = group as u32;
    ioctl(fd, TIOCSPGRP, &raw const group as usize)
}

fn terminals() {
    let screen = call(OPEN, [c"/dev/ptmx".as_ptr() as usize, 0o402, 0, 0, 0, 0]) as usize;
    let mut number = 0u32;
    ioctl(screen, TIOCGPTN, &raw mut number as usize);
    let unlocked = 0u32;
    ioctl(screen, TIOCSPTLCK, &raw const unlocked as usize);
    let path = format!("/dev/pts/{number}\0");
    // The terminal of this session.
    let own = call(OPEN, [path.as_ptr() as usize, 2, 0, 0, 0, 0]) as usize;
    let mut group = 0u32;
    ioctl(own, TIOCGPGRP, &raw mut group as usize);
    println!("in front: {}", group as usize == myself());

    let [from, to] = pipe();
    let a = job(|| {
        let text = read(own);
        write(to, text.as_bytes());
        pause()
    });
    news("reads in the background", a, UNTRACED);
    println!("to the front: {}", front(own, a));
    write(screen, b"hello\n");
    kill(a, CONT);
    println!("{}", read(from));
    println!("{}", read(screen));
    write(screen, b"\x1a");
    news("Ctrl+Z", a, UNTRACED);

    // This program is not in front now.
    handle(TTOU, IGNORE, 0);
    println!("back again: {}", front(own, myself()));
    handle(TTOU, 0, 0);
    kill(a, KILLED);
    news("ended", a, EXITED);

    let b = job(|| {
        handle(TTIN, IGNORE, 0);
        let text = read(own);
        write(to, format!("ignored: {text}").as_bytes());
        count(TTIN, 0);
        let text = read(own);
        write(to, format!(" handled: {text} {}", seen(TTIN)).as_bytes());
        // Everybody may write, until the terminal says otherwise.
        write(own, b"free ");
        write(to, b".");
        let mut settings = [0u32; 9];
        ioctl(own, TCGETS, settings.as_mut_ptr() as usize);
        settings[3] |= TOSTOP;
        let result = ioctl(own, TCSETS, settings.as_ptr() as usize);
        write(to, format!("changed: {result}").as_bytes());
        write(own, b"stopped");
        0
    });
    news("changes the settings", b, UNTRACED);
    println!("{}", read(from));
    kill(b, CONT);
    news("again", b, UNTRACED);
    front(own, b);
    kill(b, CONT);
    news("ended", b, EXITED);
    println!("{}", read(from));
    println!("{}", read_until(screen, "stopped"));
    handle(TTOU, IGNORE, 0);
    front(own, myself());
    handle(TTOU, 0, 0);

    let c = job(|| {
        write(to, format!("{}", front(own, myself())).as_bytes());
        0
    });
    news("goes to the front itself", c, UNTRACED);
    kill(c, CONT);
    news("still not", c, UNTRACED);
    kill(c, KILLED);
    news("ended", c, EXITED);

    // Nobody watches over a group whose parent is gone.
    let d = job(|| {
        let parent = myself();
        job(|| {
            while call(GETPPID, [0; 6]) as usize == parent {
                std::thread::yield_now();
            }
            write(to, format!("nobody watches: {}", read(own)).as_bytes());
            0
        });
        0
    });
    news("ended", d, EXITED);
    println!("{}", read(from));
}

fn main() {
    // What is in a session of its own does not depend on who started this.
    let session = call(FORK, [0; 6]) as usize;
    if session == 0 {
        call(SETSID, [0; 6]);
        signals();
        waits();
        parents();
        terminals();
        call(EXIT_GROUP, [0; 6]);
    }
    status("session", session, 0);
    // Nothing is left that could stop.
    show!("no children", WAIT4, usize::MAX, 0, UNTRACED | CONTINUED, 0);
}
