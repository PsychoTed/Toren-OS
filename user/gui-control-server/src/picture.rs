// SPDX-License-Identifier: MIT OR Apache-2.0
//! An installed app's own icon, in colour, drawn smaller than it is.
#![forbid(unsafe_code)]

pub use toren_gui_proto::installed::EDGE;

/// Red, green, blue and opacity for each pixel.
pub type Picture = [[u8; 4]; EDGE * EDGE];

/// What the picture has under pixel `at` of `size` along one side: at least one of its own.
fn under(at: usize, size: usize) -> core::ops::Range<usize> {
    let start = (at * EDGE / size).min(EDGE - 1);
    start..((at + 1) * EDGE).div_ceil(size).clamp(start + 1, EDGE)
}

/// Pixel (`x`, `y`) of `picture` when it is drawn `size` pixels wide and high over `background`.
pub fn over(
    picture: &Picture,
    (x, y): (usize, usize),
    size: usize,
    background: [u8; 3],
) -> [u8; 3] {
    let size = size.max(1);
    let (columns, rows) = (under(x, size), under(y, size));
    let whole = (columns.len() * rows.len() * 255) as u32;
    let (mut colour, mut opacity) = ([0; 3], 0);
    for row in rows {
        for [rgb @ .., a] in &picture[row * EDGE..][columns.clone()] {
            opacity += u32::from(*a);
            for (sum, c) in colour.iter_mut().zip(rgb) {
                *sum += u32::from(*c) * u32::from(*a);
            }
        }
    }
    core::array::from_fn(|i| {
        let behind = u32::from(background[i]) * (whole - opacity);
        ((colour[i] + behind + whole / 2) / whole) as u8
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_solid_picture_covers_and_a_clear_one_does_not() {
        for size in [1, 16, 20, 25, 30, 40, 60, 64, 80, 200] {
            for at in [0, size / 2, size - 1] {
                let solid = [[10, 20, 30, 255]; EDGE * EDGE];
                assert_eq!(over(&solid, (at, at), size, [200; 3]), [10, 20, 30]);
                let clear = [[10, 20, 30, 0]; EDGE * EDGE];
                assert_eq!(over(&clear, (at, at), size, [200; 3]), [200; 3]);
                let half = [[255, 255, 255, 51]; EDGE * EDGE];
                assert_eq!(over(&half, (at, at), size, [0; 3]), [51; 3]);
            }
        }
    }

    #[test]
    fn every_pixel_of_the_picture_counts_and_a_clear_ones_colour_does_not() {
        for size in [1, 7, 20, 33, 64] {
            let mut seen = [false; EDGE];
            (0..size).for_each(|at| seen[under(at, size)].fill(true));
            assert_eq!(seen, [true; EDGE], "{size}");
        }
        // Every other column is clear, and red, which must not show.
        let columns = core::array::from_fn(|i| match i % 2 {
            0 => [0, 0, 255, 255],
            _ => [255, 0, 0, 0],
        });
        assert_eq!(over(&columns, (0, 0), 32, [0; 3]), [0, 0, 128]);
    }
}
