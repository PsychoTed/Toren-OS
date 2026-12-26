// SPDX-License-Identifier: MIT OR Apache-2.0

//! Calls about users, privileges, priorities, processor time and locked memory, which common programs
//! make although they need none of it, and `waitid`, `preadv` and `pwritev`. Prints what does not
//! depend on who runs it and when.

// The system reads and writes what the compiler does not see.
#![allow(unused_assignments)]

#[macro_use]
mod call;

use call::call;
use std::fs::{self, OpenOptions};
use std::os::fd::AsRawFd;

const MMAP: usize = 9;
const MUNMAP: usize = 11;
const MINCORE: usize = 27;
const PAUSE: usize = 34;
const FORK: usize = 57;
const EXIT: usize = 60;
const WAIT4: usize = 61;
const KILL: usize = 62;
const GETRUSAGE: usize = 98;
const TIMES: usize = 100;
const GETUID: usize = 102;
const GETGID: usize = 104;
const SETREUID: usize = 113;
const SETREGID: usize = 114;
const GETGROUPS: usize = 115;
const SETRESUID: usize = 117;
const SETRESGID: usize = 119;
const SETFSUID: usize = 122;
const SETFSGID: usize = 123;
const CAPGET: usize = 125;
const CAPSET: usize = 126;
const GETPRIORITY: usize = 140;
const SETPRIORITY: usize = 141;
const SCHED_SETPARAM: usize = 142;
const SCHED_GETPARAM: usize = 143;
const SCHED_SETSCHEDULER: usize = 144;
const SCHED_GETSCHEDULER: usize = 145;
const SCHED_GET_PRIORITY_MAX: usize = 146;
const SCHED_GET_PRIORITY_MIN: usize = 147;
const SCHED_SETAFFINITY: usize = 203;
const SCHED_GETAFFINITY: usize = 204;
const MLOCK: usize = 149;
const MUNLOCK: usize = 150;
const MLOCKALL: usize = 151;
const MUNLOCKALL: usize = 152;
const WAITID: usize = 247;
const PREADV: usize = 295;
const PWRITEV: usize = 296;
const GETCPU: usize = 309;
const MLOCK2: usize = 325;

const KEEP: usize = usize::MAX;
const NOBODY: usize = 0x3FFF_FFF0;
const BAD: usize = usize::MAX - 4095;
const PAGE: usize = 4096;

fn fork(child: impl FnOnce() -> usize) -> usize {
    match call(FORK, [0; 6]) {
        0 => {
            call(EXIT, [child(), 0, 0, 0, 0, 0]);
            unreachable!()
        }
        pid => pid as usize,
    }
}

fn users() {
    let (user, group) = (call(GETUID, [0; 6]) as usize, call(GETGID, [0; 6]) as usize);
    show!("keep all", SETRESUID, KEEP, KEEP, KEEP);
    show!("stay the same", SETRESUID, user, user, user);
    show!("the same group", SETRESGID, KEEP, group, group);
    show!("two users", SETREUID, user, KEEP);
    show!("two groups", SETREGID, KEEP, group);
    println!("user for files {}", call(SETFSUID, [user, 0, 0, 0, 0, 0]) as usize == user);
    println!("group for files {}", call(SETFSGID, [group, 0, 0, 0, 0, 0]) as usize == group);
    show!("negative size", GETGROUPS, KEEP, 0);
}

fn capabilities() {
    let mut header = [0x2008_0522u32, 0];
    let mut data = [0u32; 6];
    let at = header.as_mut_ptr() as usize;
    show!("capabilities", CAPGET, at, data.as_mut_ptr() as usize);
    show!("nowhere to write them", CAPGET, at, 0);
    header[1] = u32::MAX;
    show!("of a negative process", CAPGET, at, data.as_mut_ptr() as usize);
    header[1] = NOBODY as u32;
    show!("of nobody", CAPGET, at, data.as_mut_ptr() as usize);
    header = [1, 0];
    show!("which version", CAPGET, at, 0);
    println!("{:x}", header[0]);
    header = [1, 0];
    show!("an old version", CAPGET, at, data.as_mut_ptr() as usize);
    println!("{:x}", header[0]);
    header = [1, 0];
    show!("set an old version", CAPSET, at, data.as_mut_ptr() as usize);
    data = [0; 6];
    show!("give up all", CAPSET, at, data.as_mut_ptr() as usize);
    show!("bad header", CAPGET, 0, 0);
    show!("bad data", CAPSET, at, BAD);
}

