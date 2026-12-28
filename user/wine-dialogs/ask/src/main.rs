// SPDX-License-Identifier: MIT OR Apache-2.0
//! `ask FILE HOW NAME LABEL [ENDING...]`: opens the desktop's own file dialog for a Windows program, through the portal of the
//! file chooser on the session bus, and writes what the user picked to FILE. `../dll` starts it, because a Windows program
//! cannot reach the bus: Wine has no Unix sockets for them.
//!
//! HOW is `open` or `save`. NAME is the proposed name, and the endings are those of the files that the dialog shows,
//! which the program calls LABEL. FILE gets `0` and then the path of the file. `1` is that the user
//! picked nothing, and anything else that there was no answer. It has its name only when all of it is there.
//!
//! It has no C library, so that it is small: it is a part of `linux-runtime`.
#![no_std]
#![no_main]

extern crate alloc;

use alloc::ffi::CString;
use alloc::string::String;
use alloc::vec::Vec;
use core::alloc::{GlobalAlloc, Layout};
use core::arch::{asm, global_asm};
use core::cell::UnsafeCell;
use core::ffi::{CStr, c_char};
use core::sync::atomic::{AtomicPtr, AtomicUsize, Ordering};
use toren_bus::ask::{Asking, Reply};
use toren_bus::portal::{Question, Wanted};

const READ: usize = 0;
const WRITE: usize = 1;
const OPEN: usize = 2;
const CLOSE: usize = 3;
const SOCKET: usize = 41;
const CONNECT: usize = 42;
const EXIT: usize = 60;
const RENAME: usize = 82;
const GETUID: usize = 102;

const INTERRUPTED: isize = -4;
/// Write, create, and it must not be there.
const NEW: usize = 0o1 | 0o100 | 0o200;
/// The kind of address, and the path (`DBUS_SESSION_BUS_ADDRESS` in every app, `user/linux-runtime/src/app.rs`).
const BUS: &[u8] = b"\x01\0/run/flatpak/bus";

global_asm!(
    ".globl _start",
    "_start:",
    "mov rdi, rsp",
    "and rsp, -16",
    "call {main}",
    "ud2",
    main = sym main
);

fn call(number: usize, args: [usize; 3]) -> isize {
    let mut answer;
    loop {
        // SAFETY: the callers' arguments point to their own memory, or are numbers.
        unsafe {
            asm!("syscall", inlateout("rax") number => answer, in("rdi") args[0], in("rsi") args[1], in("rdx") args[2],
                lateout("rcx") _, lateout("r11") _);
        }
        if answer != INTERRUPTED {
            return answer;
        }
    }
}

fn write(file: usize, mut data: &[u8]) -> Option<()> {
    while !data.is_empty() {
        let len = call(WRITE, [file, data.as_ptr() as usize, data.len()]);
        data = data.get(usize::try_from(len).ok().filter(|len| *len > 0)?..)?;
    }
    Some(())
}

/// Memory that is never given back: this runs for one question.
struct Room {
    bytes: UnsafeCell<[u8; ROOM]>,
    used: AtomicUsize,
}

const ROOM: usize = 1 << 20;

// SAFETY: `used` gives every part to one caller only.
unsafe impl Sync for Room {}

// SAFETY: every allocation is a part of `bytes` that no other one has.
unsafe impl GlobalAlloc for Room {
    unsafe fn alloc(&self, layout: Layout) -> *mut u8 {
        let start = self.bytes.get() as usize;
        let used = self.used.load(Ordering::Relaxed);
        let place = start
            .checked_add(used)
            .and_then(|at| at.checked_next_multiple_of(layout.align()))
            .map(|at| at - start);
        let end = place.and_then(|place| place.checked_add(layout.size()));
        match (place, end) {
            (Some(place), Some(end)) if end <= ROOM => {
                self.used.store(end, Ordering::Relaxed);
                // SAFETY: `place` is inside `bytes`.
                unsafe { self.bytes.get().cast::<u8>().add(place) }
            }
            _ => core::ptr::null_mut(),
        }
    }

