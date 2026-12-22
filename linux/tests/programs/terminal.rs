// SPDX-License-Identifier: MIT OR Apache-2.0

//! Asks its terminal and changes it: a prompt on the line of the answer, a word that is not shown, and
//! then each key at once until `q`. Without a terminal it only says so.

#[macro_use]
mod call;

use call::call;
use std::io::{IsTerminal, Read, Write, stdin, stdout};

const IOCTL: usize = 16;
const TCGETS: usize = 0x5401;
const TCSETS: usize = 0x5402;
const TCSETSF: usize = 0x5404;
const TIOCGWINSZ: usize = 0x5413;
// In the byte of `struct termios` that has the lowest of the local flags.
const LOCAL: usize = 12;
const SIGNALS: u8 = 1;
const LINES: u8 = 2;
const ECHO: u8 = 8;
// Where Enter becomes a line feed.
const INPUT: usize = 1;
const TIME: usize = 17 + 5;
const LEAST: usize = 17 + 6;

fn set(how: usize, settings: &[u8; 36]) {
    assert_eq!(call(IOCTL, [0, how, settings.as_ptr() as usize, 0, 0, 0]), 0);
}

fn line(prompt: &str) -> String {
    print!("{prompt}");
    stdout().flush().unwrap();
    let mut line = String::new();
    stdin().read_line(&mut line).unwrap();
    line
}

fn main() {
    println!("terminal: {} {}", stdin().is_terminal(), stdout().is_terminal());
    let (mut old, mut size) = ([0_u8; 36], [0_u8; 8]);
    if call(IOCTL, [0, TCGETS, old.as_mut_ptr() as usize, 0, 0, 0]) != 0 {
        return;
    }
    show!("size", IOCTL, 1, TIOCGWINSZ, size.as_mut_ptr() as usize);
    println!("settings: {old:?}");
    println!("name {:?}", line("name? "));
    let mut hidden = old;
    hidden[LOCAL] &= !ECHO;
    set(TCSETS, &hidden);
    println!("word {:?}", line("word? "));

    let mut raw = old;
    raw[LOCAL] &= !(SIGNALS | LINES | ECHO);
    raw[INPUT] &= !1;
    set(TCSETSF, &raw);
    println!("keys:");
    let mut keys = [0; 8];
    loop {
        let n = stdin().read(&mut keys).unwrap();
        println!("{:?}", &keys[..n]);
        if keys[0] == b'q' {
            break;
        }
    }
    (raw[LEAST], raw[TIME]) = (0, 1);
    set(TCSETS, &raw);
    println!("nothing: {}", stdin().read(&mut keys).unwrap());
    set(TCSETS, &old);
    println!("ab\x08c");
    println!("end");
}
