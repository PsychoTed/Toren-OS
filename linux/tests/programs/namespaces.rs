// SPDX-License-Identifier: MIT OR Apache-2.0

//! Namespaces for users and Linux's capabilities, in the order in which Chromium's sandbox uses them. Prints every answer.
//! With `refused`: what is refused on Toren and not on Linux.

use std::fs;
use std::io::{Read, Write};
use std::os::fd::AsRawFd;
use std::os::linux::net::SocketAddrExt;
use std::os::unix::net::{SocketAddr, UnixListener, UnixStream};
use std::os::unix::process::CommandExt;
use std::process::Command;

#[macro_use]
mod call;
use call::call;

const FORK: usize = 57;
const EXIT: usize = 60;
const WAIT4: usize = 61;
const CLONE: usize = 56;
const CHROOT: usize = 161;
const CAPGET: usize = 125;
const CAPSET: usize = 126;
const PRCTL: usize = 157;
const UNSHARE: usize = 272;
const NEWUSER: usize = 0x1000_0000;
const KILL: usize = 62;
const TGKILL: usize = 234;
const SIGACTION: usize = 13;
const SETPGID: usize = 109;
const SETSID: usize = 112;
const GETPGID: usize = 121;
const GETSID: usize = 124;
const PIPE: usize = 293;
const CLOSE: usize = 3;
const WNOHANG: usize = 1;
const SIGABRT: usize = 6;
const SIGKILL: usize = 9;
const SIGTERM: usize = 15;
const SIGSTOP: usize = 19;
const SIGTSTP: usize = 20;
const NEWNS: usize = 0x2_0000;
const NEWPID: usize = 0x2000_0000;
const NEWUTS: usize = 0x400_0000;
const NEWNET: usize = 0x4000_0000;
const SIGCHLD: usize = 17;
const VERSION: u32 = 0x2008_0522;

fn write(name: &str, text: &str) {
    let path = format!("/proc/self/{name}");
    let written = fs::File::options()
        .write(true)
        .open(path)
        .map_err(|e| ("open", e.raw_os_error()))
        .and_then(|mut file| {
            file.write(text.as_bytes())
                .map_err(|e| ("write", e.raw_os_error()))
        });
    println!("{name} = {text:?}: {written:?}");
}

fn read(name: &str) {
    let mut text = String::new();
    let read =
        fs::File::open(format!("/proc/self/{name}")).and_then(|mut f| f.read_to_string(&mut text));
    println!("{name}: {:?} {text:?}", read.map_err(|e| e.raw_os_error()));
}

fn maps() {
    for name in ["uid_map", "gid_map", "setgroups"] {
        read(name);
    }
}

fn ids() {
    let ids = [102, 107, 104, 108].map(|number| call(number, [0; 6]));
    println!("ids {ids:?}");
}

fn capget() {
    let header = [VERSION, 0];
    let mut sets = [7u32; 6];
    let result = call(
        CAPGET,
        [
            header.as_ptr() as usize,
            sets.as_mut_ptr() as usize,
            0,
            0,
            0,
            0,
        ],
    );
    println!("capget {result} {sets:x?}");
}

/// Effective, permitted and inheritable.
fn capset(low: [u32; 3]) {
    let header = [VERSION, 0];
    let sets = [low[0], low[1], low[2], 0, 0, 0];
    let result = call(
        CAPSET,
        [header.as_ptr() as usize, sets.as_ptr() as usize, 0, 0, 0, 0],
    );
    println!("capset {low:x?}: {result}");
}

/// Run it in a child, and print how that ended.
fn child(what: &str, number: usize, flags: usize, run: impl FnOnce()) {
    println!("-- {what}");
    std::io::stdout().flush().unwrap();
    let pid = call(number, [flags, 0, 0, 0, 0, 0]);
    if pid == 0 {
        run();
        std::io::stdout().flush().unwrap();
        call(EXIT, [0; 6]);
    }
    if pid < 0 {
        println!("no child: {pid}");
        return;
    }
    let mut status = 0u32;
    let ended = call(
        WAIT4,
        [pid as usize, (&raw mut status) as usize, 0, 0, 0, 0],
    );
    println!("ended {} {status:x}", ended == pid);
}

