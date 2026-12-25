// SPDX-License-Identifier: MIT OR Apache-2.0
//! The app in the test repository. It says what it finds where it runs (the QEMU case `usb-net`, tests/usb_net.py), without a
//! C library, so that it stays small. Nobody relocates it, so it has no pointers in its data.
#![no_std]
#![no_main]

use core::arch::{asm, global_asm};
use core::ffi::CStr;
use core::mem::MaybeUninit;

const READ: usize = 0;
const WRITE: usize = 1;
const OPEN: usize = 2;
const SOCKET: usize = 41;
const CONNECT: usize = 42;
const EXIT: usize = 60;
const RENAME: usize = 82;

const APPEND: usize = 0o2000 | 0o100 | 2;

global_asm!(
    ".globl _start",
    "_start:",
    "and rsp, -16",
    "call {main}",
    "ud2",
    main = sym main
);

fn call(number: usize, args: [usize; 3]) -> isize {
    let answer;
    // SAFETY: the callers' arguments point to their own memory, or are numbers.
    unsafe {
        asm!("syscall", inlateout("rax") number => answer, in("rdi") args[0], in("rsi") args[1], in("rdx") args[2],
            lateout("rcx") _, lateout("r11") _);
    }
    answer
}

fn write(file: usize, text: &[u8]) {
    call(WRITE, [file, text.as_ptr() as usize, text.len()]);
}

fn open(path: &CStr, flags: usize) -> isize {
    call(OPEN, [path.as_ptr() as usize, flags, 0o644])
}

fn say(what: &str, number: isize) {
    let number = number.unsigned_abs();
    let digits = [
        b'0' + (number / 10 % 10) as u8,
        b'0' + (number % 10) as u8,
        b'\n',
    ];
    write(1, what.as_bytes());
    write(1, &digits);
}

/// Shows the first bytes of a file, at most 64. Returns how many, or the error.
fn show(path: &CStr) -> isize {
    let mut text = [const { MaybeUninit::<u8>::uninit() }; 64];
    let file = open(path, 0);
    let read = call(
        READ,
        [file as usize, text.as_mut_ptr() as usize, text.len()],
    );
    if let Some(text) = text.get(..read as usize) {
        // SAFETY: the system wrote so many.
        write(1, unsafe { &*(&raw const *text as *const [u8]) });
    }
    read
}

/// Says who this is to the session bus. Returns how long the answer is.
fn greet_bus() -> isize {
    // The kind of address, and the path.
    let address = b"\x01\0/run/flatpak/bus";
    let bus = call(SOCKET, [1, 1, 0]) as usize;
    let connected = call(CONNECT, [bus, address.as_ptr() as usize, address.len()]);
    if connected != 0 {
        return connected;
    }
    // User 1000, in the hexadecimal digits of its digits.
    write(bus, b"\0AUTH EXTERNAL 31303030\r\n");
    let mut answer = [const { MaybeUninit::<u8>::uninit() }; 64];
    call(READ, [bus, answer.as_mut_ptr() as usize, answer.len()])
}

extern "C" fn main() -> ! {
    show(c"/app/share/text");
    show(c"/etc/platform");
    show(c"/etc/passwd");
    let own = open(c"/home/times", APPEND);
    write(own as usize, b"x");
    say(" times started: ", show(c"/home/times"));
    say("a new file of the app: ", open(c"/app/new", APPEND));
    say("a file of the app to write: ", open(c"/app/share/text", 1));
    let paths = [c"/home/times", c"/tmp/times"].map(|path| path.as_ptr() as usize);
    say(
        "moved out of the data: ",
        call(RENAME, [paths[0], paths[1], 0]),
    );
    say("the files of the user: ", open(c"/user", 0));
    say("bytes from the bus: ", greet_bus());
    call(EXIT, [0; 3]);
    loop {}
}

#[panic_handler]
fn panic(_: &core::panic::PanicInfo<'_>) -> ! {
    loop {}
}
