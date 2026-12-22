// SPDX-License-Identifier: MIT OR Apache-2.0

//! Several processes: `fork`, `wait4`, `execve`, groups and signals between them. Prints what
//! happens, without the numbers of the processes.

#[macro_use]
mod call;

use call::call;
use std::ffi::CStr;
use std::io::{Seek, Write};
use std::process::{Command, Stdio};

const PIPE: usize = 22;
const READ: usize = 0;
const WRITE: usize = 1;
const CLOSE: usize = 3;
const PAUSE: usize = 34;
const GETPID: usize = 39;
const FORK: usize = 57;
const VFORK: usize = 58;
const EXECVE: usize = 59;
const EXIT: usize = 60;
const WAIT4: usize = 61;
const KILL: usize = 62;
const SETPGID: usize = 109;
const GETPPID: usize = 110;
const GETPGRP: usize = 111;
const SETSID: usize = 112;
const GETPGID: usize = 121;
const TKILL: usize = 200;
const SIGPROCMASK: usize = 14;
const SIGTIMEDWAIT: usize = 128;

const WNOHANG: usize = 1;
const ANY: usize = usize::MAX;

fn at(text: &CStr) -> usize {
    text.as_ptr() as usize
}

/// Run `child` in a new process, which ends with the status it returns.
fn fork(child: impl FnOnce() -> usize) -> usize {
    std::io::stdout().flush().unwrap();
    match call(FORK, [0; 6]) {
        0 => {
            let status = child();
            std::io::stdout().flush().unwrap();
            call(EXIT, [status, 0, 0, 0, 0, 0]);
            unreachable!()
        }
        pid => pid as usize,
    }
}

fn wait(pid: usize, options: usize) -> (isize, u32) {
    let mut status = 0u32;
    let found = call(WAIT4, [pid, &raw mut status as usize, options, 0, 0, 0]);
    // Whether a crash leaves a core file (0x80) is a setting of the system.
    (found, status & !0x80)
}

fn waiting() {
    show!("wait for nobody", WAIT4, ANY, 0, 0, 0);
    show!("bad options", WAIT4, ANY, 0, 0x100, 0);
    let a = fork(|| 300);
    let b = fork(|| {
        call(PAUSE, [0; 6]);
        0
    });
    println!("ended: {}", wait(a, 0) == (a as isize, 44 << 8));
    show!("again", WAIT4, a, 0, 0, 0);
    show!("still running", WAIT4, b, 0, WNOHANG, 0);
    show!("nobody in that group", WAIT4, -99999isize as usize, 0, 0, 0);
    show!("is it there", KILL, b, 0);
    show!("bad signal", KILL, b, 65);
    show!("bad thread", TKILL, 0, 9);
    show!("stop it", KILL, b, 15);
    println!("ended: {}", wait(ANY, 0) == (b as isize, 15));
    show!("is it there", KILL, b, 0);
    show!("nobody left", WAIT4, ANY, 0, WNOHANG, 0);
    let c = fork(|| 0);
    show!("status to a bad address", WAIT4, c, usize::MAX - 8, 0, 0);
    show!("it is gone", WAIT4, c, 0, 0, 0);
}

fn telling_the_parent() {
    // Blocked, so that it waits for us.
    let set = 1u64 << 16;
    call(SIGPROCMASK, [0, &raw const set as usize, 0, 8, 0, 0]);
    for how in [5, 0] {
        let child = fork(|| {
            if how == 0 {
                call(KILL, [call(GETPID, [0; 6]) as usize, 9, 0, 0, 0, 0]);
            }
            how
        });
        let mut info = [0i32; 32];
        show!("SIGCHLD", SIGTIMEDWAIT, &raw const set as usize, info.as_mut_ptr() as usize, 0, 8);
        println!("  code {}, the child {}, status {}", info[2], info[4] as usize == child, info[6]);
        println!("  {:x}", wait(child, 0).1);
    }
    call(SIGPROCMASK, [1, &raw const set as usize, 0, 8, 0, 0]);
}

