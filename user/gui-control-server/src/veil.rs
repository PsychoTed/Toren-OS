// SPDX-License-Identifier: MIT OR Apache-2.0
//! While a system dialog has the focus, everything else on the screen is
//! dark and nearly grey (ADR-0070). An app can draw a copy of the dialog
//! inside its own window, but it cannot darken the desktop around it.

/// Of 256: how much of the light is left.
const LIGHT: u32 = 60;

/// One pixel of the darkened desktop, from its three channels in any order.
pub fn dim(rgb: [u8; 3]) -> [u8; 3] {
    let [a, b, c] = rgb.map(u32::from);
    // Equal weights would do, but the middle channel is green in every
    // layout the compositor meets, and the eye follows green.
    let grey = (a + 2 * b + c) / 4;
    [a, b, c].map(|channel| ((channel + 3 * grey) * LIGHT / (4 * 256)) as u8)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::trusted_colors::TRUSTED;
    use toren_settings::{Theme, meets_contrast};

    #[test]
    fn everything_gets_darker_and_loses_its_colour() {
        for channel in 0..=255 {
            for rgb in [[channel, 0, 0], [0, channel, 0], [channel, channel, 255]] {
                let dark = dim(rgb);
                assert!(dark.iter().max() <= rgb.iter().max());
                let spread = |[a, b, c]: [u8; 3]| a.max(b).max(c) - a.min(b).min(c);
                assert!(spread(dark) <= spread(rgb) / 8 + 1);
            }
        }
        assert_eq!(dim([0; 3]), [0; 3]);
        assert_eq!(dim([255; 3]), [59; 3]);
    }

    #[test]
    fn the_gold_frame_stands_out_from_the_brightest_desktop() {
        // White is the brightest a window or a wallpaper can be.
        assert!(meets_contrast(TRUSTED.accent, dim([255; 3]), 45));
        for theme in Theme::ALL {
            assert!(meets_contrast(
                TRUSTED.accent,
                dim(theme.palette().accent),
                45
            ));
        }
    }
}
