// SPDX-License-Identifier: MIT OR Apache-2.0

//! Writes until the disk is full, as it is on Toren after a few MiB: in the file is what was counted, and no more. A write
//! that there is no room for all of says how much it wrote, and after the file is removed there is room again at once. Linux
//! stops at [`MOST`].

use std::fs::{self, File, OpenOptions};
use std::io::{Read, Seek, Write};
use std::os::unix::fs::FileExt;

const FILE: &str = "full-file";
const MOST: u64 = 16 << 20;
/// More than one piece of shared memory, one piece, and messages.
const SIZES: [usize; 3] = [300_000, 70_001, 5000];

/// The bytes of the file from `at` on. Each place has its own, so that none can stand for another.
fn bytes(at: u64, len: usize) -> Vec<u8> {
    let word = |n: u64| (n as u32).wrapping_mul(0x9e37_79b1).to_le_bytes();
    let first = at / 4;
    let words = (first..=first + len as u64 / 4 + 1).flat_map(word);
    words.skip((at % 4) as usize).take(len).collect()
}

/// Write with `write`, which gets what comes next, until it can no more. Returns how much it says that it wrote.
fn fill(mut write: impl FnMut(&[u8], u64) -> std::io::Result<usize>) -> u64 {
    let mut done = 0;
    while done < MOST {
        // The smaller ones fill what the larger ones leave.
        let Some(wrote) = SIZES.into_iter().find_map(|size| {
            let wrote = write(&bytes(done, size), done).ok()?;
            assert!((1..=size).contains(&wrote), "{wrote} of {size}");
            Some(wrote)
        }) else {
            break;
        };
        done += wrote as u64;
    }
    done
}

/// Exactly what was counted is there. Afterwards there is room again.
fn check(how: &str, done: u64) {
    assert!(done > 1 << 20, "{how}: only {done}");
    let mut file = File::open(FILE).unwrap();
    let mut at = 0;
    let mut buf = vec![0; 100_000];
    loop {
        let n = file.read(&mut buf).unwrap();
        if n == 0 {
            break;
        }
        assert!(buf[..n] == bytes(at, n), "{how}: other bytes from {at} on");
        at += n as u64;
    }
    assert_eq!(at, done, "{how}");
    drop(file);
    fs::remove_file(FILE).unwrap();
    println!("{how}: every byte that was counted, and no more");
}

fn main() {
    let mut file = File::create(FILE).unwrap();
    let done = fill(|data, _| file.write(data));
    assert_eq!(file.stream_position().unwrap(), done);
    drop(file);
    check("one after the other", done);

    let file = File::create(FILE).unwrap();
    let done = fill(|data, at| file.write_at(data, at));
    drop(file);
    check("at a position", done);

    let mut file = OpenOptions::new()
        .append(true)
        .create(true)
        .open(FILE)
        .unwrap();
    let done = fill(|data, _| file.write(data));
    drop(file);
    check("at the end", done);
}
