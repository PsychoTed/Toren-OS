// SPDX-License-Identifier: MIT OR Apache-2.0
//! Where things are on the server, from the repository's address.

use crate::Checksum;
use alloc::format;
use alloc::string::String;

pub const INDEX: &str = "summary.idx";
pub const INDEX_SIGNATURE: &str = "summary.idx.sig";

/// A list of apps, packed with gzip ([`crate::Index::list`]).
pub fn list(checksum: &Checksum) -> String {
    format!("summaries/{checksum}.gz")
}

/// The first file of a commit's delta.
pub fn delta(commit: &Checksum) -> String {
    format!("{}/superblock", folder(commit))
}

/// A numbered part of a commit's delta.
pub fn part(commit: &Checksum, number: usize) -> String {
    format!("{}/{number}", folder(commit))
}

/// A file by itself.
pub fn loose(checksum: &Checksum) -> String {
    object(checksum, "filez")
}

/// A commit by itself.
pub fn commit(checksum: &Checksum) -> String {
    object(checksum, "commit")
}

/// The names in a folder.
pub fn names(checksum: &Checksum) -> String {
    object(checksum, "dirtree")
}

fn object(checksum: &Checksum, kind: &str) -> String {
    let hex = format!("{checksum}");
    let (first, rest) = hex.split_at(2);
    format!("objects/{first}/{rest}.{kind}")
}

/// The commit in base64, with `_` for `/` and nothing at the end, split after two characters.
fn folder(commit: &Checksum) -> String {
    const DIGITS: &[u8; 64] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+_";
    let mut text = String::from("deltas/");
    let (mut bits, mut count) = (0u32, 0u32);
    let mut push = |digit: u32| {
        if text.len() == "deltas/xx".len() {
            text.push('/');
        }
        let digit = DIGITS.get((digit & 63) as usize);
        text.push(digit.map_or('_', |d| char::from(*d)));
    };
    for byte in commit.0 {
        bits = bits << 8 | u32::from(byte);
        count = count.saturating_add(8);
        while let Some(left) = count.checked_sub(6) {
            push(bits >> left);
            count = left;
        }
    }
    // 256 bits are 42 digits and four bits.
    push(bits << 2);
    text
}
