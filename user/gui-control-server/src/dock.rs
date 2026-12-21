// SPDX-License-Identifier: MIT OR Apache-2.0
//! Dock layout and hit testing share one list. Pins name apps, never slots.
use crate::{apps::APPS, rect::Rect};
use toren_settings::{MAX_PINS, Pins};

pub const SLOTS: usize = 8;
const CAPACITY: usize = SLOTS + MAX_PINS;
pub const HEIGHT: u32 = 32;
const PAD: u32 = 4;
const ENTRY: u32 = 36;
pub type Apps = [Option<usize>; SLOTS];

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Entry {
    /// An idle shortcut, by launch index in this image.
    App(usize),
    /// Running instances stay individually addressable.
    Window(usize),
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Entries {
    list: [Option<Entry>; CAPACITY],
    len: usize,
    stride: u32,
}

impl Entries {
    pub fn new(pins: Pins, apps: Apps, listed: impl Fn(usize) -> bool, width: u32) -> Self {
        let mut entries = Self {
            list: [None; CAPACITY],
            len: 0,
            stride: ENTRY,
        };
        let mut remaining: [bool; SLOTS] = core::array::from_fn(listed);
        for id in pins.ids() {
            let Some(index) = APPS.iter().position(|a| a.id == id) else {
                continue;
            };
            let entry =
                if let Some(slot) = (0..SLOTS).find(|&s| remaining[s] && apps[s] == Some(index)) {
                    remaining[slot] = false;
                    Entry::Window(slot)
                } else {
                    Entry::App(index)
                };
            entries.push(entry);
        }
        for (slot, open) in remaining.into_iter().enumerate() {
            if open {
                entries.push(Entry::Window(slot));
            }
        }
        entries.stride = ENTRY.min(width.saturating_sub(2 * PAD) / entries.len.max(1) as u32);
        entries
    }

    fn push(&mut self, entry: Entry) {
        self.list[self.len] = Some(entry);
        self.len += 1;
    }

    pub fn iter(&self) -> impl Iterator<Item = Entry> + '_ {
        self.list[..self.len].iter().flatten().copied()
    }

    pub fn width(&self) -> u32 {
        self.stride * self.len.max(1) as u32 + 2 * PAD
    }
    #[cfg(target_os = "none")]
    pub fn half_tile(&self) -> u32 {
        (self.stride / 2).saturating_sub(2)
    }
    pub fn centre(&self, index: usize) -> u32 {
        PAD + self.stride * index as u32 + self.stride / 2
    }
    pub fn hit(&self, rect: Rect, x: u32) -> Option<Entry> {
        let offset = x.checked_sub(rect.0)?.checked_sub(PAD)?;
        let index = offset.checked_div(self.stride)?;
        if index >= self.len as u32 || offset % self.stride == self.stride - 1 {
            return None;
        }
        self.list[index as usize]
    }
}

pub fn default_rect(width: u32, height: u32, dock_width: u32) -> Rect {
    Rect(
        width.saturating_sub(dock_width) / 2,
        height.saturating_sub(HEIGHT + 4),
        dock_width,
        HEIGHT,
    )
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn pins_follow_ids_and_leave_duplicate_windows_clickable() {
        let calc = APPS.iter().position(|a| a.id == "calculator").unwrap();
        let pins = Pins::parse(r#"["calculator","terminal"]"#, false).unwrap();
        let mut apps = [None; SLOTS];
        apps[4] = Some(calc);
        apps[5] = Some(calc);
        let entries = Entries::new(pins, apps, |s| matches!(s, 2 | 4 | 5), 640);
        assert!(entries.iter().eq([
            Entry::Window(4),
            Entry::App(0),
            Entry::Window(2),
            Entry::Window(5)
        ]));
        assert_eq!(entries.width(), 4 * ENTRY + 2 * PAD);
        let idle = Entries::new(pins, apps, |_| false, 640);
        assert!(idle.iter().eq([Entry::App(calc), Entry::App(0)]));
        assert_eq!(
            Entries::new(Pins::EMPTY, apps, |_| false, 640).width(),
            ENTRY + 2 * PAD
        );
    }
    #[test]
    fn clicks_hit_centres_but_not_gaps_or_outside() {
        let entries = Entries::new(Pins::DEFAULT, [None; SLOTS], |s| s == 5, 640);
        let rect = default_rect(640, 480, entries.width());
        assert_eq!(rect, Rect(280, 444, 80, 32));
        assert_eq!(entries.hit(rect, 280 + PAD), Some(Entry::App(0)));
        assert_eq!(entries.hit(rect, 280 + PAD + ENTRY - 1), None);
        assert_eq!(entries.hit(rect, 280 + PAD + ENTRY), Some(Entry::Window(5)));
        for x in [279, 280, 359, 360] {
            assert_eq!(entries.hit(rect, x), None);
        }
        for (i, e) in entries.iter().enumerate() {
            assert_eq!(entries.hit(rect, rect.0 + entries.centre(i)), Some(e));
        }
        assert_eq!(
            Entries::new(Pins::EMPTY, [None; SLOTS], |_| false, 640).hit(rect, 300),
            None
        );
    }
    #[test]
    fn narrow_outputs_shrink_slots_without_losing_windows() {
        let entries = Entries::new(Pins::DEFAULT, [None; SLOTS], |_| true, 280);
        assert!(entries.width() <= 280);
        assert_eq!(entries.iter().count(), SLOTS + 1);
        for (i, e) in entries.iter().enumerate() {
            assert_eq!(
                entries.hit(Rect(0, 0, entries.width(), HEIGHT), entries.centre(i)),
                Some(e)
            );
        }
    }
}
