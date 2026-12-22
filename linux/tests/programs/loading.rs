// SPDX-License-Identifier: MIT OR Apache-2.0

//! Code that is not in the program's own file: libraries (when it is linked dynamically), code that it
//! makes itself, and another program that takes its place. That one is named by the first argument,
//! and is this program again. It is started while this one has other threads.

#[macro_use]
mod call;

use call::call;
use std::os::unix::process::CommandExt;
use std::process::{Command, ExitCode};
use std::sync::{Arc, Barrier};
use std::time::Duration;

const MMAP: usize = 9;
const MPROTECT: usize = 10;
const MUNMAP: usize = 11;
const READ: usize = 1;
const WRITE: usize = 2;
const EXEC: usize = 4;
const PRIVATE: usize = 0x22;
const FIXED: usize = 0x10;
const PAGE: usize = 4096;

fn map(at: usize, pages: usize, access: usize) -> usize {
    let flags = if at == 0 { PRIVATE } else { PRIVATE | FIXED };
    let new = call(MMAP, [at, pages * PAGE, access, flags, usize::MAX, 0]);
    usize::try_from(new).expect("mmap")
}

/// Write `mov eax, value; ret`, turn the page into code, and run it.
fn make(at: usize, value: u32) -> u32 {
    let [a, b, c, d] = value.to_le_bytes();
    let code = [0xb8, a, b, c, d, 0xc3];
    // SAFETY: the page is the program's, and can be written.
    unsafe { std::ptr::copy_nonoverlapping(code.as_ptr(), at as *mut u8, code.len()) };
    assert_eq!(call(MPROTECT, [at & !(PAGE - 1), PAGE, READ | EXEC, 0, 0, 0]), 0);
    // SAFETY: a whole function is there.
    unsafe { std::mem::transmute::<usize, extern "C" fn() -> u32>(at)() }
}

fn main() -> ExitCode {
    let args: Vec<String> = std::env::args().skip(1).collect();
    println!("started with {args:?}");

    let area = map(0, 4, READ | WRITE);
    println!("made: {}", make(area + PAGE, 1000));
    for value in 0..50 {
        assert_eq!(call(MPROTECT, [area + PAGE, PAGE, READ | WRITE, 0, 0, 0]), 0);
        assert_eq!(make(area + PAGE, value), value);
    }
    println!("made 50 times in the same place");
    println!("made on the last bytes of a page: {}", make(area + 3 * PAGE - 6, 7));
    // Executable from the start, never written, over code from before.
    let empty = map(area + PAGE, 1, READ | EXEC);
    // SAFETY: readable.
    println!("new executable page holds {}", unsafe { *(empty as *const u64) });
    show!("other pages can still be written", MPROTECT, area, PAGE, READ | WRITE);
    show!("a hole", MPROTECT, area + 64 * PAGE * PAGE, PAGE, READ | EXEC);
    show!("give back", MUNMAP, area, 4 * PAGE);

    match args.first() {
        Some(next) if next != "last" => {
            // These end with this program: one that computes all the time, and one that sleeps.
            let started = Arc::new(Barrier::new(3));
            for computes in [true, false] {
                let started = started.clone();
                std::thread::spawn(move || {
                    started.wait();
                    while computes {
                        std::hint::black_box(0);
                    }
                    std::thread::sleep(Duration::from_secs(1000));
                });
            }
            started.wait();
            println!("the next program: {}", Command::new(next).arg("last").exec());
            ExitCode::FAILURE
        }
        _ => ExitCode::from(5),
    }
}
