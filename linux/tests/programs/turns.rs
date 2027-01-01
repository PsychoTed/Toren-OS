// SPDX-License-Identifier: MIT OR Apache-2.0

//! Several threads that read and write the same files at the same time. A descriptor's position belongs to one of them at a
//! time, as on Linux: nothing is read or written twice, and nothing is lost. Then the program starts itself anew while they
//! are busy, and copies itself.

use std::ffi::c_void;
use std::fs::{self, File};
use std::io::{IoSlice, Read, Seek, SeekFrom, Write};
use std::ops::Range;
use std::os::fd::{AsRawFd, FromRawFd};
use std::os::unix::fs::FileExt;
use std::os::unix::process::CommandExt;
use std::process::{Command, Stdio, exit};
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::Duration;
use std::{env, thread};

const FILE: &str = "turns-file";
const THREADS: u32 = 4;
/// A small message, several of them, and memory that is shared with the file service. The last one is more than one piece.
const SIZES: [usize; 4] = [100, 6000, 40_000, 150_000];

/// The record `n`: its number again and again.
fn record(n: u32, size: usize) -> Vec<u8> {
    n.to_le_bytes().into_iter().cycle().take(size).collect()
}

/// The number of a whole record.
fn number(bytes: &[u8]) -> u32 {
    let n = u32::from_le_bytes(*bytes.first_chunk().unwrap());
    assert!(bytes == record(n, bytes.len()), "a mix of {n} and others");
    n
}

fn all_once(mut numbers: Vec<u32>, most: u32) {
    numbers.sort_unstable();
    assert_eq!(numbers, (0..most).collect::<Vec<_>>());
}

/// Every thread writes its own records through the same descriptor.
fn write(size: usize, each: u32) {
    let file = File::create(FILE).unwrap();
    thread::scope(|s| {
        for thread in 0..THREADS {
            let mut file = &file;
            s.spawn(move || {
                for n in 0..each {
                    let record = record(thread * each + n, size);
                    assert_eq!(file.write(&record).unwrap(), size);
                }
            });
        }
    });
    let bytes = fs::read(FILE).unwrap();
    assert_eq!(bytes.len(), size * (THREADS * each) as usize);
    all_once(bytes.chunks(size).map(number).collect(), THREADS * each);
}

/// Whoever reads gets the next one.
fn read(size: usize, each: u32) {
    let file = File::open(FILE).unwrap();
    all_once(read_all(&file, size), THREADS * each);
}

/// Several threads read records until there are no more.
fn read_all(file: &File, size: usize) -> Vec<u32> {
    let read = || {
        let (mut file, mut numbers, mut buf) = (file, Vec::new(), vec![0; size]);
        loop {
            match file.read(&mut buf).unwrap() {
                0 => return numbers,
                n => assert_eq!(n, size),
            }
            numbers.push(number(&buf));
        }
    };
    thread::scope(|s| {
        let readers: Vec<_> = (0..THREADS).map(|_| s.spawn(read)).collect();
        readers
            .into_iter()
            .flat_map(|r| r.join().unwrap())
            .collect()
    })
}

/// Two other programs have the same open file, and so the same position.
fn read_with_others(size: usize, each: u32) {
    let file = File::open(FILE).unwrap();
    let me = env::current_exe().unwrap();
    let others = [(); 2].map(|()| {
        let mut other = Command::new(&me);
        other.args(["reader", &size.to_string()]);
        other.stdin(file.try_clone().unwrap());
        other.stdout(Stdio::piped()).spawn().unwrap()
    });
    let mut numbers = read_all(&file, size);
    for other in others {
        let output = other.wait_with_output().unwrap();
        assert!(output.status.success());
        let text = String::from_utf8(output.stdout).unwrap();
        numbers.extend(text.lines().map(|n| n.parse::<u32>().unwrap()));
    }
    all_once(numbers, THREADS * each);
}

/// Two other programs write records through the same open file too. Each is there, and in one piece (DOS-358).
fn write_with_others(size: usize, each: u32) {
    let file = File::create(FILE).unwrap();
    let me = env::current_exe().unwrap();
    let others = [1, 2].map(|i| {
        let mut other = Command::new(&me);
        let numbers = [size as u32, i * each, each].map(|n| n.to_string());
        other.arg("writer").args(numbers);
        other.stdout(file.try_clone().unwrap()).spawn().unwrap()
    });
    write_all(&file, size, 0..each);
    for mut other in others {
        assert!(other.wait().unwrap().success());
    }
    let bytes = fs::read(FILE).unwrap();
    assert_eq!(bytes.len(), size * 3 * each as usize);
    all_once(bytes.chunks(size).map(number).collect(), 3 * each);
}

