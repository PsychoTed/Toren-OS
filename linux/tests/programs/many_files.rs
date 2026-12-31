// SPDX-License-Identifier: MIT OR Apache-2.0
//! More open files than a program gets without asking, as `wineserver` has them: files, pipes and a message queue for all of them.
//! A child has them too. It prints the same on Linux.

use std::ffi::{c_char, c_void};

#[repr(C)]
struct Limit {
    now: u64,
    most: u64,
}

#[repr(C, packed)]
struct Event {
    events: u32,
    data: u64,
}

#[repr(C)]
struct Poll {
    fd: i32,
    events: i16,
    found: i16,
}

unsafe extern "C" {
    fn getrlimit(resource: i32, limit: *mut Limit) -> i32;
    fn setrlimit(resource: i32, limit: *const Limit) -> i32;
    fn open(path: *const c_char, flags: i32, ...) -> i32;
    fn dup(fd: i32) -> i32;
    fn pipe(ends: *mut [i32; 2]) -> i32;
    fn read(fd: i32, to: *mut c_void, len: usize) -> isize;
    fn write(fd: i32, from: *const c_void, len: usize) -> isize;
    fn close(fd: i32) -> i32;
    fn epoll_create1(flags: i32) -> i32;
    fn epoll_ctl(epoll: i32, how: i32, fd: i32, event: *const Event) -> i32;
    fn epoll_wait(epoll: i32, events: *mut Event, most: i32, wait: i32) -> i32;
    fn poll(fds: *mut Poll, count: u64, wait: i32) -> i32;
    fn fork() -> i32;
    fn waitpid(pid: i32, status: *mut i32, options: i32) -> i32;
    fn _exit(status: i32) -> !;
}

const FILES: i32 = 7;
const CREATE: i32 = 0o102;
const INPUT: u32 = 1;

fn limit() -> Limit {
    let mut limit = Limit { now: 0, most: 0 };
    assert_eq!(unsafe { getrlimit(FILES, &raw mut limit) }, 0);
    limit
}

/// Copies of `fd` until there is no room. The first number that did not come, and what the last one was.
fn fill(fd: i32) -> (i32, Option<i32>) {
    let mut last = fd;
    loop {
        match unsafe { dup(fd) } {
            -1 => return (last, std::io::Error::last_os_error().raw_os_error()),
            new => last = new,
        }
    }
}

fn main() {
    let first = limit();
    println!("enough to ask for: {}", first.most >= 8192);
    let ask = |now| {
        let limit = Limit { now, most: first.most };
        unsafe { setrlimit(FILES, &raw const limit) }
    };
    println!("the first 1024: {}", ask(1024));
    let file = unsafe { open(c"many".as_ptr(), CREATE, 0o644u32) };
    println!("full: {:?}", fill(file));
    println!("8192: {}", ask(8192));

    // Different files, and pipes.
    let mut files = Vec::new();
    for i in 0..600 {
        let name = format!("many-{i}\0");
        let fd = unsafe { open(name.as_ptr().cast(), CREATE, 0o644u32) };
        let text = i.to_string();
        let written = unsafe { write(fd, text.as_ptr().cast(), text.len()) };
        files.push((fd, written));
    }
    let all_written = files.iter().all(|(fd, len)| *fd >= 1024 && *len > 0);
    println!("files: {} {all_written}", files.len());
    let mut pipes = vec![[0; 2]; 500];
    let mut made = 0;
    for ends in &mut pipes {
        made += i32::from(unsafe { pipe(&raw mut *ends) } == 0);
    }
    println!("pipes: {made}");

    // Wait for all of them at once.
    let epoll = unsafe { epoll_create1(0) };
    let added = pipes.iter().filter(|[end, _]| {
        let event = Event { events: INPUT, data: *end as u64 };
        unsafe { epoll_ctl(epoll, 1, *end, &raw const event) == 0 }
    });
    println!("in the queue: {}", added.count());
    let child = unsafe { fork() };
    if child == 0 {
        // The child has them all.
        for [_, end] in pipes.iter().step_by(7) {
            if unsafe { write(*end, b"x".as_ptr().cast(), 1) } != 1 {
                unsafe { _exit(1) }
            }
        }
        unsafe { _exit(7) }
    }
    let mut status = 0;
    unsafe { waitpid(child, &raw mut status, 0) };
    println!("the child: {status:#x}");
    let mut events: Vec<Event> = (0..600).map(|_| Event { events: 0, data: 0 }).collect();
    println!("ready: {}", unsafe { epoll_wait(epoll, events.as_mut_ptr(), 600, 1000) });
    let mut fds: Vec<_> = pipes.iter().map(|[fd, _]| Poll { fd: *fd, events: 1, found: 0 }).collect();
    println!("polled: {}", unsafe { poll(fds.as_mut_ptr(), fds.len() as u64, 0) });
    let read = pipes.iter().step_by(7).filter(|[end, _]| unsafe { read(*end, [0u8].as_mut_ptr().cast(), 1) } == 1);
    println!("read: {}", read.count());

    println!("full again: {:?}", fill(file));
    // Less than there are: those stay, and no new one comes.
    println!("fewer: {}", ask(100));
    println!("closed: {}", unsafe { close(file) });
    println!("still full: {:?}", unsafe { (dup(1), std::io::Error::last_os_error().raw_os_error()) });
    println!("those there work: {}", unsafe { write(files[599].0, b"x".as_ptr().cast(), 1) });
    let removed = (0..600).filter(|i| std::fs::remove_file(format!("many-{i}")).is_ok());
    println!("removed: {}", removed.count());
    std::fs::remove_file("many").unwrap();
}
