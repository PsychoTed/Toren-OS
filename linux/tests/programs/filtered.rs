// SPDX-License-Identifier: MIT OR Apache-2.0

//! A program that puts filters on its own system calls (`seccomp(2)`), and locks itself in with them as Firefox does before it
//! shows a page: with threads that run, and with a helper in another process that changes the root folder for it. Prints what
//! the filters say and what it can still do.
//! With `refused`: what works on Linux and not on Toren, where a filter that leaves a program its files is no lock.

use std::ffi::{CStr, c_int};
use std::fs::{self, File};
use std::io::{Read, Write};
use std::os::fd::{AsRawFd, FromRawFd};
use std::os::unix::process::CommandExt;
use std::process::Command;
use std::sync::atomic::{AtomicBool, AtomicI32, AtomicU32, Ordering};
use std::time::Duration;

#[macro_use]
mod call;
use call::call;

const READ: usize = 0;
const WRITE: usize = 1;
const CLOSE: usize = 3;
const SIGACTION: usize = 13;
const SIGPROCMASK: usize = 14;
const DUP2: usize = 33;
const GETPID: usize = 39;
const SOCKET: usize = 41;
const SENDMSG: usize = 46;
const RECVMSG: usize = 47;
const SOCKETPAIR: usize = 53;
const CLONE: usize = 56;
const FORK: usize = 57;
const EXECVE: usize = 59;
const EXIT: usize = 60;
const WAIT4: usize = 61;
const KILL: usize = 62;
const CHDIR: usize = 80;
const GETPPID: usize = 110;
const CAPSET: usize = 126;
const PRCTL: usize = 157;
const CHROOT: usize = 161;
const GETTID: usize = 186;
const OPENAT: usize = 257;
const UNLINKAT: usize = 263;
const PIPE: usize = 293;
const SECCOMP: usize = 317;
const EXECVEAT: usize = 322;
const STATX: usize = 332;

const HERE: usize = -100isize as usize;
const NEWUSER: usize = 0x1000_0000;
const NEWNET: usize = 0x4000_0000;
const NEWIPC: usize = 0x0800_0000;
const FS: usize = 0x200;
const SIGCHLD: usize = 17;
const SIGSYS: usize = 31;

const TSYNC: usize = 1;
const SPEC_ALLOW: usize = 4;
const ALLOW: u32 = 0x7fff_0000;
const LOG: u32 = 0x7ffc_0000;
const TRACE: u32 = 0x7ff0_0000;
const ERROR: u32 = 0x5_0000;
const TRAP: u32 = 0x3_0000;
const KILL_THREAD: u32 = 0;
const KILL_PROCESS: u32 = 0x8000_0000;

/// `struct sock_filter`: code, jumps if true and if false, number.
type Code = (u16, u8, u8, u32);
const LOAD: u16 = 0x20;
const IF_EQUAL: u16 = 0x15;
const RETURN: u16 = 6;
const NUMBER: Code = (LOAD, 0, 0, 0);

/// Run it in a child, and print what it wrote. A program that is locked in has no terminal.
fn child(what: &str, flags: usize, run: impl FnOnce()) {
    println!("-- {what}");
    std::io::stdout().flush().unwrap();
    let mut ends = [0i32; 2];
    call(PIPE, [ends.as_mut_ptr() as usize, 0, 0, 0, 0, 0]);
    let [read, write] = ends.map(|end| end as usize);
    let pid = call(CLONE, [flags | SIGCHLD, 0, 0, 0, 0, 0]);
    if pid == 0 {
        call(DUP2, [write, 1, 0, 0, 0, 0]);
        call(DUP2, [write, 2, 0, 0, 0, 0]);
        call(CLOSE, [read, 0, 0, 0, 0, 0]);
        call(CLOSE, [write, 0, 0, 0, 0, 0]);
        run();
        std::io::stdout().flush().unwrap();
        call(231, [0; 6]);
    }
    call(CLOSE, [write, 0, 0, 0, 0, 0]);
    let mut text = String::new();
    // SAFETY: nobody else has it.
    let mut read = unsafe { File::from_raw_fd(read as i32) };
    read.read_to_string(&mut text).unwrap();
    print!("{text}");
    let mut status = 0u32;
    let ended = call(
        WAIT4,
        [pid as usize, (&raw mut status) as usize, 0, 0, 0, 0],
    );
    // Whether there is a file with the memory of the program is up to the system.
    println!("ended {} {:x}", ended == pid, status & !0x80);
}

