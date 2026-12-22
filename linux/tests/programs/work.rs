// SPDX-License-Identifier: MIT OR Apache-2.0

//! An ordinary Rust program: standard library, heap, input, time and hashing (random keys).

use std::collections::{BTreeMap, HashMap};
use std::io::{BufRead, Write};
use std::time::{Duration, Instant, SystemTime};

fn main() {
    if std::env::args().nth(1).as_deref() == Some("abort") {
        eprintln!("giving up");
        std::process::abort();
    }
    let lines: Vec<String> = std::io::stdin().lock().lines().map(Result::unwrap).collect();
    println!("{lines:?}");

    // Many small allocations and some large ones that grow, which move.
    let mut words: HashMap<String, usize> = HashMap::new();
    for i in 0..50_000usize {
        *words.entry(format!("word {}", i % 1777)).or_default() += i;
    }
    let sorted: BTreeMap<_, _> = words.iter().collect();
    println!("{} {:?}", sorted.len(), sorted.first_key_value());
    let mut big = Vec::new();
    for i in 0..3_000_000u32 {
        big.push(i.wrapping_mul(2_654_435_761));
    }
    println!("{}", big.iter().fold(0u32, |sum, n| sum.rotate_left(5) ^ n));
    let roots: f64 = (0..1000).map(|n| f64::from(n).sqrt()).sum();
    println!("{roots:.9}");

    let start = Instant::now();
    std::thread::sleep(Duration::from_millis(20));
    println!("{}", start.elapsed() >= Duration::from_millis(20));
    println!("{}", SystemTime::now().duration_since(SystemTime::UNIX_EPOCH).unwrap().as_secs() > 1_790_000_000);
    println!("{:?}", std::env::var("GREETING"));
    println!("{:?}", std::fs::File::open("/no/such/file").is_err());
    std::io::stderr().write_all(b"done\n").unwrap();
}
