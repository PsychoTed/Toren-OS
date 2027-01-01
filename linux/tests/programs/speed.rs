// SPDX-License-Identifier: MIT OR Apache-2.0
//! How long things take, one line each (docs/COMPATIBILITY.md, "On Toren"): the shortest of several rounds, which
//! what else the computer does changes least. With `once` it does each
//! of them once and prints no times, so that the output can be compared.

use std::fs;
use std::hint::black_box;
use std::io::{Read, Seek, SeekFrom, Write};
use std::os::unix::net::UnixStream;
use std::sync::mpsc;
use std::thread;
use std::time::{Duration, Instant};

unsafe extern "C" {
    fn getppid() -> i32;
    fn fork() -> i32;
    fn waitpid(pid: i32, status: *mut i32, options: i32) -> i32;
}

const FILE: &str = "tmp/speed";

fn time(what: &str, rounds: u32, times: u32, mut f: impl FnMut()) {
    if std::env::args().any(|arg| arg == "once") {
        f();
        println!("{what}");
        return;
    }
    let round = |_| {
        let start = Instant::now();
        for _ in 0..times {
            f();
        }
        start.elapsed().as_nanos() / u128::from(times)
    };
    let each = (0..rounds).map(round).min().unwrap_or(0);
    println!("{what:<40} {:>9}.{:03} us", each / 1000, each % 1000);
}

/// As a browser takes a film apart: it looks for each picture, and reads a little there.
fn take_apart(file: &mut fs::File) {
    let mut piece = [0u8; 8 << 10];
    let last = file.metadata().unwrap().len() - piece.len() as u64;
    for at in 0..40u64 {
        file.seek(SeekFrom::Start(at * 12_000 % last)).unwrap();
        file.read_exact(&mut piece).unwrap();
        assert!(piece.iter().all(|byte| *byte == 7));
    }
}

fn main() {
    time("a system call (getppid)", 10, 20_000, || {
        // SAFETY: takes nothing and changes nothing.
        black_box(unsafe { getppid() });
    });
    time("reading the clock", 10, 20_000, || {
        black_box(Instant::now());
    });
    for (what, stack) in [
        ("thread started and joined", 2 << 20),
        ("the same with a stack of 64 KiB", 64 << 10),
    ] {
        time(what, 10, 50, || {
            let new = thread::Builder::new().stack_size(stack).spawn(|| ());
            new.unwrap().join().unwrap();
        });
    }
    // Every page of it is touched, so this shows what getting them one by one costs.
    time("2 MiB of new memory, all written", 10, 10, || {
        drop(black_box(vec![1u8; 2 << 20]));
    });
    let (to, from_main) = mpsc::channel::<()>();
    let (back, from_thread) = mpsc::channel::<()>();
    let other = thread::spawn(move || {
        while from_main.recv().is_ok() {
            back.send(()).unwrap();
        }
    });
    time("there and back between two threads", 10, 500, || {
        to.send(()).unwrap();
        from_thread.recv().unwrap();
    });
    drop(to);
    other.join().unwrap();
    // As a graphics driver does while it waits for the card.
    time("a sleep of 160 us", 10, 20, || {
        thread::sleep(Duration::from_micros(160));
    });

    let data = vec![7u8; 64 << 10];
    let _ = fs::create_dir("tmp");
    let mut file = fs::File::create(FILE).unwrap();
    let mut written = 0;
    time("64 KiB written to a file", 8, 1, || {
        file.write_all(&data).unwrap();
        written += data.len();
    });
    time("the file saved (fsync)", 1, 1, || file.sync_all().unwrap());
    time("all of the file read back", 4, 1, || {
        assert_eq!(fs::read(FILE).unwrap().len(), written);
    });
    let mut film = fs::File::open(FILE).unwrap();
    time("40 pieces of 8 KiB of it, each looked for", 10, 1, || {
        take_apart(&mut film);
    });
    // The same by another process, which has got the open file, and after a moment is the last one to have it.
    // SAFETY: there are no other threads now, and the child only reads the file and prints.
    let reader = unsafe { fork() };
    if reader == 0 {
        time("the same with a file from another process", 10, 1, || {
            take_apart(&mut film);
        });
        std::process::exit(0);
    }
    drop(film);
    let mut status = 0;
    // SAFETY: `status` is as large as the system writes.
    assert_eq!(unsafe { waitpid(reader, &mut status, 0) }, reader);
    assert_eq!(status, 0);
    // Each of these is a question to another program of Toren, which the caller sleeps to hear from.
    let look = || {
        black_box(fs::metadata(FILE).unwrap());
    };
    time("a file looked up", 10, 200, look);
    let (mut from, mut into) = std::io::pipe().unwrap();
    let mut byte = [0u8];
    time("a byte through a pipe", 10, 200, || {
        into.write_all(&[1]).unwrap();
        from.read_exact(&mut byte).unwrap();
    });
    // As browsers do it. Each of the two sleeps until the other one has written.
    let (mut here, mut there) = UnixStream::pair().unwrap();
    let other = thread::spawn(move || {
        let mut byte = [0u8];
        while there.read(&mut byte).unwrap() == 1 {
            there.write_all(&byte).unwrap();
        }
    });
    let mut there_and_back = || {
        here.write_all(&[1]).unwrap();
        here.read_exact(&mut byte).unwrap();
    };
    time("there and back through a pair of sockets", 10, 200, || {
        there_and_back()
    });
    // All of a program's threads need what the library has for one of them at a time.
    time("the same while a 3rd thread looks files up", 5, 1, || {
        thread::scope(|s| {
            s.spawn(|| (0..200).for_each(|_| look()));
            (0..200).for_each(|_| there_and_back());
        });
    });
    drop(here);
    other.join().unwrap();
    let together = |threads: usize, f: &(dyn Fn(usize) + Sync)| {
        thread::scope(|s| {
            for n in 0..threads {
                s.spawn(move || f(n));
            }
        });
    };
    time("4 threads look 200 files up each", 10, 1, || {
        together(4, &|_| (0..200).for_each(|_| look()));
    });
    // Three threads that only count, which must not wait for the one that asks.
    time("3 threads count, a 4th looks files up", 10, 1, || {
        together(4, &|n| match n {
            0 => (0..200).for_each(|_| look()),
            _ => drop(black_box(
                (0..5_000_000u32).fold(0, |a, b| black_box(a ^ b)),
            )),
        });
    });
    fs::remove_file(FILE).unwrap();
}
