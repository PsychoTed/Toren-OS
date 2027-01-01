// SPDX-License-Identifier: MIT OR Apache-2.0
//! Pictures of Linux programs in Toren's windows: which pixels go where. Some programs can only draw for a screen whose
//! units have a whole number of pixels, and Toren's screen has a scale in percent, so the sizes can differ.

use core::ops::Range;

/// Parts of a pixel that programs count scales in: `toren_wayland::PIXEL`, which is only there on Toren.
pub const PIXEL: u32 = 120;

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct Scale {
    /// The picture's pixels for each of the program's units, in parts ([`PIXEL`]). Not 0.
    pub picture: u32,
    /// The window's, as [`parts`] has them. Not 0.
    pub window: u32,
}

impl Scale {
    /// The picture's and the window's side of the fraction.
    fn sides(self) -> (u64, u64) {
        (self.picture.into(), self.window.into())
    }

    pub fn is_same(self) -> bool {
        let (picture, window) = self.sides();
        picture == window
    }

    /// The pixel of the picture that is shown at `n` in the window.
    pub fn source(self, n: u32) -> u32 {
        let (picture, window) = self.sides();
        (u64::from(n) * picture / window).min(u32::MAX.into()) as u32
    }

    /// Where the window shows these pixels of the picture.
    pub fn shown(self, pixels: Range<u32>) -> Range<u32> {
        let (picture, window) = self.sides();
        let place = |n: u32| {
            (u64::from(n) * window)
                .div_ceil(picture)
                .min(u32::MAX.into()) as u32
        };
        place(pixels.start)..place(pixels.end)
    }
}

/// `top` drawn over `bottom`. The highest 8 bits are alpha, and the other parts of `top` are already multiplied by it.
pub fn over(top: u32, bottom: u32) -> u32 {
    let rest = 255 - (top >> 24);
    if rest == 0 {
        return top;
    }
    // Two parts at a time, each with 16 bits: divided by 255, rounded.
    let mix = |pair: u32| {
        let product = (pair & 0xff_00ff) * rest + 0x80_0080;
        ((product + ((product >> 8) & 0xff_00ff)) >> 8) & 0xff_00ff
    };
    // A program can break the rule for its colours. Then they are as bright as they get.
    let add = |a: u32, b: u32| {
        let sum = a + b;
        let full = sum & 0x100_0100;
        (sum | (full - (full >> 8))) & 0xff_00ff
    };
    let low = add(top & 0xff_00ff, mix(bottom));
    let high = add((top >> 8) & 0xff_00ff, mix(bottom >> 8));
    high << 8 | low
}

/// Pixels for each of a program's units on a screen with this scale, in parts ([`PIXEL`]). At least 1.
pub fn parts(percent: u32) -> u32 {
    let parts = (u64::from(percent) * u64::from(PIXEL) + 50) / 100;
    parts.clamp(1, u32::MAX.into()) as u32
}

/// The program's units in so many pixels of a window, at least 1.
pub fn window_units(pixels: u32, scale: u32) -> u32 {
    let units = u64::from(pixels) * u64::from(PIXEL) / u64::from(scale.max(1));
    units.clamp(1, u32::MAX.into()) as u32
}

/// A place in a window in 256ths of the program's units.
pub fn window_place(pixels: i32, scale: u32) -> i32 {
    let place = i64::from(pixels) * 256 * i64::from(PIXEL) / i64::from(scale.max(1));
    place.clamp(i32::MIN.into(), i32::MAX.into()) as i32
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn every_pixel_of_the_window_is_in_the_part_that_shows_its_source() {
        for (picture, percent) in [(1, 100), (1, 200), (2, 200), (2, 150), (2, 125), (1, 133)] {
            let picture = picture * PIXEL;
            let window = parts(percent);
            let scale = Scale { picture, window };
            assert_eq!(scale.is_same(), picture == window);
            for start in 0..40 {
                for end in start..40 {
                    let shown = scale.shown(start..end);
                    for n in 0..100 {
                        let inside = (start..end).contains(&scale.source(n));
                        assert_eq!(shown.contains(&n), inside, "{scale:?} {start}..{end} {n}");
                    }
                }
            }
        }
    }

    #[test]
    fn one_colour_over_another() {
        for alpha in 0..=255 {
            for (top, bottom) in [(0, 255), (255, 0), (7, 200), (255, 255), (128, 1)] {
                let expected = (top + (bottom * (255 - alpha) + 127) / 255).min(255);
                for shift in [0, 8, 16] {
                    let mixed = over(alpha << 24 | top << shift, 0xff00_0000 | bottom << shift);
                    assert_eq!(
                        mixed,
                        0xff00_0000 | expected << shift,
                        "{alpha} {top} {bottom}"
                    );
                }
            }
        }
    }

    #[test]
    fn units() {
        let scale = Scale {
            picture: 2 * PIXEL,
            window: parts(150),
        };
        assert_eq!([0, 100, 125, 133, 200].map(parts), [1, 120, 150, 160, 240]);
        assert_eq!(window_units(300, parts(150)), 200);
        assert_eq!(window_units(1, parts(400)), 1);
        assert_eq!(window_place(3, parts(200)), 384);
        assert_eq!(window_place(-3, parts(150)), -512);
        assert_eq!(window_place(i32::MIN, PIXEL), i32::MIN);
        assert_eq!(scale.shown(0..400), 0..300);
    }
}
