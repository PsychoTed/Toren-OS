// SPDX-License-Identifier: MIT OR Apache-2.0
//! Draws a picture stretched over a box, bilinear, in whole numbers.
//!
//! Toren builds apps without SSE, so every `f32` operation is a function call. tiny-skia uses dozens
//! of them for each pixel, and a picture has several hundred thousand pixels (GUI-177). Here only the
//! places of the columns and rows are floating point.

use super::canvas::ImageData;
use alloc::vec::Vec;

/// Where the picture goes, in pixels of the target. May reach outside it.
pub(super) struct Place {
    pub x: f32,
    pub y: f32,
    pub width: f32,
    pub height: f32,
}

/// Between which two columns (or rows) of the picture a pixel lies, and how near the second it is, 0 to 255.
#[derive(Clone, Copy)]
struct Between {
    first: usize,
    second: usize,
    near: u32,
}

/// The pixels of `0..limit` whose centres the box from `start` covers: the first one, and for each
/// where it lies among the `source` pixels.
fn covered(start: f32, length: f32, limit: usize, source: u32) -> (usize, Vec<Between>) {
    let (start, length) = (f64::from(start), f64::from(length));
    // The cast rounds down, and holds what is too large.
    let pixel = |edge: f64| ((edge + 0.5).max(0.0) as usize).min(limit);
    let (from, to) = (pixel(start), pixel(start + length));
    let scale = f64::from(source) / length;
    let last = source - 1;
    let places = (from..to).map(|at| {
        let place = ((at as f64 + 0.5 - start) * scale - 0.5).clamp(0.0, f64::from(last));
        let first = place as u32;
        Between {
            first: first as usize,
            second: (first + 1).min(last) as usize,
            near: ((place - f64::from(first)) * 256.0) as u32,
        }
    });
    (from, places.collect())
}

/// Two of the four channels, each with 16 bits to calculate in.
const PAIR: u32 = 0x00ff_00ff;
const HALF: u32 = 0x0080_0080;

/// From `a` to `b`, `near` 256ths of the way, rounded. Each channel stays between its two values, so
/// nothing runs into the next one, and a premultiplied pixel stays one.
fn mix(a: u32, b: u32, near: u32) -> u32 {
    let pair =
        |a: u32, b: u32| (((a & PAIR) * (256 - near) + (b & PAIR) * near + HALF) >> 8) & PAIR;
    pair(a, b) | pair(a >> 8, b >> 8) << 8
}

/// `above`, premultiplied, over `below`.
fn over(above: [u8; 4], below: [u8; 4]) -> [u8; 4] {
    let rest = 255 - u32::from(above[3]);
    core::array::from_fn(|i| {
        let sum = u32::from(above[i]) + (u32::from(below[i]) * rest + 127) / 255;
        sum.min(255) as u8
    })
}

