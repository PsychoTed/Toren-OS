// SPDX-License-Identifier: MIT OR Apache-2.0

//! Namespaces for users and Linux's capabilities, in the order in which Chromium's sandbox uses them. Prints every answer.
//! With `refused`: what is refused on Toren and not on Linux.

use std::fs;
use std::io::{Read, Write};
use std::os::fd::AsRawFd;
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
const SECCOMP: usize = 317;
const NEWUSER: usize = 0x1000_0000;
const NEWNS: usize = 0x2_0000;
const NEWPID: usize = 0x2000_0000;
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
    for (name, flag) in [("NEWNS", NEWNS), ("NEWPID", NEWPID), ("NEWNET", NEWNET)] {
        child(name, CLONE, NEWUSER | flag | SIGCHLD, || {
            println!("a lock that is none")
        });
        println!("unshare {}", call(UNSHARE, [flag, 0, 0, 0, 0, 0]));
    }
    child("chroot", CLONE, NEWUSER | SIGCHLD, || {
        capget();
        show!("chroot", CHROOT, c"/proc/self/fdinfo/".as_ptr() as usize);
        show!("chroot", CHROOT, c"/".as_ptr() as usize);
    });
    show!("seccomp", SECCOMP, 1, 1, 0);
    show!("PR_SET_SECCOMP", PRCTL, 22, 2, 0);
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
    let other = std::thread::spawn(|| std::thread::sleep(std::time::Duration::from_millis(200)));
    show!("unshare with two threads", UNSHARE, NEWUSER);
    other.join().unwrap();
}