    unsafe fn dealloc(&self, _: *mut u8, _: Layout) {}
}

#[global_allocator]
static MEMORY: Room = Room {
    bytes: UnsafeCell::new([0; ROOM]),
    used: AtomicUsize::new(0),
};

fn ask(question: &Question) -> Option<Reply> {
    let socket = usize::try_from(call(SOCKET, [1, 1, 0])).ok()?;
    let connected = call(CONNECT, [socket, BUS.as_ptr() as usize, BUS.len()]);
    (connected == 0).then_some(())?;
    let user = u32::try_from(call(GETUID, [0; 3])).ok()?;
    let (mut asking, out) = Asking::new(question, user);
    write(socket, &out)?;
    let mut data = [0; 4096];
    loop {
        let len = call(READ, [socket, data.as_mut_ptr() as usize, data.len()]);
        let len = usize::try_from(len).ok().filter(|len| *len > 0)?;
        let reply = asking.receive(data.get(..len)?);
        if reply.is_some() {
            return reply;
        }
    }
}

fn save(path: &str, reply: Reply) -> Option<()> {
    let data = match reply {
        Reply::Files(files) => match files.first() {
            Some(file) => [b"0", &file[..]].concat(),
            None => b"2".into(),
        },
        Reply::Cancelled => b"1".into(),
        Reply::Failed => b"2".into(),
    };
    let new = CString::new([path, ".new"].concat()).ok()?;
    let path = CString::new(path).ok()?;
    let file = usize::try_from(call(OPEN, [new.as_ptr() as usize, NEW, 0o600])).ok()?;
    write(file, &data)?;
    call(CLOSE, [file, 0, 0]);
    let renamed = call(RENAME, [new.as_ptr() as usize, path.as_ptr() as usize, 0]);
    (renamed == 0).then_some(())
}

/// `args` are those after the program's own name.
fn run(args: &[&str]) -> Option<()> {
    let [path, how, name, label, endings @ ..] = args else {
        return None;
    };
    let question = Question {
        number: 1,
        wanted: match *how {
            "save" => Wanted::Save,
            // The dialog has one file at a time.
            _ => Wanted::File { multiple: false },
        },
        name: String::from(*name),
        endings: endings.iter().map(|ending| String::from(*ending)).collect(),
        label: String::from(*label),
    };
    let reply = ask(&question).unwrap_or(Reply::Failed);
    save(path, reply)
}

extern "C" fn main(stack: *const usize) -> ! {
    // SAFETY: a program starts with the number of its arguments on the stack, and then their addresses.
    let args = unsafe {
        let count = *stack;
        core::slice::from_raw_parts(stack.add(1).cast::<*const c_char>(), count)
    };
    if let Some(place) = args.get(1) {
        PLACE.store(place.cast_mut(), Ordering::Relaxed);
    }
    // SAFETY: each is a text that ends with a zero byte, for as long as the program runs.
    let texts = args.iter().map(|arg| unsafe { CStr::from_ptr(*arg) });
    let args: Option<Vec<&str>> = texts.skip(1).map(|text| text.to_str().ok()).collect();
    let done = args.and_then(|args| run(&args));
    if done.is_none() {
        give_up();
    }
    exit(0)
}

/// The path of FILE, from the program's arguments.
static PLACE: AtomicPtr<c_char> = AtomicPtr::new(core::ptr::null_mut());

/// Make FILE with nothing in it. Without it the program would wait for ever.
fn give_up() -> ! {
    let place = PLACE.load(Ordering::Relaxed);
    if !place.is_null() {
        call(OPEN, [place as usize, NEW, 0o600]);
    }
    exit(1)
}

fn exit(code: usize) -> ! {
    loop {
        call(EXIT, [code, 0, 0]);
    }
}

#[panic_handler]
fn panic(_: &core::panic::PanicInfo<'_>) -> ! {
    give_up()
}
