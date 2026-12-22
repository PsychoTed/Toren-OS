// SPDX-License-Identifier: MIT OR Apache-2.0
//! How long things take, one line each (docs/COMPATIBILITY.md, "On Toren"). With an argument it does each
//! of them once and prints no times, so that the output can be compared.

use std::fs;
use std::hint::black_box;
use std::io::Write;
use std::sync::mpsc;
use std::thread;
use std::time::Instant;

unsafe extern "C" {
    fn getppid() -> i32;
}

const FILE: &str = "tmp/speed";

fn time(what: &str, times: u32, mut f: impl FnMut()) {
    if std::env::args().len() > 1 {
        f();
        println!("{what}");
        return;
    }
    let start = Instant::now();
    for _ in 0..times {
        f();
    }
    let each = start.elapsed().as_nanos() / u128::from(times);
    println!("{what:<40} {:>9}.{:03} us", each / 1000, each % 1000);
}

fn main() {
    time("a system call (getppid)", 200_000, || {
        // SAFETY: takes nothing and changes nothing.
        black_box(unsafe { getppid() });
    });
    for (what, stack) in [
        ("thread started and joined", 2 << 20),
        ("the same with a stack of 64 KiB", 64 << 10),
    ] {
        time(what, 500, || {
            let new = thread::Builder::new().stack_size(stack).spawn(|| ());
            new.unwrap().join().unwrap();
        });
    }
    let (to, from_main) = mpsc::channel::<()>();
    let (back, from_thread) = mpsc::channel::<()>();
    let other = thread::spawn(move || {
        while from_main.recv().is_ok() {
            back.send(()).unwrap();
        }
    });
    time("there and back between two threads", 5_000, || {
        to.send(()).unwrap();
        from_thread.recv().unwrap();
    });
    drop(to);
    other.join().unwrap();

    let data = vec![7u8; 64 << 10];
    let _ = fs::create_dir("tmp");
    let mut file = fs::File::create(FILE).unwrap();
    let mut written = 0;
    time("64 KiB written to a file", 8, || {
        file.write_all(&data).unwrap();
        written += data.len();
    });
    time("the file saved (fsync)", 1, || file.sync_all().unwrap());
    time("all of the file read back", 4, || {
        assert_eq!(fs::read(FILE).unwrap().len(), written);
    });
    fs::remove_file(FILE).unwrap();
}