fn relatives() {
    let me = call(GETPID, [0; 6]);
    let group = call(GETPGRP, [0; 6]);
    let child = fork(|| {
        println!("parent {}, group {}", call(GETPPID, [0; 6]) == me, call(GETPGRP, [0; 6]) == group);
        let pid = call(GETPID, [0; 6]);
        println!("new session {}", call(SETSID, [0; 6]) == pid);
        println!("group {}", call(GETPGRP, [0; 6]) == pid);
        show!("again", SETSID);
        show!("a signal for the new group", KILL, 0, 0);
        0
    });
    wait(child, 0);
    show!("group of nobody", GETPGID, 0x3FFF_FFF0);
    show!("move nobody", SETPGID, 0x3FFF_FFF0, 0);
    show!("a negative group", SETPGID, 0, usize::MAX);
    let child = fork(|| {
        call(PAUSE, [0; 6]);
        0
    });
    show!("a group that does not exist", SETPGID, child, 0x3FFF_FFF0);
    show!("its own group", SETPGID, child, child);
    println!("moved {}", call(GETPGID, [child, 0, 0, 0, 0, 0]) as usize == child);
    show!("stop the group", KILL, child.wrapping_neg(), 1);
    println!("{:x}", wait(child.wrapping_neg(), 0).1);

    // The child of a child gets another parent.
    let mut fds = [0u32; 2];
    call(PIPE, [fds.as_mut_ptr() as usize, 0, 0, 0, 0, 0]);
    let child = fork(|| {
        let parent = call(GETPID, [0; 6]);
        fork(|| {
            while call(GETPPID, [0; 6]) == parent {
                std::thread::yield_now();
            }
            call(WRITE, [fds[1] as usize, at(c"x"), 1, 0, 0, 0]);
            0
        });
        0
    });
    wait(child, 0);
    let mut byte = 0u8;
    show!("from the grandchild", READ, fds[0] as usize, &raw mut byte as usize, 1);
    show!("which is not ours", WAIT4, ANY, 0, 0, 0);
    call(CLOSE, [fds[0] as usize, 0, 0, 0, 0, 0]);
    call(CLOSE, [fds[1] as usize, 0, 0, 0, 0, 0]);
}

fn sharing() {
    let mut value = 1;
    let mut file = std::fs::File::create("shared").unwrap();
    file.write_all(b"before\n").unwrap();
    let child = fork(|| {
        value += 1;
        file.write_all(b"child\n").unwrap();
        println!("in the child {value}");
        0
    });
    wait(child, 0);
    file.write_all(b"after\n").unwrap();
    println!("in the parent {value}, position {}", file.stream_position().unwrap());
    let child = call(VFORK, [0; 6]);
    if child == 0 {
        call(EXIT, [9, 0, 0, 0, 0, 0]);
    }
    println!("{:x}", wait(child as usize, 0).1);

    // Many at once, all writing to one file and one pipe.
    let mut fds = [0u32; 2];
    call(PIPE, [fds.as_mut_ptr() as usize, 0, 0, 0, 0, 0]);
    for i in 0..8u8 {
        let line = [b'a' + i; 100];
        fork(|| {
            for _ in 0..50 {
                call(WRITE, [fds[1] as usize, line.as_ptr() as usize, 100, 0, 0, 0]);
                file.write_all(&line).unwrap();
            }
            0
        });
    }
    call(CLOSE, [fds[1] as usize, 0, 0, 0, 0, 0]);
    // SAFETY: the descriptor belongs to nobody else.
    let mut pipe: std::fs::File = unsafe { std::os::fd::FromRawFd::from_raw_fd(fds[0] as i32) };
    let mut all = Vec::new();
    std::io::Read::read_to_end(&mut pipe, &mut all).unwrap();
    let whole = |data: &[u8]| data.chunks(100).all(|line| line.iter().all(|b| *b == line[0]));
    println!("pipe: {} bytes, whole lines {}", all.len(), whole(&all));
    while wait(ANY, 0).0 > 0 {}
    let written = std::fs::read("shared").unwrap();
    println!("file: {} bytes, whole lines {}", written.len(), whole(&written[19..]));
    std::fs::write("shared", "").unwrap();
}

/// `clone` as `posix_spawn` uses it: the child runs `child(arg)` on `stack` in our memory.
#[inline(never)]
fn borrow(stack: &mut [u128], child: extern "C" fn(usize) -> !, arg: usize) -> isize {
    const CLONE: usize = 56;
    // CLONE_VM | CLONE_VFORK | SIGCHLD
    let flags = 0x4111usize;
    let top = stack.as_mut_ptr_range().end;
    let pid;
    // SAFETY: the child uses its own stack and never returns, and we wait until it is gone.
    unsafe {
        std::arch::asm!(
            "syscall",
            "test eax, eax",
            "jnz 2f",
            "mov rdi, r12",
            "call r13",
            "2:",
            inlateout("rax") CLONE as isize => pid,
            in("rdi") flags,
            in("rsi") top,
            in("rdx") 0,
            in("r10") 0,
            in("r8") 0,
            in("r12") arg,
            in("r13") child,
            out("rcx") _,
            out("r11") _,
        );
    }
    pid
}

static mut SEEN: [isize; 4] = [0; 4];

fn seen(at: usize) -> isize {
    // SAFETY: one thread, and nobody has a reference.
    unsafe { (&raw const SEEN[at]).read_volatile() }
}