fn no_new_privileges() {
    call(PRCTL, [38, 1, 0, 0, 0, 0]);
}

/// The two forms in which Linux takes a filter.
fn filter_by(operation: impl Fn(usize) -> isize, code: &[Code]) -> isize {
    let code: Vec<u64> = code
        .iter()
        .map(|&(code, yes, no, k)| {
            u64::from(code) | u64::from(yes) << 16 | u64::from(no) << 24 | u64::from(k) << 32
        })
        .collect();
    let program = [code.len(), code.as_ptr() as usize];
    operation(program.as_ptr() as usize)
}

fn filter(flags: usize, code: &[Code]) -> isize {
    filter_by(|program| call(SECCOMP, [1, flags, program, 0, 0, 0]), code)
}

/// A filter that answers these calls so, and lets all others pass.
fn answers(answers: &[(usize, u32)]) -> Vec<Code> {
    let mut code = vec![NUMBER];
    for (number, answer) in answers {
        code.push((IF_EQUAL, 0, 1, *number as u32));
        code.push((RETURN, 0, 0, *answer));
    }
    code.push((RETURN, 0, 0, ALLOW));
    code
}

/// A filter that lets only these calls pass, and answers all others with "not permitted". `body` is for `getppid`.
fn only(body: &[Code]) -> Vec<Code> {
    let mut code = vec![NUMBER, (IF_EQUAL, 0, body.len() as u8, GETPPID as u32)];
    code.extend(body);
    // Also what a handler returns with, and memory for the C library.
    let calls = [
        READ, WRITE, CLOSE, GETPID, EXIT, 231, SECCOMP, PRCTL, SIGACTION, 15, 9, 11, 12, 25,
    ];
    for number in calls {
        code.push((IF_EQUAL, 0, 1, number as u32));
        code.push((RETURN, 0, 0, ALLOW));
    }
    code.push((RETURN, 0, 0, ERROR | 1));
    code
}

