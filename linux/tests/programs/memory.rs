// SPDX-License-Identifier: MIT OR Apache-2.0

//! Memory that can be written and executed, the GS register, and the links below `/proc`.

#[macro_use]
mod call;

use call::call;
use std::arch::asm;
use std::fs::{self, File};
use std::io::Write;
use std::os::fd::AsRawFd;
use std::process;
use std::thread;

const READ: usize = 0;
const MMAP: usize = 9;
const MPROTECT: usize = 10;
const MADVISE: usize = 28;
const FORK: usize = 57;
const EXIT: usize = 60;
const WAIT4: usize = 61;
const ARCH_PRCTL: usize = 158;

const PAGE: usize = 4096;
const READ_WRITE: usize = 3;
const READ_EXECUTE: usize = 5;
const ALL: usize = 7;
const PRIVATE_ANONYMOUS: usize = 0x22;

const SET_GS: usize = 0x1001;
const GET_GS: usize = 0x1004;

/// `mov eax, value; ret`
fn returns(value: u32) -> [u8; 6] {
    let [a, b, c, d] = value.to_le_bytes();
    [0xB8, a, b, c, d, 0xC3]
}

fn write(at: usize, code: &[u8]) {
    // SAFETY: the callers pass addresses in their own mappings, which nothing else uses.
    unsafe { std::ptr::copy_nonoverlapping(code.as_ptr(), at as *mut u8, code.len()) };
}

fn run(at: usize) -> u32 {
    // SAFETY: there is a function there, made by `returns` or like it.
    unsafe { std::mem::transmute::<usize, extern "C" fn() -> u32>(at)() }
}

fn map(pages: usize, access: usize) -> usize {
    let none = usize::MAX;
    let at = call(MMAP, [0, pages * PAGE, access, PRIVATE_ANONYMOUS, none, 0]);
    assert!(at > 0, "mmap: {at}");
    at as usize
}

fn written_and_run() {
    let at = map(3, ALL);
    for value in [1, 2, 3] {
        write(at, &returns(value));
        println!("code: {}", run(at));
    }
    // Code that writes into the next page of the same mapping, and then goes on there:
    // `mov rax, next; mov dword [rax], first bytes; mov word [rax + 4], the rest; jmp rax`
    let next = at + PAGE;
    let [a, b, c, d, e, f] = returns(4);
    let mut code = vec![0x48, 0xB8];
    code.extend((next as u64).to_le_bytes());
    code.extend([0xC7, 0x00, a, b, c, d]);
    code.extend([0x66, 0xC7, 0x40, 0x04, e, f]);
    code.extend([0xFF, 0xE0]);
    write(at, &code);
    for _ in 0..3 {
        println!("code that writes code: {}", run(at));
    }
    // An instruction with its first bytes on one page and the last on the next.
    let edge = next - 3;
    write(edge, &returns(5));
    println!("across two pages: {}", run(edge));

    // The system writes where code ran just now, and reads it.
    let name = "code";
    fs::write(name, returns(6)).unwrap();
    let mut file = File::options().read(true).write(true).open(name).unwrap();
    fs::remove_file(name).unwrap();
    show!("read", READ, file.as_raw_fd() as usize, at, 6);
    println!("code from a file: {}", run(at));
    // SAFETY: mapped above.
    file.write_all(unsafe { std::slice::from_raw_parts(at as *const u8, 6) })
        .unwrap();

    show!("mprotect to code", MPROTECT, at, PAGE, READ_EXECUTE);
    println!("still there: {}", run(at));
    let zeroes = File::open("/dev/zero").unwrap();
    show!("read into code", READ, zeroes.as_raw_fd() as usize, at, 6);
    show!("mprotect to data", MPROTECT, at, PAGE, READ_WRITE);
    show!("mprotect to both", MPROTECT, at, 2 * PAGE, ALL);
    println!("still there: {}", run(at));
    show!("madvise", MADVISE, at, PAGE, 4);
    // SAFETY: mapped above.
    println!("empty: {}", unsafe { *(at as *const u32) });
    write(at, &returns(7));
    println!("code: {}", run(at));

    let status = child(|| {
        assert_eq!(run(at), 7);
        write(at, &returns(8));
        run(at)
    });
    println!("a child: {status:#x}, here: {}", run(at));

    // One thread runs what another one replaces.
    let other = at + 2 * PAGE;
    write(other, &returns(9));
    thread::scope(|scope| {
        let runs = scope.spawn(|| (0..200).map(|_| run(other)).all(|value| value == 9));
        for i in 0..200u32 {
            write(other + 64, &i.to_le_bytes());
        }
        println!("all the same: {}", runs.join().unwrap());
    });
}