/// Which processors the program runs on. How many there are differs from what Toren says.
fn affinity() {
    let mut all = [0u64; 128];
    let size = size_of_val(&all);
    let at = all.as_mut_ptr() as usize;
    println!("processors {}", call(SCHED_GETAFFINITY, [0, size, at, 0, 0, 0]) > 0 && all[0] != 0);
    show!("all that there are", SCHED_SETAFFINITY, 0, size, at);
    show!("those of nobody", SCHED_SETAFFINITY, NOBODY, size, at);
    show!("those of a negative process", SCHED_SETAFFINITY, KEEP, size, at);
    show!("no bytes", SCHED_SETAFFINITY, 0, 0, at);
    show!("from a bad address", SCHED_SETAFFINITY, 0, size, BAD);
    show!("more than there can be", SCHED_SETAFFINITY, 0, size * 4, BAD);
    let child = fork(|| {
        std::thread::sleep(std::time::Duration::from_secs(20));
        0
    });
    show!("a child's", SCHED_SETAFFINITY, child, size, at);
    show!("end it", KILL, child, 9);
    println!("it has ended {}", call(WAIT4, [child, 0, 0, 0, 0, 0]) == child as isize);
    all.fill(0);
    show!("none", SCHED_SETAFFINITY, 0, size, at);
}

fn priorities() {
    show!("of the program", GETPRIORITY, 0, 0);
    show!("of its group", GETPRIORITY, 1, 0);
    show!("of nobody", GETPRIORITY, 0, NOBODY);
    show!("of something else", GETPRIORITY, 3, 0);
    show!("set the same", SETPRIORITY, 0, 0, 0);
    show!("set nobody's", SETPRIORITY, 0, NOBODY, 0);
    show!("set something else", SETPRIORITY, 3, 0, 0);
    for policy in [0, 1, 2, 3, 4, 5, 6, KEEP] {
        show!("least", SCHED_GET_PRIORITY_MIN, policy);
        show!("most", SCHED_GET_PRIORITY_MAX, policy);
    }
    let mut priority = 7u32;
    let at = &raw mut priority as usize;
    affinity();
    show!("policy", SCHED_GETSCHEDULER, 0);
    show!("policy of nobody", SCHED_GETSCHEDULER, NOBODY);
    show!("policy of a negative process", SCHED_GETSCHEDULER, KEEP);
    show!("its priority", SCHED_GETPARAM, 0, at);
    println!("{priority}");
    show!("nowhere", SCHED_GETPARAM, 0, 0);
    show!("a bad address", SCHED_GETPARAM, 0, BAD);
    show!("the usual policy", SCHED_SETSCHEDULER, 0, 0, at);
    show!("the usual priority", SCHED_SETPARAM, 0, at);
    show!("nobody's", SCHED_SETPARAM, NOBODY, at);
    show!("no priority", SCHED_SETSCHEDULER, 0, 0, 0);
    show!("a negative policy", SCHED_SETSCHEDULER, 0, KEEP, at);
    show!("an unknown policy", SCHED_SETSCHEDULER, 0, 77, at);
    show!("without a priority", SCHED_SETSCHEDULER, 0, 1, at);
    priority = 5;
    show!("with one", SCHED_SETSCHEDULER, 0, 0, at);
}

fn time() {
    let mut usage = [u64::MAX; 18];
    let at = usage.as_mut_ptr() as usize;
    for who in [0, 1, KEEP] {
        show!("usage", GETRUSAGE, who, at);
        println!("{}", usage[0] < 1000 && usage[1] < 1_000_000);
    }
    show!("usage of something else", GETRUSAGE, 2, at);
    show!("a bad address", GETRUSAGE, 0, BAD);
    let mut times = [u64::MAX; 4];
    println!("times {}", call(TIMES, [times.as_mut_ptr() as usize, 0, 0, 0, 0, 0]) >= 0);
    println!("{}", times.iter().all(|time| *time < 100_000));
    println!("no times {}", call(TIMES, [0; 6]) >= 0);
    let mut cpu = u32::MAX;
    show!("processor", GETCPU, &raw mut cpu as usize, 0);
    println!("{}", cpu < 4096);
}