/// What a filter calculates is seen in the error that it answers with.
fn calculations() {
    const A: u16 = 0x16;
    let end = [(0x54, 0, 0, 0xfff), (0x44, 0, 0, ERROR), (A, 0, 0, 0)];
    // Of the first argument, which is 0x1_8000_0021, and the second, 6.
    let first: Code = (LOAD, 0, 0, 16);
    let x: [Code; 2] = [(LOAD, 0, 0, 24), (7, 0, 0, 0)];
    let with_x = |code: u16| vec![x[0], x[1], first, (code, 0, 0, 0)];
    let shift_far = |code: u16| vec![(1, 0, 0, 33), first, (code, 0, 0, 0)];
    let tests: Vec<(&str, Vec<Code>)> = vec![
        ("half", vec![(LOAD, 0, 0, 20)]),
        ("architecture", vec![(LOAD, 0, 0, 4)]),
        ("number", vec![(0, 0, 0, 77)]),
        ("length", vec![(0x80, 0, 0, 0)]),
        ("length in x", vec![(0x81, 0, 0, 0), (0x87, 0, 0, 0)]),
        ("nothing", vec![(0x87, 0, 0, 0)]),
        ("add", vec![first, (4, 0, 0, 0x8000_0001)]),
        ("subtract", vec![first, (0x14, 0, 0, 0x22)]),
        ("multiply", vec![first, (0x24, 0, 0, 3)]),
        ("divide", vec![first, (0x34, 0, 0, 5)]),
        ("divide x", with_x(0x3c)),
        ("add x", with_x(0xc)),
        ("exclusive or x", with_x(0xac)),
        ("shift x", with_x(0x6c)),
        ("shift back x", with_x(0x7c)),
        ("shift far", shift_far(0x6c)),
        ("shift back far", shift_far(0x7c)),
        ("negate", vec![first, (0x84, 0, 0, 0)]),
        (
            "memory",
            vec![
                first,
                (2, 0, 0, 15),
                (0, 0, 0, 1),
                (0x61, 0, 0, 15),
                (3, 0, 0, 0),
                (0x60, 0, 0, 0),
            ],
        ),
        (
            "greater",
            vec![first, (0x25, 0, 1, 0x8000_0020), (0, 0, 0, 5)],
        ),
        (
            "not greater",
            vec![first, (0x25, 0, 1, 0x8000_0021), (0, 0, 0, 5)],
        ),
        (
            "or equal",
            vec![first, (0x35, 0, 1, 0x8000_0021), (0, 0, 0, 5)],
        ),
        ("bits", vec![first, (0x45, 0, 1, 0x30), (0, 0, 0, 5)]),
        ("with x", vec![x[0], x[1], (0x1d, 0, 1, 0), (0, 0, 0, 9)]),
        ("jump", vec![(0, 0, 0, 3), (5, 0, 0, 1), (0, 0, 0, 4)]),
        // Refused.
        ("divide by zero", vec![(0x34, 0, 0, 0)]),
        ("shift all", vec![(0x64, 0, 0, 32)]),
        ("remainder", vec![(0x94, 0, 0, 2)]),
        ("half a word", vec![(0x28, 0, 0, 0)]),
        ("a byte", vec![(0x30, 0, 0, 0)]),
        ("relative", vec![(0x40, 0, 0, 0)]),
        ("between words", vec![(LOAD, 0, 0, 2)]),
        ("behind the end", vec![(LOAD, 0, 0, 64)]),
        ("empty memory", vec![(0x60, 0, 0, 0)]),
        (
            "memory on one way",
            vec![(0x15, 0, 1, 0), (2, 0, 0, 1), (0x60, 0, 0, 1)],
        ),
        ("no such memory", vec![(2, 0, 0, 16)]),
        ("far away", vec![(5, 0, 0, 9000)]),
        ("back", vec![(5, 0, 0, u32::MAX)]),
        ("return x", vec![(0xe, 0, 0, 0)]),
        ("another size", vec![(0x81 | 0x10, 0, 0, 0)]),
    ];
    for (what, body) in tests {
        child(what, 0, || {
            no_new_privileges();
            let body = [&body[..], &end[..]].concat();
            let added = filter(0, &only(&body));
            println!("filter: {added}");
            if added == 0 {
                show!("answer", GETPPID, 0x1_8000_0021, 6);
            }
        });
    }
    child("divide by a zero in x", 0, || {
        no_new_privileges();
        println!(
            "filter: {}",
            filter(0, &only(&[(0x3c, 0, 0, 0), (RETURN, 0, 0, ALLOW)]))
        );
        std::io::stdout().flush().unwrap();
        call(GETPPID, [0; 6]);
        println!("not here");
    });
}

static SEEN: [AtomicU32; 6] = [const { AtomicU32::new(0) }; 6];

/// Answers in the place of the call: the first argument, or 1000 more than what the filter says.
extern "C" fn stopped(signal: c_int, info: *const u32, context: *mut u64) {
    // SAFETY: from the kernel. The registers begin after 40 bytes: r8 to r15, rdi, rsi, rbp, rbx, rdx, rax, rcx, rsp, rip.
    unsafe {
        let registers = std::slice::from_raw_parts_mut(context.add(5), 17);
        let address = info.add(4).cast::<u64>().read();
        let words = [
            signal as u32,
            info.add(1).read(),
            info.add(2).read(),
            info.add(6).read(),
            info.add(7).read(),
        ];
        for (seen, word) in SEEN.iter().zip(words) {
            seen.store(word, Ordering::Relaxed);
        }
        let fits = address == registers[16] && registers[13] == u64::from(info.add(6).read());
        SEEN[5].store(fits.into(), Ordering::Relaxed);
        registers[13] = 1000 + u64::from(info.add(1).read()) + registers[8];
    }
}

