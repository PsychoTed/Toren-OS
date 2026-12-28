// SPDX-License-Identifier: MIT OR Apache-2.0

//! Private mappings of files that are too long to be loaded at once: what the program sees when it touches them, from
//! several threads, in a signal handler and after `fork`, and when the file is shorter by then or gone.

#[macro_use]
mod call;

use call::call;
use std::fs::{self, File, OpenOptions};
use std::io::{Read, Write};
use std::os::fd::AsRawFd;
use std::sync::Barrier;
use std::sync::atomic::{AtomicU64, Ordering};
use std::thread;
use std::time::Duration;

const MMAP: usize = 9;
const MPROTECT: usize = 10;
const MUNMAP: usize = 11;
const RT_SIGACTION: usize = 13;
const MREMAP: usize = 25;
const MADVISE: usize = 28;
const FORK: usize = 57;
const EXIT: usize = 60;
const WAIT4: usize = 61;

const PAGE: usize = 4096;
const PAGES: usize = 400;
const READ: usize = 1;
const READ_WRITE: usize = 3;
const READ_EXECUTE: usize = 5;
const EXECUTE: usize = 4;
const PRIVATE: usize = 2;
const ANONYMOUS: usize = 32;
const NAME: &str = "long";

/// A word at the start of each page of the file, and one near its end.
fn first(page: usize) -> u64 {
    page as u64 * 0x1_0001 + 1
}

fn make(name: &str, pages: usize) -> File {
    let mut data = vec![0; pages * PAGE];
    for page in 0..pages {
        data[page * PAGE..][..8].copy_from_slice(&first(page).to_le_bytes());
        data[page * PAGE + PAGE - 8..][..8].copy_from_slice(&(!first(page)).to_le_bytes());
    }
    fs::write(name, data).unwrap();
    OpenOptions::new().read(true).write(true).open(name).unwrap()
}

fn map(file: &File, pages: usize, access: usize, offset: usize) -> usize {
    let fd = file.as_raw_fd() as usize;
    let at = call(MMAP, [0, pages * PAGE, access, PRIVATE, fd, offset * PAGE]);
    assert!(at > 0, "mmap: {at}");
    at as usize
}

fn word(at: usize) -> u64 {
    // SAFETY: the callers pass addresses in their own mappings.
    unsafe { (at as *const u64).read_volatile() }
}

fn set(at: usize, value: u64) {
    // SAFETY: as above, and it can be written.
    unsafe { (at as *mut u64).write_volatile(value) };
}

/// The status of a child that ends with this result.
fn child(run: impl FnOnce() -> u32) -> String {
    match call(FORK, [0; 6]) {
        0 => {
            call(EXIT, [run() as usize, 0, 0, 0, 0, 0]);
            unreachable!()
        }
        pid => {
            assert!(pid > 0);
            let mut status = 0i32;
            call(WAIT4, [pid as usize, &raw mut status as usize, 0, 0, 0, 0]);
            // Whether Linux also wrote a core dump is up to how the computer is set up.
            const DUMPED: i32 = 0x80;
            format!("{:#x}", status & !DUMPED)
        }
    }
}

fn touches() {
    let file = make(NAME, PAGES);
    let at = map(&file, PAGES, READ_WRITE, 0);
    println!("in the middle: {}", word(at + 200 * PAGE) == first(200));
    println!("across two pages: {:#x}", {
        // SAFETY: mapped.
        unsafe { ((at + 101 * PAGE - 4) as *const u64).read_unaligned() }
    });
    set(at + 5 * PAGE, 77);
    println!("written: {}, the next: {}", word(at + 5 * PAGE), word(at + 6 * PAGE) == first(6));
    let all = (0..PAGES).filter(|page| *page != 5);
    let whole = |page: usize| word(at + page * PAGE) == first(page) && word(at + page * PAGE + PAGE - 8) == !first(page);
    println!("the others: {}", all.clone().all(whole));
    let mut there = [0; 8];
    use std::os::unix::fs::FileExt;
    file.read_exact_at(&mut there, 5 * PAGE as u64).unwrap();
    println!("the file: {}", u64::from_le_bytes(there) == first(5));

    // The second half, and the file is not needed any more.
    let part = map(&file, PAGES / 2, READ, PAGES / 2);
    drop(file);
    fs::remove_file(NAME).unwrap();
    make(NAME, 1);
    println!("from an offset: {}", (0..PAGES / 2).all(|page| word(part + page * PAGE) == first(PAGES / 2 + page)));
}

