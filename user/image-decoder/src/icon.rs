// SPDX-License-Identifier: MIT OR Apache-2.0
//! One picture of a Windows icon, in the size that the desktop shows: a PNG, or a bitmap with its lines from the bottom up and a
//! mask of one bit for each pixel after them. From Microsoft's description of bitmaps (`BITMAPINFOHEADER`).

use alloc::vec;
use alloc::vec::Vec;

/// The longest side that an icon can have.
const LONGEST: usize = 256;
const HEAD: usize = 40;

/// The size of `file`, and its pixels as red, green, blue and opacity.
fn read(file: &[u8]) -> Option<(usize, usize, Vec<u8>)> {
    if file.starts_with(b"\x89PNG") {
        let mut pixels = vec![0; LONGEST * LONGEST * 4];
        let limits = (file.len(), LONGEST, LONGEST * LONGEST);
        let (width, height, len) =
            super::png::decode(file, &mut pixels, limits.0, limits.1, limits.2)?;
        pixels.truncate(len);
        return Some((width as usize, height as usize, pixels));
    }
    let word = |at: usize| Some(u32::from_le_bytes(*file.get(at..)?.first_chunk()?) as usize);
    let half = |at: usize| Some(u16::from_le_bytes(*file.get(at..)?.first_chunk()?));
    let (head, width) = (word(0)?, word(4)?);
    // The lines of the mask count too.
    let height = word(8)? / 2;
    let sides = 1..=LONGEST;
    if head < HEAD || !sides.contains(&width) || !sides.contains(&height) || word(16)? != 0 {
        return None;
    }
    let bits = usize::from(half(14)?);
    let colours = match bits {
        1 | 4 | 8 => match word(32)? {
            0 => 1 << bits,
            few => few.min(1 << bits),
        },
        24 | 32 => 0,
        _ => return None,
    };
    let table = file.get(head..)?.get(..colours * 4)?;
    let line = |bits: usize| (width * bits).div_ceil(32) * 4;
    let rest = file.get(head + table.len()..)?;
    let (picture, mask) = rest.split_at_checked(line(bits) * height)?;
    // One with opacity can be without it.
    let mask = mask.get(..line(1) * height);
    let mut pixels = Vec::with_capacity(width * height * 4);
    for y in (0..height).rev() {
        let row = picture.get(y * line(bits)..)?;
        for x in 0..width {
            let colour = match bits {
                24 | 32 => row.get(x * bits / 8..)?,
                _ => {
                    let byte = usize::from(*row.get(x * bits / 8)?);
                    let number = byte >> (8 - bits - x * bits % 8) & ((1 << bits) - 1);
                    table.get(number * 4..)?
                }
            };
            let [blue, green, red] = *colour.first_chunk()?;
            let opacity = if bits == 32 { *colour.get(3)? } else { 0 };
            pixels.extend([red, green, blue, opacity]);
        }
    }
    // Older ones leave the opacity at 0 everywhere, and have only the mask.
    if pixels.as_chunks::<4>().0.iter().all(|pixel| pixel[3] == 0) {
        for (at, pixel) in pixels.as_chunks_mut::<4>().0.iter_mut().enumerate() {
            let (x, y) = (at % width, height - 1 - at / width);
            let is_hidden = mask.is_some_and(|mask| {
                let byte = mask[y * line(1) + x / 8];
                byte >> (7 - x % 8) & 1 != 0
            });
            pixel[3] = if is_hidden { 0 } else { 255 };
        }
    }
    Some((width, height, pixels))
}

