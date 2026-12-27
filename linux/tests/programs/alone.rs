// SPDX-License-Identifier: MIT OR Apache-2.0

//! What a program sees that was started from a file (ADR-0045 section 8): every folder it can list, whether it has a
//! network, and whether what it saved the last time is still there. `apps/check-files.py` runs it.

use std::fs;
use std::net::TcpStream;

fn main() {
    let mut names: Vec<_> = fs::read_dir("/")
        .unwrap()
        .map(|entry| entry.unwrap().file_name().into_string().unwrap())
        .collect();
    names.sort();
    println!("alone: in the root: {}", names.join(" "));
    for folder in ["/user", "/home", "/apps", "/system"] {
        let there = fs::read_dir(folder).is_ok_and(|mut entries| entries.next().is_some());
        println!(
            "alone: {folder}: {}",
            if there { "FILES" } else { "nothing" }
        );
    }
    let network = TcpStream::connect("10.0.2.2:80");
    println!(
        "alone: network: {:?}",
        network.map_err(|error| error.kind()).map(|_| "CONNECTED")
    );
    let kept = fs::exists("/saved").unwrap();
    println!(
        "alone: from before: {}",
        if kept { "FILES" } else { "nothing" }
    );
    fs::write("/saved", "mine").unwrap();
    println!("alone: done {}", fs::read_to_string("/saved").unwrap());
}
