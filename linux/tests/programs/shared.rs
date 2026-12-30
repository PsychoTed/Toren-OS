// SPDX-License-Identifier: MIT OR Apache-2.0

//! Files that several programs map to share them.

#[macro_use]
mod call;

use call::call;
use std::fs::{self, File};
use std::os::fd::AsRawFd;
use std::os::unix::fs::FileExt;
use std::sync::atomic::{AtomicBool, AtomicU32, Ordering::SeqCst};

const MMAP: usize = 9;
const MPROTECT: usize = 10;
const MUNMAP: usize = 11;
const PREAD64: usize = 17;
const MREMAP: usize = 25;
const MSYNC: usize = 26;
const MADVISE: usize = 28;
const FORK: usize = 57;
const EXECVE: usize = 59;
const EXIT: usize = 60;
const WAIT4: usize = 61;

const PAGE: usize = 4096;
const READ: usize = 1;
const READ_WRITE: usize = 3;
const READ_EXECUTE: usize = 5;
const SHARED: usize = 1;
const PRIVATE: usize = 2;
const FIXED: usize = 0x10;
const DONT_NEED: usize = 4;

fn map(at: usize, pages: usize, access: usize, file: &File, page: usize) -> isize {
    let flags = SHARED | if at == 0 { 0 } else { FIXED };
    let fd = file.as_raw_fd() as usize;
    call(MMAP, [at, pages * PAGE, access, flags, fd, page * PAGE])
}

fn mapped(pages: usize, access: usize, file: &File, page: usize) -> usize {
    let at = map(0, pages, access, file, page);
    assert!(at > 0, "mmap: {at}");
    at as usize
}

fn get(at: usize) -> u8 {
    // SAFETY: the callers pass addresses in their own mappings.
    unsafe { (at as *const u8).read_volatile() }
}

fn set(at: usize, value: u8) {
    // SAFETY: as in `get`.
    unsafe { (at as *mut u8).write_volatile(value) };
}

fn in_file(file: &File, at: usize) -> u8 {
    let mut byte = [0];
    file.read_exact_at(&mut byte, at as u64).unwrap();
    byte[0]
}

/// The status of a child that does this.
fn child(run: impl FnOnce() -> u8) -> i32 {
    match call(FORK, [0; 6]) {
        0 => {
            call(EXIT, [run().into(), 0, 0, 0, 0, 0]);
            unreachable!()
        }
        pid => {
            assert!(pid > 0);
            let mut status = 0i32;
            call(WAIT4, [pid as usize, &raw mut status as usize, 0, 0, 0, 0]);
            // Whether Linux also wrote a core file depends on how the machine is set up.
            status & !0x80
        }
    }
}

/// A child reads what this program writes all over a file, and the other way around.
fn large() {
    const PAGES: usize = 40;
    const START: usize = 5;
    let file = File::options()
        .read(true)
        .write(true)
        .create(true)
        .truncate(true)
        .open("large")
        .unwrap();
    file.set_len(((START + PAGES) * PAGE) as u64).unwrap();
    let all = mapped(PAGES, READ_WRITE, &file, START);
    let places = (0..PAGES).map(|page| (all + page * PAGE + page, page as u8 + 1));
    places.clone().for_each(|(at, value)| set(at, value));
    let sum = places.clone().map(|(_, value)| value as u32).sum::<u32>();
    let status = child(|| {
        let found = places.clone().map(|(at, _)| get(at) as u32).sum::<u32>();
        places.clone().for_each(|(at, value)| set(at + 1, value));
        u8::from(found == sum)
    });
    let data = fs::read("large").unwrap();
    let found = (0..PAGES).map(|page| data[(START + page) * PAGE + page + 1] as u32);
    println!("large: {status:#x}, {}", found.sum::<u32>() == sum);
    // A thread that reads while the access changes back and forth notices nothing of it.
    let at = all + 20 * PAGE;
    let value = get(at);
    fs::remove_file("large").unwrap();
    let (reads, stop) = (AtomicU32::new(0), AtomicBool::new(false));
    let same = std::thread::scope(|scope| {
        let reader = scope.spawn(|| {
            let mut same = true;
            while !stop.load(SeqCst) {
                same &= get(at) == value;
                reads.fetch_add(1, SeqCst);
            }
            same
        });
        let mut changes = 0;
        while changes < 200 || reads.load(SeqCst) < 1000 {
            for access in [READ, READ_WRITE] {
                assert_eq!(call(MPROTECT, [at, PAGE, access, 0, 0, 0]), 0);
            }
            changes += 1;
        }
        stop.store(true, SeqCst);
        reader.join().unwrap()
    });
    println!("while it changes: {same}");
}

