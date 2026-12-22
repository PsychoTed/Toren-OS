// SPDX-License-Identifier: MIT OR Apache-2.0

//! Reads lines and prints each one backwards, until the end of the input or the line `end`. The
//! second line is read by another thread, while more threads wait for other things.

use std::io::{Lines, StdinLock, stdin};
use std::process::exit;
use std::sync::mpsc;
use std::thread;
use std::time::Duration;

/// False when there are no more lines.
fn answer(lines: &mut Lines<StdinLock<'static>>) -> bool {
    let Some(line) = lines.next() else {
        return false;
    };
    let line = line.unwrap();
    if line == "end" {
        exit(3);
    }
    println!("{}", line.chars().rev().collect::<String>());
    true
}

fn main() {
    println!("lines:");
    let mut lines = stdin().lines();
    if !answer(&mut lines) {
        return;
    }
    thread::spawn(|| {
        loop {
            thread::sleep(Duration::from_millis(5));
        }
    });
    let (sender, receiver) = mpsc::channel::<bool>();
    // The input is locked for each read alone, so that another thread can go on with it.
    drop(lines);
    thread::spawn(move || sender.send(answer(&mut stdin().lines())));
    if receiver.recv().unwrap() {
        let mut lines = stdin().lines();
        while answer(&mut lines) {}
    }
}
