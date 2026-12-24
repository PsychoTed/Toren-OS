//! The console font: Noto Sans Mono from the crate `noto-sans-mono-bitmap`, in one size.
//!
//! The crate stores a byte for every pixel of the cell, and most of them are empty. build.rs keeps
//! only the box around the ink of each character, which is less than half as much. The picture is
//! the same pixel for pixel: the self-test compares every character with the crate.

/// The box around the ink of a character, and where in [`PIXELS`] its rows are.
#[derive(Clone, Copy)]
struct Ink {
    start: u16,
    left: u8,
    top: u8,
    width: u8,
    height: u8,
}

// WIDTH, HEIGHT, INK (' '..='~', then '\u{a1}'..='\u{ff}', then '\u{fffd}') and PIXELS.
include!(concat!(env!("OUT_DIR"), "/font.rs"));

pub struct Glyph {
    left: usize,
    top: usize,
    width: usize,
    pixels: &'static [u8],
}

/// The picture of `ch`, or of '?' when the font does not have it.
pub fn glyph(ch: char) -> Glyph {
    let index = match ch {
        ' '..='~' => ch as usize - 0x20,
        '\u{a1}'..='\u{ff}' => ch as usize - 0xa1 + 95,
        '\u{fffd}' => INK.len() - 1,
        _ => '?' as usize - 0x20,
    };
    let ink = INK[index];
    let (start, width) = (ink.start as usize, ink.width as usize);
    Glyph {
        left: ink.left as usize,
        top: ink.top as usize,
        width,
        pixels: &PIXELS[start..start + width * ink.height as usize],
    }
}

impl Glyph {
    /// Row `y` of the cell: the column where its ink starts, and how much ink (0-255) each pixel
    /// from there on has. The pixels outside have none.
    pub fn row(&self, y: usize) -> (usize, &'static [u8]) {
        let row = y.checked_sub(self.top).and_then(|y| self.pixels.get(y * self.width..(y + 1) * self.width));
        (self.left, row.unwrap_or(&[]))
    }
}

/// Self-test: every character looks as it does in the crate.
#[cfg(feature = "selftest")]
pub fn same_as_crate() -> bool {
    use noto_sans_mono_bitmap::{FontWeight::Regular, RasterHeight::Size20, get_raster};
    ('\0'..='\u{ffff}').all(|ch| {
        let Some(raster) = get_raster(ch, Regular, Size20).or_else(|| get_raster('?', Regular, Size20)) else { return false };
        let ours = glyph(ch);
        // One row more than the cell has: the gap between the lines is empty.
        ours.row(HEIGHT).1.is_empty()
            && raster.width() == WIDTH
            && raster.rows().count() == HEIGHT
            && raster.rows().enumerate().all(|(y, row)| {
                let (left, ink) = ours.row(y);
                left + ink.len() <= WIDTH
                    && row.iter().enumerate().all(|(x, &i)| i == ink.get(x.wrapping_sub(left)).copied().unwrap_or(0))
            })
    })
}
