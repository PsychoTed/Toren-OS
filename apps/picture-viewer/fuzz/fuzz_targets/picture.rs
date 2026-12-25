// SPDX-License-Identifier: MIT OR Apache-2.0
//! The picture viewer's decoders with files that nobody checked, as they are: PNG and JPEG. PNG files whose
//! checksums are put right are tried by `user/image-decoder/fuzz`, with the same decoder.
#![no_main]
#![forbid(unsafe_code)]

extern crate alloc;

// The app also has the limits that this target replaces.
#[allow(dead_code)]
#[path = "../../src/decode.rs"]
mod decode;

use decode::{Limits, Refused, decode_within};
use libfuzzer_sys::fuzz_target;

const LIMITS: Limits = Limits {
    edge: 512,
    pixels: 128 * 128,
};

fuzz_target!(|data: &[u8]| {
    let first = decode_within(data, LIMITS);
    if !data.starts_with(b"\x89PNG\r\n\x1a\n") && !data.starts_with(b"\xff\xd8\xff") {
        assert_eq!(first.unwrap_err(), Refused::Kind);
        return;
    }
    // The same file gives the same answer.
    let again = decode_within(data, LIMITS);
    match (first, again) {
        (Ok(first), Ok(again)) => {
            let (width, height) = (first.width(), first.height());
            assert!(width as usize * height as usize <= LIMITS.pixels);
            assert_eq!((width, height), (again.width(), again.height()));
        }
        (Err(first), Err(again)) => assert_eq!(first, again),
        _ => panic!("two answers for one file"),
    }
});