std::arch::global_asm!(
    ".global restore_registers",
    "restore_registers:",
    "mov eax, 15",
    "syscall",
);

unsafe extern "C" {
    fn restore_registers();
}

fn handle(signal: usize, handler: usize) -> isize {
    // `SA_SIGINFO`, `SA_RESTORER` and `SA_NODEFER`.
    let action = [
        handler,
        0x4400_0004,
        restore_registers as *const () as usize,
        0,
    ];
    call(SIGACTION, [signal, action.as_ptr() as usize, 0, 8, 0, 0])
}

fn seen() -> [u32; 6] {
    std::array::from_fn(|i| SEEN[i].load(Ordering::Relaxed))
}

fn actions() {
    let ending = |what: &str, answer: u32| {
        child(what, 0, || {
            no_new_privileges();
            println!("filter: {}", filter(0, &only(&[(RETURN, 0, 0, answer)])));
            std::io::stdout().flush().unwrap();
            show!("goes on", GETPPID);
        });
    };
    ending("an error", ERROR | 7);
    ending("no error", ERROR);
    ending("too large an error", ERROR | 0xffff);
    ending("nobody traces it", TRACE | 5);
    ending("nobody listens", 0x7fc0_0000);
    ending("ends the only thread", KILL_THREAD);
    ending("ends the process", KILL_PROCESS);
    ending("no such answer", 0x1234_0000);
    ending("stopped without a handler", TRAP);
    child("allowed", 0, || {
        no_new_privileges();
        let parent = call(GETPPID, [0; 6]);
        println!("filter: {}", filter(0, &only(&[(RETURN, 0, 0, LOG)])));
        println!("goes on: {}", call(GETPPID, [0; 6]) == parent);
    });
    child("stopped", 0, || {
        no_new_privileges();
        println!("handler: {}", handle(SIGSYS, stopped as *const () as usize));
        println!("filter: {}", filter(0, &only(&[(RETURN, 0, 0, TRAP | 42)])));
        show!("goes on", GETPPID, 5);
        println!("{:x?}", seen());
        let blocked = 1u64 << (SIGSYS - 1);
        // A second filter: the stronger answer wins, and of the same ones the newer.
        println!("filter: {}", filter(0, &answers(&[(GETPPID, TRAP | 43)])));
        show!("goes on", GETPPID, 5);
        println!(
            "filter: {}",
            filter(0, &answers(&[(GETPPID, ERROR | 44), (GETPID, ERROR | 45)]))
        );
        show!("goes on", GETPPID, 5);
        show!("another", GETPID);
        show!("mode", PRCTL, 21);
        // The filter does not let the signals be blocked.
        show!("block", SIGPROCMASK, 0, (&raw const blocked) as usize, 0, 8);
        println!(
            "filter: {}",
            filter(0, &answers(&[(GETPID, ALLOW), (GETPPID, KILL_THREAD)]))
        );
        show!("another", GETPID);
        std::io::stdout().flush().unwrap();
        call(GETPPID, [0; 6]);
        println!("not here");
    });
}

