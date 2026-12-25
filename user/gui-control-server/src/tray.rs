// SPDX-License-Identifier: MIT OR Apache-2.0

//! The tray: a desktop component of its own (ADR-0031 section 3).
//!
//! Pure layout and icon shapes. The compositor draws every tray icon itself;
//! programs cannot add icons. Until the status services exist (step 4 of the
//! ADR plan), each slot shows its icon in the dim "no status" colour, which is
//! also the truthful state: there is no network, sound or battery service yet.

use crate::rect::Rect;

/// Icon edge in pixels.
pub const ICON: u32 = 16;
/// Space between two icons, and between the last icon and the clock.
pub const GAP: u32 = 8;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Item {
    Security,
    Network,
    Sound,
    Battery,
}

/// Left to right, as in the ADR: security first, battery next to the clock.
pub const ITEMS: [Item; 4] = [Item::Security, Item::Network, Item::Sound, Item::Battery];

/// Padding inside the tray's own panel, left and right of the icons.
const PAD: u32 = 8;

/// Width of the tray's panel.
pub const fn width() -> u32 {
    2 * PAD + ITEMS.len() as u32 * ICON + (ITEMS.len() as u32 - 1) * GAP
}

/// Where item `index` of `ITEMS` sits in a tray panel whose top-left corner
/// is (`left`, `top`) and which is 24 pixels tall.
pub fn rect(index: usize, left: u32, top: u32) -> Option<Rect> {
    (index < ITEMS.len()).then(|| {
        Rect(
            left + PAD + index as u32 * (ICON + GAP),
            top + 4,
            ICON,
            ICON,
        )
    })
}

/// Reserve the same space beside every glyph for an unknown-status mark.
pub fn unavailable(Rect(x, y, w, h): Rect) -> Rect {
    Rect(x + w + 1, y + h - 5, 5, 7)
}

/// Drawn in place of the shield while the user has the system unlocked (ADR-0064 section 3).
pub const OPEN_LOCK: [&[u8; 16]; 16] = [
    b"................",
    b"........####....",
    b".......##..##...",
    b".......#....#...",
    b".......#....#...",
    b".......#........",
    b".......#........",
    b"..###########...",
    b"..###########...",
    b"..#####.#####...",
    b"..####...####...",
    b"..#####.#####...",
    b"..#####.#####...",
    b"..###########...",
    b"..###########...",
    b"................",
];

impl Item {
    /// 16x16 shape: `#` is drawn, anything else is the bar behind it.
    pub fn shape(self) -> &'static [&'static [u8; 16]; 16] {
        match self {
            Item::Security => &SHIELD,
            Item::Network => &WIFI,
            Item::Sound => &SPEAKER,
            Item::Battery => &BATTERY,
        }
    }
}

const SHIELD: [&[u8; 16]; 16] = [
    b"................",
    b".......##.......",
    b".....##..##.....",
    b"...##......##...",
    b"..#..........#..",
    b"..#..........#..",
    b"..#..........#..",
    b"..#..........#..",
    b"..#..........#..",
    b"...#........#...",
    b"...#........#...",
    b"....#......#....",
    b".....#....#.....",
    b"......#..#......",
    b".......##.......",
    b"................",
];

const WIFI: [&[u8; 16]; 16] = [
    b"................",
    b"................",
    b"................",
    b"....########....",
    b"..##........##..",
    b".#............#.",
    b"#....######....#",
    b"...##......##...",
    b"..#..........#..",
    b".....####.......",
    b"....#....#......",
    b"................",
    b".......##.......",
    b".......##.......",
    b"................",
    b"................",
];

const SPEAKER: [&[u8; 16]; 16] = [
    b"................",
    b"................",
    b"......#.........",
    b".....##.........",
    b"....#.#.....#...",
    b".#....#..#...#..",
    b".#....#...#...#.",
    b".#....#...#...#.",
    b".#....#...#...#.",
    b".###..#..#...#..",
    b"....#.#.....#...",
    b".....##.........",
    b"......#.........",
    b"................",
    b"................",
    b"................",
];

const BATTERY: [&[u8; 16]; 16] = [
    b"................",
    b"................",
    b"................",
    b"................",
    b"#############...",
    b"#...........#...",
    b"#...........###.",
    b"#...........#.#.",
    b"#...........#.#.",
    b"#...........###.",
    b"#...........#...",
    b"#############...",
    b"................",
    b"................",
    b"................",
    b"................",
];

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn icons_fit_inside_the_tray_without_overlap() {
        let rects: [Rect; 4] = core::array::from_fn(|index| rect(index, 100, 8).unwrap());
        assert_eq!(rects[0], Rect(108, 12, ICON, ICON));
        assert_eq!(rects[3].0 + ICON + 8, 100 + width());
        for pair in rects.windows(2) {
            assert!(pair[0].intersect(pair[1]).is_none());
        }
        assert_eq!(rect(4, 100, 8), None);
    }

    #[test]
    fn unavailable_marks_stay_outside_every_icon() {
        for i in 0..ITEMS.len() {
            let icon = rect(i, 0, 0).unwrap();
            let Rect(x, y, w, h) = unavailable(icon);
            assert!(x + w < width() && y + h < 24);
            for j in 0..ITEMS.len() {
                assert!(
                    rect(j, 0, 0)
                        .unwrap()
                        .intersect(unavailable(icon))
                        .is_none()
                );
            }
        }
    }

    #[test]
    fn every_icon_is_drawn_and_distinct() {
        for (index, item) in ITEMS.iter().enumerate() {
            let shape = item.shape();
            assert!(shape.iter().flat_map(|row| row.iter()).any(|&b| b == b'#'));
            for other in &ITEMS[index + 1..] {
                assert_ne!(shape, other.shape(), "{item:?} and {other:?}");
            }
            assert_ne!(shape, &OPEN_LOCK);
        }
    }
}
