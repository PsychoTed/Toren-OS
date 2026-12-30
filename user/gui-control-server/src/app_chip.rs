// SPDX-License-Identifier: MIT OR Apache-2.0

//! The app that has the focus, beside the start button: a padlock and the
//! app's name, which open its Permissions page (ADR-0070 point 5).
//!
//! The compositor draws it outside every window, so no app can hide it, move
//! it or draw another name in it. Pure layout; `desktop` draws it.

use crate::rect::Rect;

/// The padlock's square, with the air around it that the outline has.
pub const ICON: u32 = 24;
/// Space before the padlock, and between it and the name.
const SLIM: u32 = 2;
/// Space after the name.
const PAD: u32 = 8;
/// Space between the start button and this.
const GAP: u32 = 8;
/// At most this wide is a letter, at any scale (as in the usage panel).
const LETTER: u32 = 8;
/// The longest name, in letters. That of an installed app is a stranger's and can be longer.
pub const LETTERS: usize = 32;

/// Its place: right of the start `button`, or left of it where the right has
/// no room. None where neither has: the Apps menu lists the same pages.
pub fn place(button: Rect, screen: u32, name: &str) -> Option<Rect> {
    let Rect(x, y, width, height) = button;
    let wide = 2 * SLIM + ICON + PAD + name.chars().count() as u32 * LETTER;
    let right = x + width + GAP;
    let left = if right + wide <= screen {
        right
    } else {
        x.checked_sub(GAP + wide)?
    };
    Some(Rect(left, y, wide, height))
}

/// The name of an app as it is here.
pub fn short(name: &str) -> &str {
    let end = name.char_indices().nth(LETTERS);
    end.map_or(name, |(end, _)| name[..end].trim_end())
}

/// The padlock in a place from [`place`].
pub fn icon(Rect(x, y, _, height): Rect) -> Rect {
    Rect(x + SLIM, y + height.saturating_sub(ICON) / 2, ICON, ICON)
}

/// The name in a place from [`place`].
pub fn name(Rect(x, y, width, height): Rect) -> Rect {
    let start = 2 * SLIM + ICON;
    let top = height.saturating_sub(16) / 2;
    Rect(x + start, y + top, width.saturating_sub(start + PAD), 16)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn it_lies_beside_the_start_button_wherever_that_is() {
        let docked = Rect(8, 8, 40, 24);
        let chip = place(docked, 800, "Files").unwrap();
        assert_eq!(chip, Rect(56, 8, 76, 24));
        for inner in [icon(chip), name(chip)] {
            assert_eq!(chip.intersect(inner), Some(inner));
        }
        assert_eq!(name(chip).2, 5 * LETTER);
        assert_eq!(icon(chip).intersect(name(chip)), None);

        // The user dragged the button to the right edge.
        let moved = Rect(752, 300, 40, 24);
        let chip = place(moved, 800, "Files").unwrap();
        assert_eq!((chip.0 + chip.2 + GAP, chip.1), (moved.0, moved.1));
        // No room on either side.
        assert_eq!(place(Rect(20, 8, 40, 24), 100, "Files"), None);
    }

    #[test]
    fn every_app_has_room_on_the_smallest_screen() {
        assert_eq!(short("Räknare"), "Räknare");
        let long = "å".repeat(40);
        assert_eq!(short(&long).chars().count(), LETTERS);
        assert_eq!(
            short(&format!("{} b", "a".repeat(LETTERS - 1))).len(),
            LETTERS - 1
        );
        assert!(place(Rect(8, 8, 40, 24), 640, short(&long)).is_some());
        for app in crate::apps::APPS {
            let label = crate::i18n::text(app.label);
            assert!(place(Rect(8, 8, 40, 24), 640, label).is_some(), "{label}");
        }
    }
}