fn questions() {
    child("questions", 0, || {
        show!("mode", PRCTL, 21);
        show!("no filter", PRCTL, 22, 2, 0);
        show!("no filter", SECCOMP, 1, 0, 0);
        show!("no filter, all threads", SECCOMP, 1, TSYNC, 0);
        show!("no such flag", SECCOMP, 1, 1 << 20, 0);
        show!("no such operation", SECCOMP, 77, 0, 0);
        show!("no such mode", PRCTL, 22, 3, 0);
        for answer in [
            ALLOW,
            LOG,
            ERROR,
            TRAP,
            TRACE,
            KILL_THREAD,
            KILL_PROCESS,
            0x1234_0000,
        ] {
            show!("answer", SECCOMP, 2, 0, (&raw const answer) as usize);
        }
        show!(
            "answer with flags",
            SECCOMP,
            2,
            1,
            (&ALLOW as *const u32) as usize
        );
        let end = (RETURN, 0, 0, ERROR | 1);
        println!("without the right: {}", filter(0, &[end]));
        no_new_privileges();
        println!("empty: {}", filter(0, &[]));
        println!("without an end: {}", filter(0, &[NUMBER]));
        println!("too long: {}", filter(0, &vec![end; 4097]));
        println!(
            "long: {}",
            filter(0, &[&only(&[])[..], &vec![end; 4000]].concat())
        );
        // How many fit is up to the system.
        let mut more =
            (0..20).map(|_| filter(0, &[&vec![NUMBER; 4000][..], &answers(&[])].concat()));
        println!("many: {:?} {:?}", more.next(), more.last());
        println!(
            "the old way: {}",
            filter_by(|p| call(PRCTL, [22, 2, p, 0, 0, 0]), &answers(&[]))
        );
        show!("mode", PRCTL, 21);
    });
}

/// A process of the browser that opens files for the locked one: it gets a letter, and sends an open file.
fn broker(socket: usize) {
    let mut letter = 0u8;
    while call(READ, [socket, (&raw mut letter) as usize, 1, 0, 0, 0]) == 1 {
        let file = File::open(if letter == b'a' {
            "filtered-a"
        } else {
            "filtered-b"
        })
        .unwrap();
        let data = [(&raw const letter) as usize, 1];
        let control = [20, 1 | 1 << 32, file.as_raw_fd() as usize];
        let message = [
            0,
            0,
            data.as_ptr() as usize,
            1,
            control.as_ptr() as usize,
            24,
            0,
        ];
        call(SENDMSG, [socket, message.as_ptr() as usize, 0, 0, 0, 0]);
    }
}

static BROKER: AtomicI32 = AtomicI32::new(0);
static STOPPED: AtomicU32 = AtomicU32::new(0);

/// Has the broker open the file. The name is the second argument.
extern "C" fn ask_broker(_: c_int, info: *const u32, context: *mut u64) {
    // SAFETY: as in `stopped`.
    let (registers, number) = unsafe {
        (
            std::slice::from_raw_parts_mut(context.add(5), 17),
            info.add(6).read(),
        )
    };
    STOPPED.fetch_add(1, Ordering::Relaxed);
    if number as usize != OPENAT {
        registers[13] = -38i64 as u64;
        return;
    }
    // SAFETY: the program's own text.
    let name = unsafe { CStr::from_ptr(registers[9] as *const _) }.to_bytes();
    let letter = [*name.last().unwrap()];
    let socket = BROKER.load(Ordering::Relaxed) as usize;
    call(WRITE, [socket, letter.as_ptr() as usize, 1, 0, 0, 0]);
    let mut byte = [0u8; 1];
    let data = [byte.as_mut_ptr() as usize, 1];
    let mut control = [0usize; 3];
    let message = [
        0,
        0,
        data.as_ptr() as usize,
        1,
        control.as_mut_ptr() as usize,
        24,
        0,
    ];
    let mut message = message.map(std::hint::black_box);
    let got = call(RECVMSG, [socket, message.as_mut_ptr() as usize, 0, 0, 0, 0]);
    let control = std::hint::black_box(control);
    registers[13] = if got == 1 {
        control[2] as u32 as u64
    } else {
        got as u64
    };
}

fn open(path: &CStr, flags: usize) -> isize {
    call(OPENAT, [HERE, path.as_ptr() as usize, flags, 0, 0, 0])
}

fn map_users(user: isize) {
    for (name, text) in [
        ("setgroups", "deny".into()),
        ("uid_map", format!("{user} {user} 1\n")),
        ("gid_map", format!("{user} {user} 1\n")),
    ] {
        let written = fs::write(format!("/proc/self/{name}"), text);
        println!("{name}: {}", written.is_ok());
    }
}

