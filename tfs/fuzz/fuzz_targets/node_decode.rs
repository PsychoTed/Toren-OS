// SPDX-License-Identifier: MIT OR Apache-2.0
//! Trädnodens avkodare: ingen panik, och allt som godtas kodar tillbaka till samma byte.
#![no_main]

use libfuzzer_sys::fuzz_target;
use tfs::format::BLOCK_SIZE;

fuzz_target!(|data: &[u8]| {
    let Some((&level, rest)) = data.split_first() else {
        return;
    };
    if rest.len() > BLOCK_SIZE {
        return;
    }
    let mut b = [0u8; BLOCK_SIZE];
    b[..rest.len()].copy_from_slice(rest);
    // Magiskt värde och nivå sätts, så att fuzzern inte behöver hitta dem.
    b[0..8].copy_from_slice(b"TFS-NODE");
    // High bit: decode as a subtree node (format v0.6), which may not hold subtree values.
    let subtree = level & 0x80 != 0;
    let level = (level & 0x7f) % 18;
    b[8] = level;
    tfs::tree::fuzz_node_roundtrip(&b, level, subtree);
});
