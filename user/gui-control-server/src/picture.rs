// SPDX-License-Identifier: MIT OR Apache-2.0
//! An installed app's own icon, in colour, drawn smaller than it is.
#![forbid(unsafe_code)]

pub use toren_gui_proto::installed::EDGE;
use toren_gui_proto::installed::Name;
use toren_gui_proto::pick::valid_name;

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

/// The side of the drawing in a shortcut's picture of one of Toren's own programs, and where it begins in the masks
/// (`Display::mask`): after those of 20 and 30 pixels.
const DRAWING: usize = 40;
const BEFORE: usize = 20 * 20 + 30 * 30;
/// What it lies on, so that it can be read on any background, the drawing itself, and how round the corners are. Always
/// those of Toren Night, as the picture is a file that stays when the theme changes.
const PLATE: [u8; 3] = toren_settings::NIGHT.surface_raised;
const LINES: [u8; 3] = toren_settings::NIGHT.text_bright;
const ROUND: usize = 14;

/// Pixel (`x`, `y`) of the picture that a shortcut has for one of Toren's own programs, whose icon is only a mask.
pub fn own(mask: &[u8; 12900], (x, y): (usize, usize)) -> [u8; 4] {
    // How far into the square of a corner it is, in half pixels.
    let into = |at: usize| (2 * ROUND).saturating_sub(2 * at.min(EDGE - 1 - at) + 1);
    let (dx, dy) = (into(x), into(y));
    if dx * dx + dy * dy > 4 * ROUND * ROUND {
        return [0; 4];
    }
    let from = (EDGE - DRAWING) / 2;
    let inside = |at: usize| at.checked_sub(from).filter(|&at| at < DRAWING);
    let alpha = match (inside(x), inside(y)) {
        (Some(x), Some(y)) => u32::from(mask[BEFORE + y * DRAWING + x]),
        _ => 0,
    };
    let [r, g, b] = core::array::from_fn(|i| {
        ((u32::from(PLATE[i]) * (255 - alpha) + u32::from(LINES[i]) * alpha) / 255) as u8
    });
    [r, g, b, 255]
}

/// A program's name as the name of a file.
pub fn file_name(name: &str) -> Option<Name> {
    let mut bytes = [0; toren_gui_proto::installed::NAME];
    let to = bytes.get_mut(..name.len())?;
    to.copy_from_slice(name.as_bytes());
    to.iter_mut()
        .filter(|byte| **byte == b'/')
        .for_each(|byte| *byte = b'-');
    Name::clean(core::str::from_utf8(to).ok()?).filter(|name| valid_name(name.as_str()))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_shortcut_to_an_own_program_has_its_drawing_on_a_plate() {
        let mut mask = [0; 12900];
        mask[BEFORE..][..DRAWING * DRAWING].fill(255);
        assert_eq!(own(&mask, (0, 0)), [0; 4]);
        assert_eq!(own(&mask, (EDGE - 1, EDGE - 1)), [0; 4]);
        assert_eq!(
            own(&mask, (EDGE / 2, 0)),
            [PLATE[0], PLATE[1], PLATE[2], 255]
        );
        assert_eq!(own(&mask, (EDGE / 2, EDGE / 2)), [255; 4]);
        assert_eq!(own(&[0; 12900], (EDGE / 2, EDGE / 2))[..3], PLATE);
    }

    #[test]
    fn a_program_s_name_becomes_a_file_s() {
        let name = |name| file_name(name).map(|name| name.as_str().to_owned());
        assert_eq!(name("AC/DC"), Some("AC-DC".into()));
        assert_eq!(name("Wetter für Zürich"), Some("Wetter für Zürich".into()));
        assert_eq!(name(".."), None);
        assert_eq!(name(&"x".repeat(65)), None);
    }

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