/// Access that a page does not allow, or not yet, before anybody touched it: it must not be taken for a page that another
/// thread is just loading.
fn not_allowed() {
    const RETURN: u8 = 0xc3;
    let new = |access| call(MMAP, [0, 2 * PAGE, access, PRIVATE | ANONYMOUS, usize::MAX, 0]) as usize;
    let at = new(READ);
    println!("a new page to read: {}", child(|| {
        set(at, 1);
        0
    }));
    // Code first, and nobody has seen the second page when it is written to.
    let at = new(READ | EXECUTE);
    show!("code to be written", MPROTECT, at, 2 * PAGE, READ_WRITE | EXECUTE);
    println!("written: {}", child(|| {
        for page in [at, at + PAGE] {
            // SAFETY: mapped, to write and to execute, and then holds a function that only returns.
            unsafe {
                (page as *mut u8).write_volatile(RETURN);
                std::mem::transmute::<usize, extern "C" fn()>(page)();
            }
        }
        7
    }));
}

/// System calls with memory that nobody touched yet.
fn calls() {
    let file = make(NAME, PAGES);
    let at = map(&file, PAGES, READ_WRITE, 0);
    let (mut from, mut to) = std::io::pipe().unwrap();
    // SAFETY: mapped. The slices are only passed on.
    let part = |page: usize, len: usize| unsafe { std::slice::from_raw_parts_mut((at + page * PAGE) as *mut u8, len) };
    to.write_all(part(10, 3 * PAGE)).unwrap();
    let mut got = vec![0; 3 * PAGE];
    from.read_exact(&mut got).unwrap();
    println!("sent: {}", (0..3).all(|page| got[page * PAGE..][..8] == first(10 + page).to_le_bytes()));
    to.write_all(b"received").unwrap();
    from.read_exact(&mut part(50, 8)[..]).unwrap();
    println!("received: {}", String::from_utf8_lossy(part(50, 8)));
    println!("behind it: {}", word(at + 51 * PAGE - 8) == !first(50));

    // Other access before anybody touched the pages, holes, and a mapping that moves.
    show!("no access", MPROTECT, at + 100 * PAGE, PAGE, 0);
    show!("read only", MPROTECT, at + 101 * PAGE, PAGE, READ);
    println!("around: {} {}", word(at + 99 * PAGE) == first(99), word(at + 101 * PAGE) == first(101));
    println!("closed: {}", child(|| word(at + 100 * PAGE) as u32));
    println!("not to be written: {}", child(|| {
        set(at + 101 * PAGE, 1);
        0
    }));
    show!("open again", MPROTECT, at + 100 * PAGE, 2 * PAGE, READ_WRITE);
    set(at + 101 * PAGE, 5);
    println!("now: {} {}", word(at + 100 * PAGE) == first(100), word(at + 101 * PAGE));
    show!("give back", MUNMAP, at + 200 * PAGE, 10 * PAGE);
    println!("around: {} {}", word(at + 199 * PAGE) == first(199), word(at + 210 * PAGE) == first(210));
    println!("in the hole: {}", child(|| word(at + 205 * PAGE) as u32));
    show!("not needed", MADVISE, at + 300 * PAGE, 10 * PAGE, 4);
    println!("needed again: {}", word(at + 303 * PAGE) == first(303));
    let moved = call(MREMAP, [at + 390 * PAGE, 10 * PAGE, 9 * PAGE, 0, 0, 0]);
    println!("shorter: {} {}", moved == (at + 390 * PAGE) as isize, word(at + 398 * PAGE) == first(398));
}

fn threads() {
    const ROUNDS: usize = 20;
    let file = make(NAME, PAGES);
    let mut wrong = 0;
    for round in 0..ROUNDS {
        let at = map(&file, PAGES, READ_WRITE, 0);
        let start = Barrier::new(4);
        wrong += thread::scope(|scope| {
            let threads = (0..4usize).map(|thread| {
                let start = &start;
                scope.spawn(move || {
                    start.wait();
                    let mut wrong = 0;
                    for page in (round % 8..PAGES).step_by(8) {
                        let page = at + page * PAGE;
                        // Each writes its own word, right after it saw the page for the first time.
                        wrong += u32::from(word(page) != first((page - at) / PAGE));
                        set(page + 64 + thread * 8, thread as u64 + 1);
                        wrong += u32::from(word(page + PAGE - 8) != !first((page - at) / PAGE));
                    }
                    wrong
                })
            });
            threads.collect::<Vec<_>>().into_iter().map(|thread| thread.join().unwrap()).sum::<u32>()
        });
        for page in (round % 8..PAGES).step_by(8) {
            wrong += (0..4).filter(|thread| word(at + page * PAGE + 64 + thread * 8) != *thread as u64 + 1).count() as u32;
        }
        assert_eq!(call(MUNMAP, [at, PAGES * PAGE, 0, 0, 0, 0]), 0);
    }
    println!("four threads, wrong: {wrong}");
}

/// Where the handler reads.
static HANDLER_READS: AtomicU64 = AtomicU64::new(0);

extern "C" fn handler(_: i32) {
    let at = HANDLER_READS.load(Ordering::SeqCst) as usize;
    HANDLER_READS.store(word(at), Ordering::SeqCst);
}

core::arch::global_asm!(".globl restore", "restore:", "mov eax, 15", "syscall");
unsafe extern "C" {
    fn restore();
}