fn see(at: usize, value: isize) {
    // SAFETY: as above.
    unsafe { (&raw mut SEEN[at]).write_volatile(value) }
}

extern "C" fn borrower(how: usize) -> ! {
    let none = [0usize; 1];
    see(0, call(GETPID, [0; 6]));
    see(1, call(GETPPID, [0; 6]));
    call(CLOSE, [0; 6]);
    match how {
        0 => {}
        1 => {
            call(KILL, [call(GETPID, [0; 6]) as usize, 9, 0, 0, 0, 0]);
        }
        2 => see(2, call(EXECVE, [at(c"missing"), none.as_ptr() as usize, none.as_ptr() as usize, 0, 0, 0])),
        3 => {
            // Its own child, in the same memory.
            let mut stack = vec![0u128; 4096];
            let child = borrow(&mut stack, borrower, 0);
            see(3, wait(child as usize, 0).1 as isize);
        }
        4 => {
            // A mapping that the parent sees.
            see(2, call(9, [0, 4096, 3, 0x22, usize::MAX, 0]));
        }
        _ => {
            // SAFETY: a fault, which ends only the child.
            unsafe { std::ptr::null_mut::<u8>().write_volatile(1) };
        }
    }
    call(EXIT, [6, 0, 0, 0, 0, 0]);
    unreachable!()
}

fn borrowing() {
    let me = call(GETPID, [0; 6]);
    let mut stack = vec![0u128; 16384];
    for how in 0..6 {
        (0..4).for_each(|at| see(at, 0));
        let child = borrow(&mut stack, borrower, how);
        println!("{how}: child {}, parent {}", child == seen(0) || how == 3, me == seen(1) || how == 3);
        println!("  {:x} {:x}", wait(child as usize, 0).1, seen(3));
        if how == 4 {
            // SAFETY: the child mapped it for us.
            println!("  {}", unsafe { (seen(2) as *const u64).read() });
        } else {
            println!("  {}", seen(2));
        }
        show!("still open", 72, 0, 1);
    }
}

fn starting() {
    let none = [0usize; 1];
    let null = none.as_ptr() as usize;
    show!("run what is missing", EXECVE, at(c"missing"), null, null);
    show!("run a folder", EXECVE, at(c"."), null, null);
    show!("run what is not for running", EXECVE, at(c"plain"), null, null);
    show!("run nothing", EXECVE, at(c""), null, null);
    show!("run text", EXECVE, at(c"text"), null, null);
    show!("run an empty file", EXECVE, at(c"empty"), null, null);
    show!("a script without an interpreter", EXECVE, at(c"lost"), null, null);
    show!("a script that runs itself", EXECVE, at(c"itself"), null, null);
    show!("a bad path", EXECVE, usize::MAX - 8, null, null);
    show!("bad arguments", EXECVE, at(c"text"), usize::MAX - 8, null);
    let long = vec![b'a'; 200_000];
    let args = [long.as_ptr() as usize, 0];
    show!("a long argument", EXECVE, at(c"text"), args.as_ptr() as usize, null);

    let me = std::env::args().next().unwrap();
    let out = Command::new(&me).args(["child", "a", ""]).env("COLOUR", "blue").output().unwrap();
    println!("{:?}\n{}", out.status, String::from_utf8_lossy(&out.stdout));
    let mut child = Command::new(&me).arg("echo").stdin(Stdio::piped()).stdout(Stdio::piped()).spawn().unwrap();
    child.stdin.take().unwrap().write_all(b"through two pipes").unwrap();
    println!("{}", String::from_utf8(child.wait_with_output().unwrap().stdout).unwrap());
    println!("{:?}", Command::new("missing").spawn().map(drop).map_err(|e| e.kind()));
    println!("{:?}", Command::new(&me).arg("child").current_dir("missing").spawn().map(drop).map_err(|e| e.kind()));
    println!("{:?}", Command::new("./script").arg("x").status());
}

fn main() {
    let args: Vec<String> = std::env::args().skip(1).collect();
    match args.first().map(String::as_str) {
        Some("child") => {
            println!("arguments {args:?}, colour {:?}", std::env::var("COLOUR"));
            // Only the first three descriptors came along.
            for fd in 3..10 {
                assert_eq!(call(CLOSE, [fd, 0, 0, 0, 0, 0]), -9);
            }
            std::process::exit(3);
        }
        Some("echo") => {
            std::io::copy(&mut std::io::stdin(), &mut std::io::stdout()).unwrap();
        }
        _ => {
            waiting();
            telling_the_parent();
            relatives();
            sharing();
            borrowing();
            starting();
        }
    }
}