/// Has the same root folder as its parent, and changes it when it is told to.
fn start_helper() -> (usize, isize) {
    let mut pair = [0i32; 2];
    call(SOCKETPAIR, [1, 5, 0, pair.as_mut_ptr() as usize, 0, 0]);
    let [own, other] = pair.map(|end| end as usize);
    let pid = call(CLONE, [FS | SIGCHLD, 0, 0, 0, 0, 0]);
    if pid == 0 {
        call(CLOSE, [own, 0, 0, 0, 0, 0]);
        let mut results = [0isize; 3];
        call(READ, [other, results.as_mut_ptr() as usize, 1, 0, 0, 0]);
        results[0] = call(
            CHROOT,
            [c"/proc/self/fdinfo".as_ptr() as usize, 0, 0, 0, 0, 0],
        );
        let header = [0x2008_0522u32, 0];
        let sets = [0u32; 6];
        results[1] = call(
            CAPSET,
            [header.as_ptr() as usize, sets.as_ptr() as usize, 0, 0, 0, 0],
        );
        results[2] = call(CHDIR, [c"/".as_ptr() as usize, 0, 0, 0, 0, 0]);
        call(WRITE, [other, results.as_ptr() as usize, 24, 0, 0, 0]);
        call(231, [0; 6]);
    }
    call(CLOSE, [other, 0, 0, 0, 0, 0]);
    (own, pid)
}

fn use_helper((socket, pid): (usize, isize)) {
    let mut results = [0isize; 3];
    call(WRITE, [socket, b"C".as_ptr() as usize, 1, 0, 0, 0]);
    let len = call(READ, [socket, results.as_mut_ptr() as usize, 24, 0, 0, 0]);
    let mut status = 0u32;
    let ended = call(
        WAIT4,
        [pid as usize, (&raw mut status) as usize, 0, 0, 0, 0],
    );
    println!("the helper: {len} {results:?} {} {status:x}", ended == pid);
}

/// As much of Firefox's filter for web pages as matters here.
fn firefox() -> Vec<Code> {
    let mut code = vec![
        (LOAD, 0, 0, 4),
        (IF_EQUAL, 1, 0, 0xC000_003E),
        (RETURN, 0, 0, KILL_PROCESS),
    ];
    let trapped = [
        2, 4, 5, 6, 21, 42, 59, 80, 82, 83, 84, 85, 86, 87, 88, 89, 90, 92, 94, 132, 133, 161, 235,
        257, 258, 259, 260, 261, 262, 264, 265, 266, 267, 268, 269, 280, 304, 316, 437, 439, 41,
        76, 188,
    ];
    let mut calls: Vec<_> = trapped.map(|number| (number, TRAP)).to_vec();
    calls.extend([
        (STATX, ERROR | 38),
        (EXECVEAT, ERROR | 1),
        (FORK, ERROR | 1),
        (UNLINKAT, TRAP),
    ]);
    code.extend(answers(&calls));
    code
}

static GO_ON: AtomicBool = AtomicBool::new(false);