fn refused() {
    for (name, flag) in [
        ("NEWNS", NEWNS),
        ("NEWUTS", NEWUTS),
        ("both", NEWPID | NEWUTS),
    ] {
        child(name, CLONE, NEWUSER | flag | SIGCHLD, || {
            println!("a lock that is none")
        });
        println!("unshare {}", call(UNSHARE, [flag, 0, 0, 0, 0, 0]));
    }
}

/// Wait for any child. Its number is only for the first of the namespace always the same.
fn wait(options: usize) -> (isize, u32) {
    let mut status = 0u32;
    let pid = call(
        WAIT4,
        [usize::MAX, (&raw mut status) as usize, options, 0, 0, 0],
    );
    (pid, status)
}

fn numbers() {
    let ids = [("pid", 39), ("tid", 186), ("parent", 110), ("group", 111)];
    println!(
        "{:?}",
        ids.map(|(name, number)| (name, call(number, [0; 6])))
    );
}

extern "C" fn caught(signal: i32) {
    println!("caught {signal}");
}

/// Programs in a namespace with numbers of its own. `outside` cannot be named there.
fn own_numbers(outside: usize, user: isize) {
    numbers();
    let thread = std::thread::spawn(|| {
        println!("another thread is another: {}", call(186, [0; 6]) > 1);
        println!("the program is {}", call(39, [0; 6]));
        show!("to the first thread", TGKILL, 1, 1, 0);
    });
    thread.join().unwrap();
    show!("kill outside", KILL, outside, 0);
    show!("group outside", GETPGID, outside);
    show!("session outside", GETSID, outside);
    show!("session", GETSID, 0);
    show!("group of the first", GETPGID, 1);
    show!("kill all", KILL, usize::MAX, 0);
    // Nothing that it does not handle ends it from inside.
    for signal in [SIGKILL, SIGTERM, SIGSTOP, SIGTSTP, SIGABRT] {
        show!("kill itself", KILL, 1, signal);
        show!("tgkill itself", TGKILL, 1, 1, signal);
    }
    let action = [caught as *const () as usize, 0x0400_0000, restorer(), 0];
    show!("handle", SIGACTION, SIGTERM, action.as_ptr() as usize, 0, 8);
    show!("kill itself", KILL, 1, SIGTERM);
    child("a child in it", FORK, 0, || {
        println!(
            "its parent {}, its group {}",
            call(110, [0; 6]),
            call(111, [0; 6])
        );
        show!("kill the first", KILL, 1, SIGKILL);
        show!("a group", SETPGID, 0, 0);
        println!("its own: {}", call(111, [0; 6]) == call(39, [0; 6]));
        show!("the group of the first", SETPGID, 0, 1);
        show!(
            "kill the group outside",
            KILL,
            0usize.wrapping_sub(outside),
            0
        );
    });
    show!("new session", SETSID, 0);
    numbers();
    show!("session", GETSID, 0);
    show!("kill its group", KILL, usize::MAX, 0);

    // An orphan comes to the first program.
    child("a parent that ends", FORK, 0, || {
        if call(FORK, [0; 6]) == 0 {
            while call(110, [0; 6]) != 1 {
                std::thread::yield_now();
            }
            call(EXIT, [7, 0, 0, 0, 0, 0]);
        }
    });
    let (pid, status) = wait(0);
    println!("orphan {} {status:x}", pid > 1);
    println!("nobody {}", wait(0).0);
    // Another namespace in it.
    let own = format!("{user} {user} 1\n");
    write("setgroups", "deny");
    write("gid_map", &own);
    write("uid_map", &own);
    child("deeper", CLONE, NEWUSER | NEWPID | SIGCHLD, || {
        numbers();
        show!("kill the one above", KILL, 2, 0);
    });
    child("faults end it", CLONE, NEWUSER | NEWPID | SIGCHLD, || {
        // SAFETY: ends the program, as it is meant to.
        unsafe { std::arch::asm!("ud2") };
    });
    child(
        "without a new one for users",
        CLONE,
        NEWPID | SIGCHLD,
        numbers,
    );
}