fn on_signal(signal: usize) {
    const RESTORER: usize = 0x0400_0000;
    let action = [handler as *const () as usize, RESTORER, restore as *const () as usize, 0];
    assert_eq!(call(RT_SIGACTION, [signal, action.as_ptr() as usize, 0, 8, 0, 0]), 0);
}

fn signals_and_children() {
    let file = make(NAME, PAGES);
    let at = map(&file, PAGES, READ_WRITE, 0);
    on_signal(10);
    HANDLER_READS.store((at + 33 * PAGE) as u64, Ordering::SeqCst);
    call(39, [0; 6]);
    let me = std::process::id() as usize;
    show!("signal", 62, me, 10);
    println!("in a handler: {}", HANDLER_READS.load(Ordering::SeqCst) == first(33));

    // Not loaded when the child begins. Each then has its own.
    let status = child(|| {
        let good = word(at + 150 * PAGE) == first(150) && word(at + 33 * PAGE) == first(33);
        set(at + 150 * PAGE, 9);
        set(at + 160 * PAGE, 9);
        let inner = child(|| u32::from(word(at + 160 * PAGE) == 9 && word(at + 250 * PAGE) == first(250)));
        u32::from(good && inner == "0x100") + 1
    });
    println!("a child: {status}, here: {} {}", word(at + 150 * PAGE) == first(150), word(at + 160 * PAGE) == first(160));
}

/// Pages after the end of the file.
fn shorter() {
    let file = make(NAME, PAGES);
    let at = map(&file, PAGES + 100, READ, 0);
    println!("the last page: {}", word(at + (PAGES - 1) * PAGE) == first(PAGES - 1));
    println!("after the end: {}", child(|| word(at + (PAGES + 50) * PAGE) as u32));
    file.set_len((300 * PAGE + 100) as u64).unwrap();
    let there = map(&file, PAGES, READ, 0);
    println!("half a page: {} {}", word(there + 300 * PAGE) == first(300), word(there + 301 * PAGE - 8));
    println!("cut off: {}", child(|| word(there + 350 * PAGE) as u32));
    println!("before that: {}", word(there + 299 * PAGE) == first(299));
}

/// `mov eax, page; ret` on every page, run by several threads.
fn code() {
    let mut data = vec![0; PAGES * PAGE];
    for page in 0..PAGES {
        let [a, b, c, d] = (page as u32).to_le_bytes();
        data[page * PAGE..][..6].copy_from_slice(&[0xB8, a, b, c, d, 0xC3]);
    }
    fs::write("code", data).unwrap();
    let file = File::open("code").unwrap();
    let at = map(&file, PAGES, READ_EXECUTE, 0);
    let run = |page: usize| {
        // SAFETY: a whole function is there.
        unsafe { std::mem::transmute::<usize, extern "C" fn() -> u32>(at + page * PAGE)() }
    };
    let all = thread::scope(|scope| {
        let threads = (0..3).map(|_| scope.spawn(|| (0..PAGES).all(|page| run(page) == page as u32)));
        threads.collect::<Vec<_>>().into_iter().all(|thread| thread.join().unwrap())
    });
    println!("code: {all}");
    println!("not to be written: {}", child(|| {
        set(at, 1);
        0
    }));
}

/// What programs can still get, in KiB.
fn available() -> i64 {
    // On Toren programs are told once a second.
    thread::sleep(Duration::from_millis(1300));
    let all = fs::read_to_string("/proc/meminfo").unwrap();
    let line = all.lines().find(|l| l.starts_with("MemAvailable:")).unwrap();
    line.split_whitespace().nth(1).unwrap().parse().unwrap()
}

/// Whoever only reads a file again takes no memory for it. Others use memory meanwhile, as a virtual machine that starts
/// beside this does. So it is read many times, which would take far more than they do, and it may take a few attempts.
fn same_pages() {
    const LONG: usize = 4096;
    const TIMES: usize = 8;
    let file = make("same", LONG);
    let read = || {
        let at = map(&file, LONG, READ, 0);
        assert!((0..LONG).all(|page| word(at + page * PAGE) == first(page)));
        at
    };
    let taken = (0..5).any(|_| {
        let once = read();
        let before = available();
        let again = [(); TIMES].map(|()| read());
        let less = before - available();
        for at in again.into_iter().chain([once]) {
            call(MUNMAP, [at, LONG * PAGE, 0, 0, 0, 0]);
        }
        less < (TIMES * LONG * PAGE / 1024 / 2) as i64
    });
    println!("the same pages: {taken}");
    fs::remove_file("same").unwrap();
}

fn main() {
    if std::env::args().nth(1).is_some_and(|what| what == "same") {
        return same_pages();
    }
    touches();
    calls();
    not_allowed();
    threads();
    signals_and_children();
    shorter();
    code();
    for name in [NAME, "code"] {
        fs::remove_file(name).unwrap();
    }
}