fn as_firefox(user: isize) {
    map_users(user);
    let mut pair = [0i32; 2];
    call(SOCKETPAIR, [1, 5, 0, pair.as_mut_ptr() as usize, 0, 0]);
    let [own, other] = pair.map(|end| end as usize);
    if call(CLONE, [SIGCHLD, 0, 0, 0, 0, 0]) == 0 {
        call(CLOSE, [own, 0, 0, 0, 0, 0]);
        broker(other);
        call(231, [0; 6]);
    }
    call(CLOSE, [other, 0, 0, 0, 0, 0]);
    BROKER.store(own as i32, Ordering::Relaxed);
    let had = File::open("filtered-a").unwrap();
    let helper = start_helper();
    let threads: Vec<_> = (0..3)
        .map(|i| {
            std::thread::spawn(move || {
                // One runs, one sleeps, and one waits for a lock.
                while !GO_ON.load(Ordering::Acquire) {
                    match i {
                        0 => std::hint::spin_loop(),
                        1 => std::thread::sleep(Duration::from_millis(5)),
                        _ => std::thread::yield_now(),
                    }
                }
                (
                    open(c"/etc/passwb", 0) >= 0,
                    call(PRCTL, [21, 0, 0, 0, 0, 0]),
                    call(STATX, [0; 6]),
                )
            })
        })
        .collect();
    std::thread::sleep(Duration::from_millis(30));
    println!(
        "handler: {}",
        handle(SIGSYS, ask_broker as *const () as usize)
    );
    show!("no new privileges", PRCTL, 38, 1);
    println!("filter: {}", filter(TSYNC | SPEC_ALLOW, &firefox()));
    use_helper(helper);
    GO_ON.store(true, Ordering::Release);
    for thread in threads {
        println!("a thread: {:?}", thread.join().unwrap());
    }

    let mut text = String::new();
    // SAFETY: nobody else has it.
    let mut file = unsafe { File::from_raw_fd(open(c"/some/a", 0) as i32) };
    file.read_to_string(&mut text).unwrap();
    println!("through the broker: {text:?}");
    let mut text = [0u8; 4];
    (&had).read_exact(&mut text).unwrap();
    println!("what it had: {}", text.escape_ascii());
    show!("statx", STATX);
    show!("socket", SOCKET, 2, 1, 0);
    show!("exec", EXECVE, c"/bin/sh".as_ptr() as usize, 0, 0);
    show!("fork", FORK);
    show!("chdir", CHDIR, c"/".as_ptr() as usize);
    let later = std::thread::spawn(|| (call(STATX, [0; 6]), call(GETTID, [0; 6]) > 1));
    println!("a later thread: {:?}", later.join().unwrap());
    println!("stopped: {}", STOPPED.load(Ordering::Relaxed));
    // Its child has the filter too.
    child("its child", 0, || {
        show!("statx", STATX);
        show!("mode", PRCTL, 21);
    });
}

fn threads() {
    child("a thread ends", 0, || {
        no_new_privileges();
        let ends = std::thread::spawn(|| {});
        ends.join().unwrap();
        println!("filter: {}", filter(0, &firefox()));
        // The C library cannot know that such a thread has ended.
        static ALIVE: AtomicU32 = AtomicU32::new(0);
        std::thread::spawn(|| {
            ALIVE.store(1, Ordering::SeqCst);
            filter(0, &answers(&[(GETPPID, KILL_THREAD)]));
            call(GETPPID, [0; 6]);
            ALIVE.store(2, Ordering::SeqCst);
        });
        std::thread::sleep(Duration::from_millis(100));
        println!("alive: {}", ALIVE.load(Ordering::SeqCst));
        println!("the others too: {}", filter(TSYNC, &answers(&[])));
    });
    child("another filter in a thread", 0, || {
        no_new_privileges();
        println!("filter: {}", filter(0, &firefox()));
        let (tell, told) = std::sync::mpsc::channel();
        let (end, wait) = std::sync::mpsc::channel::<()>();
        let other = std::thread::spawn(move || {
            let result = filter(0, &answers(&[(GETPPID, ERROR | 9)]));
            tell.send((result, call(GETTID, [0; 6]))).unwrap();
            let _ = wait.recv();
            call(GETPPID, [0; 6])
        });
        let (result, thread) = told.recv().unwrap();
        println!("its filter: {result}");
        println!(
            "names it: {}",
            filter(TSYNC, &answers(&[(GETPPID, ERROR | 8)])) == thread
        );
        println!("not changed: {}", call(GETPPID, [0; 6]) > 0);
        drop(end);
        println!("in the thread: {}", other.join().unwrap());
    });
}

