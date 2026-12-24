// SPDX-License-Identifier: MIT OR Apache-2.0
//! The PNG decoder with files that nobody checked. Most changes to a file break one of its
//! checksums, and the decoder then stops early, so three kinds of files are tried:
//!
//! 1. the input as it is,
//! 2. the input with the checksum of each chunk put right,
//! 3. for an input that is not a PNG file: a file made around it, whose header, palette and rows
//!    come from the input and whose checksums are all right.
#![no_main]
#![forbid(unsafe_code)]

#[path = "../../src/png.rs"]
mod png;

use libfuzzer_sys::fuzz_target;

const SIGNATURE: &[u8] = b"\x89PNG\r\n\x1a\n";
const MAX_BYTES: usize = 64 << 10;
const MAX_EDGE: usize = 128;
const MAX_PIXELS: usize = 64 * 64;
/// What the decoder must not touch: everything after the picture.
const UNTOUCHED: u8 = 0xa5;

fuzz_target!(|data: &[u8]| {
    check(data);
    if data.starts_with(SIGNATURE) {
        check(&repaired(data));
    } else if let Some(file) = built(data) {
        check(&file);
    }
});

fn check(file: &[u8]) {
    let mut output = vec![UNTOUCHED; MAX_PIXELS * 4 + 4096];
    let Some((width, height, length)) =
        png::decode(file, &mut output, MAX_BYTES, MAX_EDGE, MAX_PIXELS)
    else {
        return;
    };
    let (width, height) = (width as usize, height as usize);
    assert!(file.len() <= MAX_BYTES);
    assert!((1..=MAX_EDGE).contains(&width) && (1..=MAX_EDGE).contains(&height));
    assert!(width * height <= MAX_PIXELS);
    assert_eq!(length, width * height * 4);
    assert!(output[length..].iter().all(|byte| *byte == UNTOUCHED));
    // The same file gives the same picture, whatever was in the memory before.
    let mut again = vec![!UNTOUCHED; length];
    assert_eq!(
        png::decode(file, &mut again, MAX_BYTES, MAX_EDGE, MAX_PIXELS),
        Some((width as u32, height as u32, length))
    );
    assert_eq!(again, output[..length]);
}

/// `file` with the right checksum on every whole chunk.
fn repaired(file: &[u8]) -> Vec<u8> {
    let mut file = file.to_vec();
    let mut at = SIGNATURE.len();
    while let Some(length) = file.get(at..at + 4) {
        let length = u32::from_be_bytes(length.try_into().unwrap()) as usize;
        let end = at + 8 + length;
        if end + 4 > file.len() {
            break;
        }
        let crc = crc32(&file[at + 4..end]);
        file[end..end + 4].copy_from_slice(&crc.to_be_bytes());
        at = end + 4;
    }
    file
}

/// Size, depth, colour type, interlacing and the length of the palette, then the palette, the
/// transparency and the rows, which are stored without compression.
fn built(data: &[u8]) -> Option<Vec<u8>> {
    let (&[width, height, depth, colour, interlace, palette], rest) = data.split_first_chunk()?;
    let (palette, rest) = rest.split_at_checked(usize::from(palette))?;
    let (transparent, rows) = rest.split_at_checked(palette.len() / 3)?;
    let mut header = vec![0, 0, 0, width, 0, 0, 0, height];
    header.extend([1 << (depth % 5), colour % 7, 0, 0, interlace % 2]);
    let mut file = SIGNATURE.to_vec();
    chunk(&mut file, b"IHDR", &header);
    if !palette.is_empty() {
        chunk(&mut file, b"PLTE", palette);
        chunk(&mut file, b"tRNS", transparent);
    }
    let mut stream = vec![0x78, 0x01];
    let mut blocks = rows.chunks(0xffff).peekable();
    while let Some(block) = blocks.next() {
        let length = block.len() as u16;
        stream.push(u8::from(blocks.peek().is_none()));
        stream.extend(length.to_le_bytes());
        stream.extend((!length).to_le_bytes());
        stream.extend(block);
    }
    stream.extend(adler32(rows).to_be_bytes());
    chunk(&mut file, b"IDAT", &stream);
    chunk(&mut file, b"IEND", &[]);
    Some(file)
}

fn chunk(file: &mut Vec<u8>, kind: &[u8; 4], data: &[u8]) {
    file.extend((data.len() as u32).to_be_bytes());
    let start = file.len();
    file.extend(kind);
    file.extend(data);
    let crc = crc32(&file[start..]);
    file.extend(crc.to_be_bytes());
}

fn crc32(data: &[u8]) -> u32 {
    !data.iter().fold(!0, |crc, byte| {
        (0..8).fold(crc ^ u32::from(*byte), |crc, _| {
            (crc >> 1) ^ (0xedb8_8320 & 0u32.wrapping_sub(crc & 1))
        })
    })
}

fn adler32(data: &[u8]) -> u32 {
    let (a, b) = data.iter().fold((1, 0), |(a, b), byte| {
        let a = (a + u32::from(*byte)) % 65521;
        (a, (b + a) % 65521)
    });
    b << 16 | a
}
