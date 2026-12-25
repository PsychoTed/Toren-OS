// SPDX-License-Identifier: MIT OR Apache-2.0

//! A program that takes all the shared memory that it can get, and others that go on meanwhile. Linux gives it all that
//! it asks for here. Another system may refuse, but it has to say so, and only to this one program.

#[macro_use]
mod call;

use call::call;
use std::env;
use std::io::{Read, Write};
use std::process::{Command, Stdio};

const CLOSE: usize = 3;
const MMAP: usize = 9;
const FTRUNCATE: usize = 77;
const MEMFD_CREATE: usize = 319;
const READ_WRITE: usize = 3;
const SHARED: usize = 1;
const PAGE: usize = 4096;
/// More than there is room for on Toren.
const MOST: usize = 900;
const ENOMEM: isize = -12;

/// A page of a file in memory, which stays as long as the program.
fn take() -> Result<*mut u64, isize> {
    let name = c"greedy".as_ptr() as usize;
    let file = call(MEMFD_CREATE, [name, 0, 0, 0, 0, 0]);
    assert!(file >= 0, "memfd_create: {file}");
    let file = file as usize;
    assert_eq!(call(FTRUNCATE, [file, PAGE, 0, 0, 0, 0]), 0);
    let at = call(MMAP, [0, PAGE, READ_WRITE, SHARED, file, 0]);
    assert_eq!(call(CLOSE, [file, 0, 0, 0, 0, 0]), 0);
    if at < 0 { Err(at) } else { Ok(at as *mut u64) }
}

fn use_pages(count: usize) {
    for i in 0..count as u64 {
        let page = take().unwrap();
        // SAFETY: the page was just mapped, and only this uses it.
        unsafe {
            assert_eq!(page.read_volatile(), 0);
            page.write_volatile(i);
            assert_eq!(page.read_volatile(), i);
        }
    }
}

fn greedy() {
    let mut taken = Vec::new();
    while taken.len() < MOST {
        match take() {
            Ok(page) => taken.push(page),
            Err(e) => {
                assert_eq!(e, ENOMEM);
                break;
            }
        }
    }
    assert!(taken.len() > 20, "only {}", taken.len());
    // What it has goes on working.
    for (i, page) in taken.iter().enumerate() {
        // SAFETY: `take` mapped it.
        unsafe { page.write_volatile(i as u64) };
    }
    for (i, page) in taken.iter().enumerate() {
        // SAFETY: as above.
        assert_eq!(unsafe { page.read_volatile() }, i as u64);
    }
    println!("it has all that it gets");
    std::io::stdin().read_exact(&mut [0]).unwrap();
}

fn start(what: &str) -> Command {
    let mut command = Command::new(env::current_exe().unwrap());
    command.arg(what);
    command
}

fn main() {
    match env::args().nth(1).as_deref() {
        Some("greedy") => return greedy(),
        Some("other") => return use_pages(2),
        _ => {}
    }
    let mut greedy = start("greedy");
    let mut greedy = greedy
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .spawn()
        .unwrap();
    let mut said = [0; 24];
    let out = greedy.stdout.as_mut().unwrap();
    out.read_exact(&mut said).unwrap();
    println!("the greedy program: {}", String::from_utf8_lossy(&said));
    use_pages(4);
    println!("this one has pages");
    for _ in 0..3 {
        println!("another one: {:?}", start("other").status().unwrap());
    }
    greedy.stdin.take().unwrap().write_all(b"x").unwrap();
    println!("the greedy one ends: {:?}", greedy.wait().unwrap());
    use_pages(20);
    println!("there is room again");
}
