// SPDX-License-Identifier: MIT OR Apache-2.0
//! Fixed, opaque compositor colours. Never read the active theme here.
use toren_settings::Palette;

/// Night with the system's gold as the accent (ADR-0070).
pub const TRUSTED: Palette = Palette {
    accent: toren_settings::SYSTEM_GOLD,
    ..toren_settings::NIGHT
};

pub fn decoration(trusted: bool, selected: &Palette) -> &Palette {
    if trusted { &TRUSTED } else { selected }
}

/// Fill the whole slot until a correctly sized frame arrives. At fractional
/// scales its final row or column may remain visible beneath a valid frame.
pub fn slot_fill(trusted: bool, selected: &Palette, ready: bool, scaled: bool) -> Option<[u8; 3]> {
    (!ready || scaled).then(|| decoration(trusted, selected).background)
}

#[cfg(test)]
mod tests {
    use super::*;
    use toren_settings::Theme;

    #[test]
    fn day_cannot_colour_a_missing_frame_or_scaling_seam() {
        let day = Theme::Day.palette();
        assert_ne!(day.background, TRUSTED.background);
        for (ready, scaled) in [(false, false), (false, true), (true, true)] {
            assert_eq!(
                slot_fill(true, day, ready, scaled),
                Some(TRUSTED.background)
            );
            assert_eq!(slot_fill(false, day, ready, scaled), Some(day.background));
        }
        assert_eq!(slot_fill(true, day, true, false), None);
    }

    #[test]
    fn trusted_controls_ignore_theme_changes() {
        for theme in Theme::ALL {
            let selected = theme.palette();
            assert_eq!(decoration(true, selected), &TRUSTED);
            assert_eq!(decoration(false, selected), selected);
        }
        assert_eq!(TRUSTED.background, [0x10, 0x14, 0x1c]);
        assert_eq!(TRUSTED.accent, [0xd9, 0x9a, 0x45]);
    }
}
