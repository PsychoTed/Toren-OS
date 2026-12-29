// SPDX-License-Identifier: MIT OR Apache-2.0
//! A palette in a message.

use crate::Palette;

impl Palette {
    /// The length of [`Palette::to_bytes`].
    pub const BYTES: usize = 30;

    /// The colours in the order of the fields, for a message between two programs.
    pub fn to_bytes(self) -> [u8; Self::BYTES] {
        let Self {
            background,
            surface,
            surface_raised,
            text,
            text_bright,
            text_dim,
            accent,
            ok,
            warning,
            error,
        } = self;
        let colours = [
            background,
            surface,
            surface_raised,
            text,
            text_bright,
            text_dim,
            accent,
            ok,
            warning,
            error,
        ];
        let mut bytes = [0; Self::BYTES];
        bytes.as_chunks_mut().0.copy_from_slice(&colours);
        bytes
    }

    pub fn from_bytes(bytes: &[u8; Self::BYTES]) -> Self {
        let mut colours = bytes.as_chunks().0.iter().copied();
        let mut next = || colours.next().unwrap_or_default();
        // Fields are filled in the order they are written here.
        Self {
            background: next(),
            surface: next(),
            surface_raised: next(),
            text: next(),
            text_bright: next(),
            text_dim: next(),
            accent: next(),
            ok: next(),
            warning: next(),
            error: next(),
        }
    }

    /// Its text is brighter than what is behind it, to the eye.
    pub fn is_dark(&self) -> bool {
        let brightness = |[red, green, blue]: [u8; 3]| {
            2126 * u32::from(red) + 7152 * u32::from(green) + 722 * u32::from(blue)
        };
        brightness(self.background) < brightness(self.text)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn there_and_back() {
        let bytes = core::array::from_fn(|at| at as u8);
        let palette = Palette::from_bytes(&bytes);
        assert_eq!(
            (palette.background, palette.error),
            ([0, 1, 2], [27, 28, 29])
        );
        assert_eq!(palette.to_bytes(), bytes);
        assert!(palette.is_dark());
        let light = Palette::from_bytes(&core::array::from_fn(|at| 255 - at as u8));
        assert!(!light.is_dark());
    }
}