/// A write that ends where the program's memory does moves the position only that far, also while another program has the file.
fn write_too_much() {
    unsafe extern "C" {
        fn mmap(at: *mut u8, len: usize, access: i32, flags: i32, fd: i32, offset: i64) -> *mut u8;
        fn munmap(at: *mut u8, len: usize) -> i32;
        fn write(fd: i32, data: *const c_void, len: usize) -> isize;
    }
    const THERE: usize = 200 << 10;
    let mut file = File::create(FILE).unwrap();
    let mut other = Command::new(env::current_exe().unwrap());
    other.args(["writer", "0", "0", "0"]).stdin(Stdio::piped());
    let mut other = other.stdout(file.try_clone().unwrap()).spawn().unwrap();
    // SAFETY: new memory, of which the end is given back. The kernel looks at what it is told to write.
    let written = unsafe {
        let data = mmap(std::ptr::null_mut(), 2 * THERE, 3, 0x22, -1, 0);
        assert_ne!(data.addr(), usize::MAX);
        assert_eq!(munmap(data.add(THERE), THERE), 0);
        write(file.as_raw_fd(), data.cast(), 2 * THERE)
    };
    assert_eq!(written, THERE as isize);
    assert_eq!(file.stream_position().unwrap(), THERE as u64);
    drop(other.stdin.take());
    assert!(other.wait().unwrap().success());
}

/// Half of each comes from another place in the memory.
fn write_all(mut file: &File, size: usize, numbers: Range<u32>) {
    for n in numbers {
        let record = record(n, size);
        let (first, second) = record.split_at(size / 2);
        let parts = [IoSlice::new(first), IoSlice::new(second)];
        assert_eq!(file.write_vectored(&parts).unwrap(), size);
    }
}

/// While others open and close, so that the numbers of the descriptors go around.
fn many_descriptors(size: usize, each: u32) {
    thread::scope(|s| {
        for thread in 0..THREADS {
            s.spawn(move || {
                let mut buf = vec![0; size];
                for i in 0..50u32 {
                    let mut file = File::open(FILE).unwrap();
                    let at = u64::from((i * 7 + thread) % (THREADS * each)) * size as u64;
                    file.read_exact_at(&mut buf, at).unwrap();
                    let there = number(&buf);
                    file.seek(SeekFrom::Start(at)).unwrap();
                    file.read_exact(&mut buf).unwrap();
                    assert_eq!(number(&buf), there);
                }
            });
        }
    });
}

/// Threads that read and write until the program ends.
fn keep_busy() {
    static BEGAN: [AtomicBool; THREADS as usize] = [const { AtomicBool::new(false) }; 4];
    for (thread, began) in BEGAN.iter().enumerate() {
        thread::spawn(move || {
            let file = File::options().read(true).write(true).open(FILE).unwrap();
            let size = SIZES[thread];
            let mut buf = vec![0; size];
            loop {
                file.read_exact_at(&mut buf, 0).unwrap();
                // The same bytes.
                file.write_all_at(&buf, 0).unwrap();
                if thread == 0 {
                    file.sync_data().unwrap();
                }
                began.store(true, Ordering::Relaxed);
                // The host of the library's own tests does everything on one thread. Without a pause the main thread
                // gets a small part of that, and a start takes a minute with two processors.
                thread::sleep(Duration::from_millis(1));
            }
        });
    }
    while BEGAN.iter().any(|began| !began.load(Ordering::Relaxed)) {
        thread::sleep(Duration::from_millis(1));
    }
}

fn check(before: &[u8]) {
    assert!(fs::read(FILE).unwrap() == before);
}

fn main() {
    if env::args().nth(1).is_some_and(|arg| arg == "reader") {
        let size = env::args().nth(2).unwrap().parse().unwrap();
        // SAFETY: nobody else here uses the standard input.
        let file = unsafe { File::from_raw_fd(0) };
        for n in read_all(&file, size) {
            println!("{n}");
        }
        return;
    }
    if env::args().nth(1).is_some_and(|arg| arg == "writer") {
        let mut numbers = env::args().skip(2).map(|n| n.parse::<u32>().unwrap());
        let [size, first, each] = [(); 3].map(|()| numbers.next().unwrap());
        // SAFETY: nobody else here uses the standard output.
        let file = unsafe { File::from_raw_fd(1) };
        write_all(&file, size as usize, first..first + each);
        if size == 0 {
            // It only has the file until it is told to end.
            std::io::stdin().read_to_end(&mut Vec::new()).unwrap();
        }
        return;
    }
    // How often it still has to start itself.
    if let Some(left) = env::args().nth(1) {
        let left: u32 = left.parse().unwrap();
        check(&record(5, 300_000));
        if left == 0 {
            println!("started again and again");
            exit(0);
        }
        keep_busy();
        let me = env::current_exe().unwrap();
        panic!("{}", Command::new(me).arg((left - 1).to_string()).exec());
    }
    for size in SIZES {
        let each = if size > 10_000 { 3 } else { 25 };
        write(size, each);
        read(size, each);
        // More of them, so that there are some left when the others have started.
        write(size, each * 4);
        read_with_others(size, each * 4);
        write_with_others(size, each * 4);
        write(size, each);
        many_descriptors(size, each);
        println!("{size} bytes at a time");
    }
    write_too_much();
    fs::write(FILE, record(5, 300_000)).unwrap();
    keep_busy();
    let me = env::current_exe().unwrap();
    let copy = Command::new(&me).arg("5").status().unwrap();
    println!("a copy: {copy}");
    check(&record(5, 300_000));
    fs::remove_file(FILE).unwrap();
}