fn refused(user: isize) {
    child("files are left", 0, || {
        no_new_privileges();
        println!("one call: {}", filter(0, &answers(&[(GETPPID, ERROR | 1)])));
        // Only to read, which the library could not hold a program to that was taken over.
        let mut code = vec![
            NUMBER,
            (IF_EQUAL, 0, 4, OPENAT as u32),
            (LOAD, 0, 0, 32),
            (IF_EQUAL, 0, 1, 0),
            (RETURN, 0, 0, ALLOW),
            (RETURN, 0, 0, ERROR | 13),
        ];
        code.extend(firefox());
        println!("only to read: {}", filter(0, &code));
        show!("mode", PRCTL, 21);
        println!("still there: {}", open(c"/proc", 0) >= 0);
    });
    child("other threads would keep theirs", 0, || {
        no_new_privileges();
        std::thread::spawn(|| std::thread::sleep(Duration::from_secs(100)));
        println!("filter: {}", filter(0, &firefox()));
        println!("still there: {}", open(c"/proc", 0) >= 0);
    });
    child("a helper too early", NEWUSER | NEWIPC | NEWNET, || {
        map_users(user);
        let helper = start_helper();
        show!("chdir", CHDIR, c"/proc".as_ptr() as usize);
        use_helper(helper);
        println!("still there: {}", open(c"/proc", 0) >= 0);
        show!("chdir", CHDIR, c"/proc".as_ptr() as usize);
    });
    child("called as Chromium calls its second zygote", 0, || {
        std::io::stdout().flush().unwrap();
        let program = std::env::current_exe().unwrap();
        let args = ["claims", "--type=zygote", "--no-zygote-sandbox"];
        println!("{}", Command::new(program).args(args).exec());
    });
    child("ways out", NEWUSER | NEWIPC | NEWNET, || {
        let outside = call(GETPPID, [0; 6]) as usize;
        let folder = File::open(".").unwrap();
        no_new_privileges();
        // Whatever the filter leaves: only what opens and changes files is stopped.
        let mut code = answers(&[]);
        let stopped = [
            2, 59, 76, 82, 83, 84, 85, 86, 87, 88, 90, 92, 94, 132, 133, 188, 235, 257, 258, 259,
            260, 261, 263, 264, 265, 266, 268, 280, 304, 316, 322, 437,
        ];
        code.splice(
            1..1,
            stopped
                .iter()
                .flat_map(|n| [(IF_EQUAL, 0, 1, *n), (RETURN, 0, 0, ERROR | 13)]),
        );
        println!("filter: {}", filter(0, &code));
        show!("access", 21, c"/proc".as_ptr() as usize, 0);
        show!("the old folder", 81, folder.as_raw_fd() as usize);
        show!("from there", 21, c"filtered-a".as_ptr() as usize, 0);
        show!("signal", KILL, outside, 0);
        show!("network", SOCKET, 2, 1, 0);
    });
}

/// Whoever says that it is that process hears that there are no filters, and has nothing for it.
fn claims() {
    no_new_privileges();
    show!("filters", PRCTL, 22, 2, 0);
    println!("filter: {}", filter(0, &firefox()));
    show!("mode", PRCTL, 21);
    // The lock without a filter needs the same right as before.
    show!("chroot", 161, c"/proc/self/fdinfo".as_ptr() as usize);
    child("its child", 0, || println!("filter: {}", filter(0, &firefox())));
}

fn main() {
    if std::env::args().nth(1).as_deref() == Some("claims") {
        return claims();
    }
    // Before a namespace makes everybody else nobody.
    let user = call(102, [0; 6]);
    fs::write("filtered-a", "from the broker").unwrap();
    fs::write("filtered-b", "another").unwrap();
    match std::env::args().nth(1).as_deref() {
        Some("refused") => refused(user),
        _ => {
            questions();
            calculations();
            actions();
            threads();
            child("as Firefox", NEWUSER | NEWIPC | NEWNET, || as_firefox(user));
        }
    }
    for name in ["filtered-a", "filtered-b"] {
        println!("{:?}", fs::read_to_string(name));
        fs::remove_file(name).unwrap();
    }
}
