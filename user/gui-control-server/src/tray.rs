// SPDX-License-Identifier: MIT OR Apache-2.0

//! The tray in the top bar (ADR-0031 section 3).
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

/// Width of the whole tray, trailing gap before the clock included.
pub const fn width() -> u32 {
    ITEMS.len() as u32 * (ICON + GAP)
}

/// Where item `index` of `ITEMS` sits when the tray ends at `right` (the
/// clock's left edge) on a bar row starting at `top`.
pub fn rect(index: usize, right: u32, top: u32) -> Option<Rect> {
    let left = right
        .checked_sub(width())?
        .checked_add(index as u32 * (ICON + GAP))?;
    (index < ITEMS.len()).then_some(Rect(left, top, ICON, ICON))
}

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
    b"..#....##....#..",
    b"..#....##....#..",
    b"...#...##...#...",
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
    b".....##.....#...",
    b"....#.#......#..",
    b".###..#..#....#.",
    b".#....#...#...#.",
    b".#....#...#...#.",
    b".#....#...#...#.",
    b".#....#...#...#.",
    b".###..#..#....#.",
    b"....#.#......#..",
    b".....##.....#...",
    b"......#.........",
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
    fn icons_sit_left_of_the_clock_without_overlap() {
        let right = 640 - 96;
        let rects: [Rect; 4] = core::array::from_fn(|index| rect(index, right, 4).unwrap());
        assert_eq!(rects[0], Rect(right - width(), 4, ICON, ICON));
        assert_eq!(rects[3].0 + ICON + GAP, right);
        for pair in rects.windows(2) {
            assert!(pair[0].intersect(pair[1]).is_none());
        }
        assert_eq!(rect(4, right, 4), None);
        // A bar narrower than the tray drops it instead of wrapping.
        assert_eq!(rect(0, width() - 1, 4), None);
    }

    #[test]
    fn every_icon_is_drawn_and_distinct() {
        for (index, item) in ITEMS.iter().enumerate() {
            let shape = item.shape();
            assert!(shape.iter().flat_map(|row| row.iter()).any(|&b| b == b'#'));
            for other in &ITEMS[index + 1..] {
                assert_ne!(shape, other.shape(), "{item:?} and {other:?}");
            }
        }
    }
}