/// Draw `image` into `pixels`, rows of `width`. `mask` is as long as `pixels`; 0 keeps a pixel.
pub(super) fn draw(
    pixels: &mut [[u8; 4]],
    width: usize,
    mask: Option<&[u8]>,
    image: &ImageData,
    place: &Place,
) {
    if width == 0 || !(place.width > 0.0 && place.height > 0.0) {
        return;
    }
    let (left, columns) = covered(place.x, place.width, width, image.width);
    let (top, rows) = covered(place.y, place.height, pixels.len() / width, image.height);
    let source = image.pixels.as_chunks::<4>().0;
    let source_row = |y: usize| {
        let stride = image.width as usize;
        &source[y * stride..][..stride]
    };
    for (y, row) in (top..).zip(rows) {
        let (upper, lower) = (source_row(row.first), source_row(row.second));
        let start = y * width + left;
        let line = &mut pixels[start..][..columns.len()];
        for (x, (pixel, column)) in line.iter_mut().zip(&columns).enumerate() {
            if mask.is_some_and(|mask| mask[start + x] == 0) {
                continue;
            }
            let along = |from: &[[u8; 4]]| {
                let (a, b) = (from[column.first], from[column.second]);
                mix(u32::from_le_bytes(a), u32::from_le_bytes(b), column.near)
            };
            let colour = mix(along(upper), along(lower), row.near).to_le_bytes();
            *pixel = match colour[3] {
                255 => colour,
                _ => over(colour, *pixel),
            };
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::app::canvas::Image;
    use alloc::vec;

    /// Every pixel another colour, some of them see-through.
    fn picture(width: u32, height: u32) -> Image {
        let pixels = (0..width * height).flat_map(|i| {
            let alpha = if i % 3 == 0 { 90 } else { 255 };
            [i * 37, i * 11 + 80, i * 5, alpha].map(|v| v as u8)
        });
        Image::from_rgba(width, height, pixels.collect()).unwrap()
    }

    fn paper(width: usize, height: usize) -> Vec<[u8; 4]> {
        vec![[40, 90, 200, 255]; width * height]
    }

    fn place(x: f32, y: f32, width: f32, height: f32) -> Place {
        Place {
            x,
            y,
            width,
            height,
        }
    }

    #[test]
    fn the_same_picture_as_tiny_skia_makes() {
        for (size, at) in [
            ((7, 5), place(3.0, 2.0, 7.0, 5.0)),
            ((7, 5), place(4.5, 1.25, 50.0, 41.0)),
            ((60, 50), place(2.0, 3.0, 21.0, 17.0)),
            ((9, 9), place(-20.0, -10.0, 90.0, 80.0)),
            ((1, 1), place(1.0, 1.0, 30.0, 30.0)),
        ] {
            let image = picture(size.0, size.1);
            let mut ours = paper(64, 48);
            draw(&mut ours, 64, None, &image.0, &at);
            let mut theirs = paper(64, 48);
            tiny_skia::PixmapMut::from_bytes(theirs.as_flattened_mut(), 64, 48)
                .unwrap()
                .draw_pixmap(
                    0,
                    0,
                    tiny_skia::PixmapRef::from_bytes(&image.0.pixels, size.0, size.1).unwrap(),
                    &tiny_skia::PixmapPaint {
                        quality: tiny_skia::FilterQuality::Bilinear,
                        ..Default::default()
                    },
                    tiny_skia::Transform::from_row(
                        at.width / size.0 as f32,
                        0.0,
                        0.0,
                        at.height / size.1 as f32,
                        at.x,
                        at.y,
                    ),
                    None,
                );
            for (i, (a, b)) in ours.iter().zip(&theirs).enumerate() {
                let far = a.iter().zip(b).any(|(a, b)| a.abs_diff(*b) > 3);
                assert!(!far, "{size:?}, {} {}: {a:?} {b:?}", i % 64, i / 64);
            }
        }
    }

    #[test]
    fn a_part_is_drawn_as_in_the_whole() {
        let image = picture(9, 9);
        let mut whole = paper(64, 48);
        draw(&mut whole, 64, None, &image.0, &place(5.0, 4.0, 50.0, 40.0));
        // The same place, in a target that begins at 20, 10.
        let mut part = paper(16, 12);
        draw(
            &mut part,
            16,
            None,
            &image.0,
            &place(-15.0, -6.0, 50.0, 40.0),
        );
        for (y, row) in part.as_chunks::<16>().0.iter().enumerate() {
            assert_eq!(row[..], whole[(y + 10) * 64 + 20..][..16]);
        }
    }

    #[test]
    fn the_mask_and_a_place_outside_keep_the_pixels() {
        let image = picture(4, 4);
        let mut pixels = paper(8, 8);
        let mut mask = vec![0; 64];
        mask[9] = 255;
        draw(
            &mut pixels,
            8,
            Some(&mask),
            &image.0,
            &place(0.0, 0.0, 8.0, 8.0),
        );
        let changed = pixels.iter().zip(paper(8, 8)).filter(|(a, b)| **a != *b);
        assert_eq!(changed.count(), 1);
        for at in [
            place(8.0, 0.0, 8.0, 8.0),
            place(-9.0, 0.0, 8.0, 8.0),
            place(0.0, 1e30, 8.0, 8.0),
            place(f32::NAN, 0.0, 8.0, 8.0),
            place(0.0, 0.0, 0.0, 8.0),
            place(0.0, 0.0, 8.0, f32::NAN),
        ] {
            let mut pixels = paper(8, 8);
            draw(&mut pixels, 8, None, &image.0, &at);
            assert!(pixels == paper(8, 8), "{} {}", at.x, at.y);
        }
    }
}
