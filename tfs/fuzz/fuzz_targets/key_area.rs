// SPDX-License-Identifier: MIT OR Apache-2.0
//! Key area decoder and unlock (format v0.13): no panic on any bytes. The magic, the copy byte,
//! the pool UUID and the checksum are filled in, so the fuzzer reaches the field checks and the
//! slot and table authentication. Only the HKDF slot kinds are tried: a password unlock would
//! run Argon2id with whatever memory the input asks for.
#![no_main]

use libfuzzer_sys::fuzz_target;
use tfs::format::{BLOCK_SIZE, KEYSLOT_BLOCKS, sha384};
use tfs::keys::{KeyArea, Secret};

const POOL: [u8; 16] = [0x4b; 16];
const LEN: usize = KEYSLOT_BLOCKS as usize * BLOCK_SIZE;

fuzz_target!(|data: &[u8]| {
    let mut b = vec![0u8; LEN];
    // Spread the input over the header, the first slots and the start of the table.
    for (i, &x) in data.iter().take(LEN - 48).enumerate() {
        let off = match i {
            0..4096 => i,
            _ => 4096 + (i - 4096) * 7 % (LEN - 48 - 4096),
        };
        b[off] = x;
    }
    b[..8].copy_from_slice(b"TFS-KEYS");
    b[10] = 0;
    b[16..32].copy_from_slice(&POOL);
    let sum = sha384(&b[..LEN - 48]);
    b[LEN - 48..].copy_from_slice(&sum);
    if let Ok(area) = KeyArea::decode(&b, 0, &POOL) {
        let _ = area.unlock(Secret::Recovery(&[0x52; 32]));
        let _ = area.unlock(Secret::KeyFile(&[0x4b; 32]));
    }
});