/// A private mapping of a file that another program changes in its memory: pages show the changes until the program writes
/// to them. (Linux does not promise it, but does it, and Wine needs it.)
fn private(name: &str) {
    const PAGES: usize = 100;
    fs::write(name, vec![1; PAGES * PAGE]).unwrap();
    let file = File::options().read(true).write(true).open(name).unwrap();
    let fd = file.as_raw_fd() as usize;
    let all = mapped(PAGES, READ_WRITE, &file, 0);
    set(all, 2);
    let private = |access| {
        let at = call(MMAP, [0, PAGES * PAGE, access, PRIVATE, fd, 0]);
        assert!(at > 0, "mmap: {at}");
        at as usize
    };
    let [mine, read, none] = [READ_WRITE, READ, 0].map(private);
    println!("private: {}, {}", get(mine), get(read + PAGE));
    show!("only to read", MPROTECT, mine + 50 * PAGE, PAGE, READ);
    let change = |value| {
        let changed = child(|| {
            for page in 0..PAGES {
                set(all + page * PAGE, value);
            }
            0
        });
        assert_eq!(changed, 0);
    };
    let see = |what: &str, at: usize| {
        println!("{what}: {:?}", [0, 1, 2, 50, 99].map(|page| get(at + page * PAGE)));
    };
    change(3);
    see("changed", mine);
    see("to read", read);

    // One page is the program's now, and nobody else sees it.
    set(mine + PAGE + 1, 9);
    change(4);
    see("one of my own", mine);
    println!("that page: {}, {}", get(mine + PAGE + 1), get(all + PAGE + 1));
    let theirs = child(|| {
        set(mine + 2 * PAGE, 8);
        get(mine) + get(mine + PAGE) + get(mine + 2 * PAGE)
    });
    println!("a child has its own: {theirs:#x}, {}", get(mine + 2 * PAGE));
    // The library writes there.
    let read_to = mine + 99 * PAGE;
    println!("read: {}", call(PREAD64, [fd, read_to, 1, 0, 0, 0]));
    show!("to read again", MPROTECT, mine, PAGES * PAGE, READ);
    change(5);
    see("still one", mine);
    show!("later", MPROTECT, none, PAGES * PAGE, READ_WRITE);
    see("only now", none);
    show!("no access", MPROTECT, none, PAGES * PAGE, 0);
    show!("and back", MPROTECT, none, PAGES * PAGE, READ_WRITE);
    change(6);
    see("after that", none);

    // Several threads write to the same pages for the first time.
    let started = std::sync::Barrier::new(4);
    std::thread::scope(|scope| {
        for thread in 0..4 {
            let started = &started;
            scope.spawn(move || {
                started.wait();
                for page in 0..PAGES {
                    set(none + page * PAGE + 8 + thread, thread as u8 + 10);
                }
            });
        }
    });
    let right = |page: &usize| (0..4).all(|i| get(none + page * PAGE + 8 + i) == i as u8 + 10);
    println!("threads: {}", (0..PAGES).filter(right).count());
    let moved = call(MREMAP, [mine, PAGES * PAGE, (PAGES + 1) * PAGE, 1, 0, 0]);
    println!("larger: {}", moved > 0);
    fs::remove_file(name).unwrap();
    change(7);
    see("without a name", read);
    show!("munmap", MUNMAP, read, PAGES * PAGE);
    println!("the file stays as it is: {}, {}", get(all + 1), in_file(&file, 1));
}

/// Wine lets a program without "data execution prevention" run code in all that it may read. That is also what `wineserver`
/// tells the programs, in pages that it changes all the time.
fn private_and_executable(name: &str) {
    const PAGES: usize = 100;
    // `mov eax, <number>; ret`
    let code = |number: u8| [0xb8, number, 0, 0, 0, 0xc3];
    fs::write(name, vec![1; PAGES * PAGE]).unwrap();
    let file = File::options().read(true).write(true).open(name).unwrap();
    let fd = file.as_raw_fd() as usize;
    let all = mapped(PAGES, READ_WRITE, &file, 0);
    set(all, 2);
    let private = |access| {
        let at = call(MMAP, [0, PAGES * PAGE, access, PRIVATE, fd, 0]);
        assert!(at > 0, "mmap: {at}");
        at as usize
    };
    let [later, first] = [READ_WRITE, READ_EXECUTE].map(private);
    show!("as code", MPROTECT, later, PAGES * PAGE, READ_EXECUTE);
    let change = |number| {
        let changed = child(|| {
            for (i, byte) in code(number).into_iter().enumerate() {
                (0..PAGES).for_each(|page| set(all + page * PAGE + i, byte));
            }
            0
        });
        assert_eq!(changed, 0);
    };
    for number in [3, 4] {
        change(number);
        println!("changed: {}, {}", get(later + 1), get(first + PAGE + 1));
    }
    let run = |at: usize| {
        // SAFETY: `change` wrote a function there.
        let function: extern "C" fn() -> u32 = unsafe { std::mem::transmute(at) };
        function()
    };
    println!("run: {}, {}", run(later), run(first + PAGE));
    // Several threads run the same pages for the first time.
    let started = std::sync::Barrier::new(4);
    let sum: u32 = std::thread::scope(|scope| {
        let run_all = || {
            started.wait();
            (0..PAGES).map(|page| run(later + page * PAGE)).sum::<u32>()
        };
        let threads = [(); 4].map(|()| scope.spawn(run_all));
        threads.into_iter().map(|t| t.join().unwrap()).sum()
    });
    println!("threads: {sum}");
    println!("a child: {}", child(|| run(first + 2 * PAGE) as u8));
    show!("to write again", MPROTECT, later, PAGES * PAGE, READ_WRITE);
    set(later + 1, 9);
    show!("and to run", MPROTECT, later, PAGES * PAGE, READ_EXECUTE);
    println!("my own: {}, {}", run(later), run(first));
    fs::remove_file(name).unwrap();
}

