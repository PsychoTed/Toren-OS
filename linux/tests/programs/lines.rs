// SPDX-License-Identifier: MIT OR Apache-2.0

//! Reads lines and prints each one backwards, until the end of the input or the line `end`.

use std::io::{BufRead, stdin};
use std::process::exit;

fn main() {
    println!("lines:");
    for line in stdin().lock().lines() {
        let line = line.unwrap();
        if line == "end" {
            exit(3);
        }
        println!("{}", line.chars().rev().collect::<String>());
    }
}