/// Two mappings that together are larger than the machine's memory in Toren's test, and of which little is used.
fn mostly_unused() {
    const PAGES: usize = 300 << 8;
    let data = map(PAGES, READ_WRITE);
    let code = map(PAGES, 0);
    show!("all of it to code", MPROTECT, code, PAGES * PAGE, ALL);
    let middle = PAGES / 2 * PAGE;
    write(code + middle, &returns(10));
    println!("code in the middle: {}", run(code + middle));
    let word = |at: usize| {
        // SAFETY: mapped above.
        unsafe { *((data + at) as *const u32) }
    };
    write(data + middle, &[1, 2, 3, 4]);
    println!(
        "{:#x} {:#x} {:#x}",
        word(0),
        word(middle),
        word(middle + PAGE)
    );
    // The system is the first one to write there.
    let zeroes = File::open("/dev/zero").unwrap();
    show!(
        "read",
        READ,
        zeroes.as_raw_fd() as usize,
        data + middle / 2,
        3 * PAGE
    );
    let status = child(|| {
        write(data + 8 * PAGE, &[5]);
        word(middle) + word(8 * PAGE)
    });
    println!("a child: {status:#x}, here: {:#x}", word(8 * PAGE));
    show!("madvise", MADVISE, data, PAGES * PAGE, 4);
    println!("empty: {}", word(middle));
}

/// The status of a child that ends with this result.
fn child(run: impl FnOnce() -> u32) -> i32 {
    match call(FORK, [0; 6]) {
        0 => {
            call(EXIT, [run() as usize, 0, 0, 0, 0, 0]);
            unreachable!()
        }
        pid => {
            assert!(pid > 0);
            let mut status = 0i32;
            call(WAIT4, [pid as usize, &raw mut status as usize, 0, 0, 0, 0]);
            status
        }
    }
}

fn first_word() -> u64 {
    let value;
    // SAFETY: GS points to an array of the callers.
    unsafe { asm!("mov {}, gs:[0]", out(reg) value, options(readonly, nostack)) };
    value
}

fn gs() {
    let (mine, others) = ([11u64, 12], [21u64]);
    let set = |to: &[u64]| call(ARCH_PRCTL, [SET_GS, to.as_ptr() as usize, 0, 0, 0, 0]);
    let mut base = 1u64;
    show!("GS", ARCH_PRCTL, GET_GS, &raw mut base as usize);
    println!("at the start: {base}");
    println!("set: {}, first word: {}", set(&mine), first_word());
    show!("GS", ARCH_PRCTL, GET_GS, &raw mut base as usize);
    println!("as set: {}", base == mine.as_ptr() as u64);
    thread::scope(|scope| {
        let there = scope.spawn(|| (first_word(), set(&others), first_word()));
        println!("a thread: {:?}", there.join().unwrap());
    });
    println!("here still: {}", first_word());
    println!("a child: {:#x}", child(|| first_word() as u32));
    show!("in the kernel", ARCH_PRCTL, SET_GS, 1 << 63);
    show!("to a bad address", ARCH_PRCTL, GET_GS, 8);
    println!("after that: {}", first_word());
    // Its faults do not change GS, nor any other register.
    written_and_run();
    mostly_unused();
    println!("after faults: {}", first_word());
}

fn links() {
    let me = fs::read_link("/proc/self/exe").unwrap();
    println!("the same: {}", me == std::env::current_exe().unwrap());
    let number = fs::read_link("/proc/self").unwrap();
    println!(
        "a number: {}",
        number.as_os_str() == &*process::id().to_string()
    );
    let by_number = format!("/proc/{}/exe", process::id());
    println!("by number: {}", me == fs::read_link(by_number).unwrap());
    for path in ["/proc", &format!("/proc/{}", process::id()), "/proc/exe"] {
        let error = fs::read_link(path).unwrap_err();
        println!("no link: {:?}", error.raw_os_error());
    }
}

fn main() {
    written_and_run();
    gs();
    links();
}