fn main() {
    // Toren gives zeros after the end of the file, and this program is not among its files there.
    let on_toren = std::env::args().nth(1).as_deref() == Some("toren");
    if !on_toren && std::env::args().len() > 1 {
        println!("another program");
        return;
    }
    let name = "file";
    fs::write(name, vec![1; 3 * PAGE]).unwrap();
    let file = File::options().read(true).write(true).open(name).unwrap();
    let reader = File::open(name).unwrap();

    let all = mapped(3, READ_WRITE, &file, 0);
    let last = mapped(1, READ, &reader, 2);
    set(all, 2);
    set(all + 2 * PAGE, 3);
    println!(
        "in the file: {}, {}",
        in_file(&file, 0),
        in_file(&reader, 2 * PAGE)
    );
    println!("the other mapping: {}", get(last));
    file.write_all_at(&[4], 2 * PAGE as u64 + 1).unwrap();
    println!("written: {}, {}", get(last + 1), get(all + 2 * PAGE + 1));

    // A child maps the same pages, and what it opens itself is the same file.
    let status = child(|| {
        set(all + PAGE, 5);
        let again = File::options().read(true).write(true).open(name).unwrap();
        let mine = mapped(1, READ_WRITE, &again, 1);
        set(mine + 1, get(mine) + 1);
        get(last)
    });
    println!(
        "a child: {status:#x}, {}, {}",
        get(all + PAGE),
        get(all + PAGE + 1)
    );

    // Pages in the middle go away, and the ones after them stay what they are.
    show!("munmap", MUNMAP, all + PAGE, PAGE);
    file.write_all_at(&[6], 2 * PAGE as u64).unwrap();
    println!("after the hole: {}", get(all + 2 * PAGE));
    println!(
        "back again: {}",
        map(all + PAGE, 1, READ_WRITE, &file, 1) as usize == all + PAGE
    );
    println!("still there: {}", get(all + PAGE));
    show!("madvise", MADVISE, all, 3 * PAGE, DONT_NEED);
    println!("kept: {}, {}", get(all), get(all + PAGE));

    const ASYNC: usize = 1;
    const SYNC: usize = 4;
    show!("msync", MSYNC, all, 3 * PAGE - 1, SYNC);
    show!("later", MSYNC, all, PAGE, ASYNC);
    show!("both", MSYNC, all, PAGE, ASYNC | SYNC);
    show!("neither", MSYNC, all, PAGE, 0);
    show!("unknown", MSYNC, all, PAGE, 8);
    show!("inside a page", MSYNC, all + 1, PAGE, SYNC);
    show!("nothing", MSYNC, all, 0, SYNC);
    show!("nothing there", MSYNC, PAGE, PAGE, SYNC);
    println!(
        "writing without the right: {}",
        map(0, 1, READ_WRITE, &reader, 0)
    );
    show!("getting it later", MPROTECT, last, PAGE, READ_WRITE);
    show!("with the right", MPROTECT, all, PAGE, READ);
    show!("and back", MPROTECT, all, PAGE, READ_WRITE);
    set(all, 7);
    // A copy will do for code.
    println!("as code: {}", get(mapped(1, READ_EXECUTE, &reader, 0)));

    // The end of the file moves.
    file.set_len(PAGE as u64).unwrap();
    if !on_toren {
        println!("behind the end: {:#x}", child(|| get(all + PAGE)));
    }
    file.set_len(3 * PAGE as u64).unwrap();
    println!("longer again: {}, {}", get(all), get(all + PAGE));

    // Nobody else can find the file any more, but it is still shared.
    fs::remove_file(name).unwrap();
    drop((file, reader));
    let status = child(|| {
        set(all, get(all) + 1);
        0
    });
    println!("without a name: {status:#x}, {}", get(all));

    large();
    private("private");
    private_and_executable("private-code");
    // Files that are only memory.
    if fs::exists("/dev/shm").unwrap() {
        private("/dev/shm/toren-private");
    }
    if on_toren {
        return;
    }
    let word = c"x".as_ptr() as usize;
    let arguments = [word, word, 0];
    let own = fs::read_link("/proc/self/exe").unwrap();
    let own = std::ffi::CString::new(own.into_os_string().into_encoded_bytes()).unwrap();
    call(
        EXECVE,
        [
            own.as_ptr() as usize,
            arguments.as_ptr() as usize,
            0,
            0,
            0,
            0,
        ],
    );
}
