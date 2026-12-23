// SPDX-License-Identifier: MIT OR Apache-2.0

//! For a Linux terminal: fills it with a colour, with another one after the line `hello`, and with a third one after
//! Ctrl+C. Then it ends with the next line. The terminal closes with it.

use std::io::{Write, stdin, stdout};
use std::sync::atomic::{AtomicBool, Ordering};

const SIGINT: i32 = 2;

static INTERRUPTED: AtomicBool = AtomicBool::new(false);

unsafe extern "C" {
    fn signal(number: i32, handler: extern "C" fn(i32)) -> usize;
}

extern "C" fn interrupted(_: i32) {
    INTERRUPTED.store(true, Ordering::SeqCst);
}

fn fill([red, green, blue]: [u8; 3]) {
    print!("\x1b[48;2;{red};{green};{blue}m\x1b[2J\x1b[H");
    stdout().flush().unwrap();
}

/// The next line.
fn line() -> String {
    let mut line = String::new();
    stdin().read_line(&mut line).unwrap();
    line
}

fn main() {
    // SAFETY: the handler only sets a flag.
    unsafe { signal(SIGINT, interrupted) };
    fill([0x40, 0x20, 0x90]);
    while line() != "hello\n" {}
    fill([0x90, 0x40, 0x10]);
    // Reading a line goes on after a signal.
    std::thread::spawn(|| {
        while !INTERRUPTED.load(Ordering::SeqCst) {
            std::thread::sleep(std::time::Duration::from_millis(50));
        }
        fill([0x10, 0x90, 0x60]);
    });
    line();
}
