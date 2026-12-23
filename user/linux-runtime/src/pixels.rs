// SPDX-License-Identifier: MIT OR Apache-2.0
//! Pictures of Linux programs in Toren's windows: which pixels go where. A program draws for a screen whose units have
//! a whole number of pixels, and Toren's screen has a scale in percent, so the sizes can differ.

use core::ops::Range;

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct Scale {
    /// The picture's pixels for each of the program's units. Not 0.
    pub picture: u32,
    /// The window's pixels for a hundred of them. Not 0.
    pub percent: u32,
}

impl Scale {
    /// The picture's and the window's side of the fraction.
    fn sides(self) -> (u64, u64) {
        (u64::from(self.picture) * 100, u64::from(self.percent))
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

/// The program's units in so many pixels of a window, at least 1.
pub fn window_units(pixels: u32, percent: u32) -> u32 {
    let units = u64::from(pixels) * 100 / u64::from(percent.max(1));
    units.clamp(1, u32::MAX.into()) as u32
}

/// A place in a window in 256ths of the program's units.
pub fn window_place(pixels: i32, percent: u32) -> i32 {
    let place = i64::from(pixels) * 256 * 100 / i64::from(percent.max(1));
    place.clamp(i32::MIN.into(), i32::MAX.into()) as i32
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn every_pixel_of_the_window_is_in_the_part_that_shows_its_source() {
        for (picture, percent) in [(1, 100), (1, 200), (2, 200), (2, 150), (2, 125), (1, 133)] {
            let scale = Scale { picture, percent };
            assert_eq!(scale.is_same(), picture * 100 == percent);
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
    fn units() {
        let scale = Scale {
            picture: 2,
            percent: 150,
        };
        assert_eq!(window_units(300, 150), 200);
        assert_eq!(window_units(1, 400), 1);
        assert_eq!(window_place(3, 200), 384);
        assert_eq!(window_place(-3, 150), -512);
        assert_eq!(window_place(i32::MIN, 100), i32::MIN);
        assert_eq!(scale.shown(0..400), 0..300);
    }
}