/// Names of sockets without a file, which belong to the network.
fn own_network() {
    let name = SocketAddr::from_abstract_name(format!("toren {}", call(39, [0; 6]))).unwrap();
    let connect = |who: &str| {
        let connected = UnixStream::connect_addr(&name).map(drop);
        println!("{who}: {:?}", connected.map_err(|e| e.raw_os_error()));
    };
    let bind = |who: &str| {
        let bound = UnixListener::bind_addr(&name);
        println!(
            "{who} binds: {:?}",
            bound.as_ref().map(drop).map_err(|e| e.raw_os_error())
        );
        bound.ok()
    };
    let _outside = bind("outside");
    connect("outside");
    child("a child with the same", FORK, 0, || {
        connect("child");
        bind("child");
    });
    child("own network", CLONE, NEWUSER | NEWNET | SIGCHLD, || {
        connect("inside");
        let _inside = bind("inside");
        connect("inside");
        child("its child", FORK, 0, || {
            connect("child inside");
            bind("child inside");
        });
        child("another one", CLONE, NEWNET | SIGCHLD, || connect("deeper"));
    });
    // An open socket still works.
    let (ours, theirs) = UnixStream::pair().unwrap();
    child(
        "a socket from before",
        CLONE,
        NEWUSER | NEWNET | SIGCHLD,
        || {
            println!("{:?}", (&theirs).write(b"x").is_ok());
        },
    );
    println!("{:?}", (&ours).read(&mut [0; 4]).unwrap());
}

fn ends_together() {
    let mut ends = [0i32; 2];
    call(PIPE, [ends.as_mut_ptr() as usize, 0, 0, 0, 0, 0]);
    let [read, write] = ends.map(|end| end as usize);
    child("the first ends", CLONE, NEWUSER | NEWPID | SIGCHLD, || {
        if call(FORK, [0; 6]) == 0 {
            loop {
                std::thread::sleep(std::time::Duration::from_secs(1));
            }
        }
    });
    call(CLOSE, [write, 0, 0, 0, 0, 0]);
    let mut byte = 0u8;
    // Until nobody has the other end any more.
    show!("the others are gone", 0, read, (&raw mut byte) as usize, 1);

    println!("-- killed from outside");
    std::io::stdout().flush().unwrap();
    let pid = call(CLONE, [NEWUSER | NEWPID | SIGCHLD, 0, 0, 0, 0, 0]);
    if pid == 0 {
        loop {
            std::thread::sleep(std::time::Duration::from_secs(1));
        }
    }
    show!("SIGTERM", KILL, pid as usize, SIGTERM);
    std::thread::sleep(std::time::Duration::from_millis(50));
    println!("still there: {:?}", wait(WNOHANG));
    show!("SIGKILL", KILL, pid as usize, SIGKILL);
    let (ended, status) = wait(0);
    println!("ended {} {status:x}", ended == pid);
}

std::arch::global_asm!("restorer: mov eax, 15", "syscall");

/// What a handler returns to. The C library has none that a program can use, so this one is here.
fn restorer() -> usize {
    unsafe extern "C" {
        fn restorer();
    }
    restorer as *const () as usize
}

