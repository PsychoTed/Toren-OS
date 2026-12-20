// SPDX-License-Identifier: MIT OR Apache-2.0
//! Fixed, opaque compositor colours. Never read the active theme here.
use toren_settings::Palette;

pub const TRUSTED: Palette = toren_settings::NIGHT;

pub fn decoration(trusted: bool, selected: &Palette) -> &Palette {
    if trusted { &TRUSTED } else { selected }
}

#[cfg(test)]
mod tests {
    use super::*;
    use toren_settings::Theme;

    #[test]
    fn trusted_controls_ignore_theme_changes() {
        for theme in Theme::ALL {
            let selected = theme.palette();
            assert_eq!(decoration(true, selected), &TRUSTED);
            assert_eq!(decoration(false, selected), selected);
        }
        assert_eq!(TRUSTED.background, [0x10, 0x14, 0x1c]);
        assert_eq!(TRUSTED.accent, [0x56, 0xc8, 0xe8]);
    }
}