/// Write the icon with `edge` pixels on each side. Each is the mean of what it covers.
pub fn decode(file: &[u8], edge: usize, out: &mut [u8]) -> Option<()> {
    let (width, height, pixels) = read(file)?;
    let out = out.get_mut(..edge * edge * 4)?;
    // The parts of the source's pixels that a new one covers: `(which, how much)`, in units of 1/edge.
    let covered = |to: usize, side: usize| {
        let (start, end) = (to * side, (to + 1) * side);
        (start / edge..end.div_ceil(edge)).map(move |from| {
            let part = end.min((from + 1) * edge) - start.max(from * edge);
            (from, part as u64)
        })
    };
    for (at, to) in out.as_chunks_mut::<4>().0.iter_mut().enumerate() {
        let mut sums = [0; 4];
        for (y, tall) in covered(at / edge, height) {
            for (x, wide) in covered(at % edge, width) {
                let from = pixels.get((y * width + x) * 4..)?.first_chunk::<4>()?;
                let weight = tall * wide * u64::from(from[3]);
                for (sum, colour) in sums.iter_mut().zip(&from[..3]) {
                    *sum += weight * u64::from(*colour);
                }
                sums[3] += weight;
            }
        }
        let opacity = sums[3];
        let all = (width * height) as u64;
        for (to, sum) in to.iter_mut().zip(&sums[..3]) {
            *to = (sum + opacity / 2).checked_div(opacity).unwrap_or(0) as u8;
        }
        to[3] = ((opacity + all / 2) / all) as u8;
    }
    Some(())
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A bitmap of `width` by `height`, with the colour table, the lines and the mask in `rest`.
    fn bitmap(width: u32, height: u32, bits: u16, rest: &[u8]) -> Vec<u8> {
        let mut file = vec![];
        for word in [40, width, height * 2] {
            file.extend(u32::to_le_bytes(word));
        }
        file.extend([1, 0]);
        file.extend(bits.to_le_bytes());
        file.extend([0; 24]);
        file.extend(rest);
        file
    }

    #[test]
    fn with_opacity_and_from_the_bottom_up() {
        let file = bitmap(
            2,
            2,
            32,
            &[3, 2, 1, 255, 6, 5, 4, 128, 9, 8, 7, 0, 12, 11, 10, 255],
        );
        let mut out = [0; 16];
        decode(&file, 2, &mut out).unwrap();
        assert_eq!(out[..4], [0, 0, 0, 0]);
        assert_eq!(out[4..], [10, 11, 12, 255, 1, 2, 3, 255, 4, 5, 6, 128]);
        // Larger: each pixel becomes four.
        let mut large = [0; 64];
        decode(&file, 4, &mut large).unwrap();
        assert_eq!(large[32..40], [1, 2, 3, 255, 1, 2, 3, 255]);
        // One pixel: what is not seen has no colour to give.
        let mut one = [0; 4];
        decode(&file, 1, &mut one).unwrap();
        assert_eq!(one, [5, 6, 7, 160]);
    }

    #[test]
    fn with_a_table_and_a_mask() {
        for (bits, line) in [
            (1, [0b0100_0000, 0, 0, 0]),
            (4, [0x01, 0, 0, 0]),
            (8, [0, 1, 0, 0]),
        ] {
            let mut rest = vec![0; 4 << bits];
            rest[4..7].copy_from_slice(&[30, 20, 10]);
            rest.extend(line);
            rest.extend([0b1000_0000, 0, 0, 0]);
            let mut out = [0; 16];
            // Twice as wide as it is high.
            decode(&bitmap(2, 1, bits, &rest), 2, &mut out).unwrap();
            assert_eq!(out[..8], [0, 0, 0, 0, 10, 20, 30, 255], "{bits}");
            assert_eq!(out[8..], out[..8]);
        }
        let file = bitmap(1, 1, 24, &[3, 2, 1, 0, 0, 0, 0, 0]);
        let mut out = [0; 4];
        decode(&file, 1, &mut out).unwrap();
        assert_eq!(out, [1, 2, 3, 255]);
    }

    #[test]
    fn what_is_wrong_is_refused() {
        let good = bitmap(2, 2, 32, &[1; 16]);
        let mut out = [0; 16];
        assert!(decode(&good, 2, &mut out).is_some());
        for len in 0..good.len() {
            assert!(decode(&good[..len], 2, &mut out).is_none(), "{len}");
        }
        for (width, height, bits) in [(0, 2, 32), (2, 0, 32), (257, 1, 32), (2, 2, 16), (2, 2, 0)] {
            assert!(decode(&bitmap(width, height, bits, &[1; 4096]), 2, &mut out).is_none());
        }
        assert!(decode(b"\x89PNG\r\n\x1a\n", 2, &mut out).is_none());
        assert!(decode(&good, 3, &mut out).is_none());
    }
}
