// SPDX-License-Identifier: MIT OR Apache-2.0
//! Checksummor. Bara granskad kod (RustCrypto `sha2`, the `blake3` reference crate), aldrig egna
//! primitiver (CRYPTO.md).
//!
//! En checksumma skyddar mot korruption (trasiga sektorer, bitröta, felriktade skrivningar), inte
//! mot en angripare: den som kan skriva till disken kan också räkna om summan. Skydd mot
//! manipulation kommer med AEAD-taggar och MAC när krypteringen byggs (TFS.md).

use sha2::{Digest, Sha384};

use super::SHA384_LEN;

/// SHA-384 över `data`.
pub fn sha384(data: &[u8]) -> [u8; SHA384_LEN] {
    let mut out = [0u8; SHA384_LEN];
    out.copy_from_slice(&Sha384::digest(data));
    out
}

/// De första 128 bitarna av SHA-384 över `data`. Används i blockpekare (`cksum_alg` 1).
pub fn sha384_trunc128(data: &[u8]) -> [u8; 16] {
    let full = sha384(data);
    let mut out = [0u8; 16];
    out.copy_from_slice(&full[..16]);
    out
}

/// BLAKE3 over `data`, all 256 bits. Unencrypted blocks keep all of it in their pointer
/// (`cksum` and `tag`, format v0.11).
pub fn blake3_256(data: &[u8]) -> [u8; 32] {
    *blake3::hash(data).as_bytes()
}

/// The first 128 bits of BLAKE3 over `data`. Used in block pointers (`cksum_alg` 2).
pub fn blake3_trunc128(data: &[u8]) -> [u8; 16] {
    let full = blake3::hash(data);
    let mut out = [0u8; 16];
    out.copy_from_slice(&full.as_bytes()[..16]);
    out
}