fn main() {
    match std::env::args().nth(1).as_deref() {
        None => {}
        Some("started") => {
            capget();
            ids();
            maps();
            show!("dumpable", PRCTL, 3);
            show!("no new privileges", PRCTL, 39);
            return;
        }
        Some(_) => return refused(),
    }
    let user = call(102, [0; 6]);
    let own = format!("{user} {user} 1\n");

    println!("-- as it starts");
    maps();
    capget();
    capset([0, 0, 0]);
    capset([1, 0, 0]);
    capset([0, 1, 0]);
    write("uid_map", &own);
    write("setgroups", "deny");
    // Sizes of such files are not kept, and nothing is written anywhere but at the start.
    let map = fs::File::create("/proc/self/uid_map").unwrap();
    show!("truncate", 76, c"/proc/self/uid_map".as_ptr() as usize, 5);
    show!("ftruncate", 77, map.as_raw_fd() as usize, 5);
    show!("fallocate", 285, map.as_raw_fd() as usize, 0, 0, 5);
    show!(
        "pwrite",
        18,
        map.as_raw_fd() as usize,
        own.as_ptr() as usize,
        3,
        1
    );
    show!("chroot", CHROOT, c"/".as_ptr() as usize);
    show!("chroot nowhere", CHROOT, c"/none".as_ptr() as usize);
    show!("unshare nothing", UNSHARE, 0);
    show!("unshare unknown", UNSHARE, 1);
    show!("dumpable", PRCTL, 3);
    show!("set dumpable", PRCTL, 4, 0);
    show!("dumpable", PRCTL, 3);
    show!("set dumpable", PRCTL, 4, 5);
    show!("set dumpable", PRCTL, 4, 1);
    show!("no new privileges", PRCTL, 39);
    show!("set no new privileges", PRCTL, 38, 0);
    show!("set no new privileges", PRCTL, 38, 1, 1);
    show!("set no new privileges", PRCTL, 38, 1);
    show!("no new privileges", PRCTL, 39);

    // How Chromium finds out which kinds there are.
    let kinds = ["net", "pid", "user"];
    println!(
        "kinds {:?}",
        kinds.map(|kind| fs::exists(format!("/proc/self/ns/{kind}")).unwrap())
    );

    child("Chromium's first look", CLONE, NEWUSER | SIGCHLD, || {
        ids();
        maps();
        capget();
        write("setgroups", "deny");
        write("gid_map", &own);
        write("uid_map", &own);
        ids();
        maps();
        capset([0, 0, 0]);
        capget();
        show!("unshare", UNSHARE, NEWUSER);
        maps();
        capget();
        write("setgroups", "deny");
        write("gid_map", &own);
        write("uid_map", &own);
        // CAP_SYS_ADMIN alone, as the zygote for its next child.
        capset([1 << 21, 1 << 21, 0]);
        capget();
        child("a child", FORK, 0, || {
            capget();
            ids();
        });
        capset([1 << 18, 1 << 18, 0]);
        capset([0, 0, 0]);
        capset([1 << 21, 1 << 21, 0]);
    });
    child("maps that are refused", FORK, 0, || {
        show!("unshare", UNSHARE, NEWUSER);
        write("gid_map", &own);
        write("uid_map", "0 0 1\n");
        write("uid_map", "1 2\n");
        write("uid_map", "a b c\n");
        write("uid_map", &format!("{user} {user} 0\n"));
        write("uid_map", &format!("{user} {user} 2\n"));
        write("setgroups", "maybe");
        write("setgroups", "allow");
        write("setgroups", "deny\n");
        write("setgroups", "allow");
        write("uid_map", &own);
        write("uid_map", &own);
        ids();
        show!("unshare without a map for groups", UNSHARE, NEWUSER);
        capset([0, 0, 0]);
        write("gid_map", &own);
        maps();
    });
    child("a program that it starts", FORK, 0, || {
        show!("unshare", UNSHARE, NEWUSER);
        write("uid_map", &own);
        show!("set dumpable", PRCTL, 4, 0);
        std::io::stdout().flush().unwrap();
        let program = std::env::args().next().unwrap();
        println!("{}", Command::new(program).arg("started").exec());
    });
    child("in each other", FORK, 0, || {
        for depth in 0.. {
            let result = call(UNSHARE, [NEWUSER, 0, 0, 0, 0, 0]);
            if result != 0 {
                println!("{} {result}", depth > 20);
                break;
            }
            for (name, text) in [("setgroups", "deny"), ("gid_map", &own), ("uid_map", &own)] {
                fs::write(format!("/proc/self/{name}"), text).unwrap();
            }
        }
    });
    show!("own numbers without the right", CLONE, NEWPID | SIGCHLD);
    let own_number = call(39, [0; 6]) as usize;
    child("own numbers", CLONE, NEWUSER | NEWPID | SIGCHLD, || {
        own_numbers(own_number, user);
    });
    show!("own numbers for its child without the right", UNSHARE, NEWPID);
    child("own numbers for its child", CLONE, NEWUSER | SIGCHLD, || {
        show!("unshare", UNSHARE, NEWPID);
        show!("again", UNSHARE, NEWPID);
        show!("deeper", CLONE, NEWPID | SIGCHLD);
        println!("a thread {}", std::thread::Builder::new().spawn(|| ()).is_err());
        child("the first", FORK, 0, || {
            numbers();
            child("its child", FORK, 0, || println!("{}", call(39, [0; 6]) > 1));
        });
        // Its namespace has ended.
        show!("the next", FORK);
    });
    show!("own network without the right", CLONE, NEWNET | SIGCHLD);
    ends_together();
    own_network();
    let other = std::thread::spawn(|| std::thread::sleep(std::time::Duration::from_millis(200)));
    show!("unshare with two threads", UNSHARE, NEWUSER);
    other.join().unwrap();
}