fn memory() {
    let start = call(MMAP, [0, 3 * PAGE, 3, 0x22, KEEP, 0]) as usize;
    let hole = start + 2 * PAGE;
    show!("a hole", MUNMAP, hole, PAGE);
    // SAFETY: the program's own memory. Linux counts only pages that were used as in memory.
    unsafe { std::slice::from_raw_parts_mut(start as *mut u8, 2 * PAGE).fill(1) };
    show!("lock", MLOCK, start + 5, PAGE);
    show!("lock a hole", MLOCK, start, 3 * PAGE);
    show!("lock nothing", MLOCK, hole, 0);
    show!("lock too much", MLOCK, start, KEEP);
    show!("unlock", MUNLOCK, start, 2 * PAGE);
    show!("unlock a hole", MUNLOCK, hole, 1);
    show!("lock when used", MLOCK2, start, PAGE, 1);
    show!("bad flags", MLOCK2, start, PAGE, 2);
    show!("lock all of nothing", MLOCKALL, 0);
    show!("lock all when used", MLOCKALL, 4);
    show!("lock all with bad flags", MLOCKALL, 9);
    show!("unlock all", MUNLOCKALL);
    let mut there = [7u8; 4];
    let at = there.as_mut_ptr() as usize;
    show!("is it there", MINCORE, start, PAGE + 1, at);
    println!("{:?}", there.map(|page| page & 1));
    show!("is the hole there", MINCORE, hole, PAGE, at);
    show!("not at a page", MINCORE, start + 1, PAGE, at);
    show!("nothing", MINCORE, start, 0, at);
    show!("nowhere to write it", MINCORE, start, PAGE, BAD);
}

fn waiting() {
    let [nohang, exited, continued] = [1, 4, 8];
    let mut info = [-1i32; 32];
    let at = info.as_mut_ptr() as usize;
    show!("wait for nobody", WAITID, 0, 0, at, exited);
    let a = fork(|| 300);
    show!("without events", WAITID, 0, 0, at, nohang);
    show!("bad options", WAITID, 0, 0, at, exited | 0x100);
    show!("process 0", WAITID, 1, 0, at, exited);
    show!("a negative group", WAITID, 2, KEEP, at, exited);
    show!("bad kind", WAITID, 9, 0, at, exited);
    show!("not a child", WAITID, 1, NOBODY, at, exited);
    show!("ended", WAITID, 1, a, at, exited | continued);
    println!("{:?} {} {}", &info[..3], info[4] as usize == a, info[6]);
    let b = fork(|| {
        call(PAUSE, [0; 6]);
        0
    });
    show!("still running", WAITID, 2, 0, at, exited | nohang);
    println!("{:?} {:?}", &info[..3], &info[4..7]);
    show!("stop it", KILL, b, 15);
    let mut usage = [-1i64; 18];
    show!("ended", WAITID, 0, 0, at, exited, usage.as_mut_ptr() as usize);
    println!("{:?} {} {} {}", &info[..3], info[4] as usize == b, info[6], usage[0]);
    fork(|| 0);
    show!("no information", WAITID, 0, 0, 0, exited);
    show!("nobody left", WAITID, 0, 0, 0, exited | nohang);
}

fn parts() {
    let mut options = OpenOptions::new();
    let file = options.read(true).write(true).create(true).truncate(true).open("parts").unwrap();
    let fd = file.as_raw_fd() as usize;
    let (one, two) = (*b"one", *b"-two");
    let from = [[one.as_ptr() as usize, 3], [0, 0], [two.as_ptr() as usize, 4]];
    show!("write", PWRITEV, fd, from.as_ptr() as usize, 3, 2);
    println!("{:?}", fs::read("parts").unwrap());
    let (mut a, mut b) = ([0u8; 4], [0u8; 9]);
    let to = [[a.as_mut_ptr() as usize, 4], [b.as_mut_ptr() as usize, 9]];
    let to = to.as_ptr() as usize;
    show!("read", PREADV, fd, to, 2, 1);
    println!("{a:?} {b:?}");
    show!("read at the end", PREADV, fd, to, 2, 9);
    show!("a negative place", PREADV, fd, to, 2, KEEP);
    show!("too many", PREADV, fd, to, 1025, 0);
    show!("none", PREADV, fd, to, 0, 0);
    show!("a bad table", PREADV, fd, BAD, 1, 0);
    show!("not open", PWRITEV, 99, to, 2, 0);
    // Neither moves the position.
    println!("{:?}", std::io::read_to_string(&file).unwrap());
}

fn main() {
    users();
    capabilities();
    priorities();
    time();
    memory();
    waiting();
    parts();
}
