// SPDX-License-Identifier: MIT OR Apache-2.0

//! The dock: pinned apps and running windows (ADR-0031 section 1).
//!
//! Pure: which entries the dock shows, how wide it is, and which entry a
//! click hits. The compositor draws it and turns a click into a launch or a
//! window toggle.

use crate::rect::Rect;

/// Width of one entry, including the 1-pixel gap after it.
pub const ENTRY: u32 = 72;
pub const SLOTS: usize = 8;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Entry {
    /// A pinned app (`index` in the launcher's app list) whose window, once
    /// running, lives in `slot`.
    App { index: usize, slot: usize },
    /// A running window that is not pinned.
    Window(usize),
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Entries {
    list: [Option<Entry>; SLOTS],
    len: usize,
}

impl Entries {
    /// `pinned` is the launcher's terminal (app 0, slot 0); other windows
    /// follow in slot order.
    pub fn new(pinned: bool, has_window: impl Fn(usize) -> bool) -> Self {
        let mut entries = Self::default();
        let first = if pinned {
            entries.push(Entry::App { index: 0, slot: 0 });
            1
        } else {
            0
        };
        for slot in first..SLOTS {
            if has_window(slot) {
                entries.push(Entry::Window(slot));
            }
        }
        entries
    }

    fn push(&mut self, entry: Entry) {
        if let Some(free) = self.list.get_mut(self.len) {
            *free = Some(entry);
            self.len += 1;
        }
    }

    pub fn iter(&self) -> impl Iterator<Item = Entry> + '_ {
        self.list[..self.len].iter().flatten().copied()
    }

    /// An empty dock keeps the size of one entry so it stays visible and
    /// can still be moved.
    pub fn width(&self) -> u32 {
        self.len.max(1) as u32 * ENTRY - 1
    }

    /// The entry under `x` in a dock drawn at `rect`.
    pub fn hit(&self, rect: Rect, x: u32) -> Option<Entry> {
        let offset = x.checked_sub(rect.0)?;
        if offset >= rect.2 || offset % ENTRY == ENTRY - 1 {
            return None;
        }
        self.list[..self.len]
            .get((offset / ENTRY) as usize)
            .copied()
            .flatten()
    }
}

/// The dock's default spot: centred near the bottom of the output.
pub fn default_rect(width: u32, height: u32, dock_width: u32) -> Rect {
    Rect(
        width.saturating_sub(dock_width) / 2,
        height.saturating_sub(8 + 24),
        dock_width,
        24,
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn pinned_terminal_comes_first_then_running_windows() {
        let entries = Entries::new(true, |slot| slot == 0 || slot == 3);
        let list: [Entry; 2] = [Entry::App { index: 0, slot: 0 }, Entry::Window(3)];
        assert!(entries.iter().eq(list));
        assert_eq!(entries.width(), 2 * ENTRY - 1);
        // Without a launcher, every window gets an entry, slot 0 too.
        let entries = Entries::new(false, |slot| slot < 2);
        assert!(entries.iter().eq([Entry::Window(0), Entry::Window(1)]));
        // An empty dock keeps one entry's width.
        assert_eq!(Entries::new(false, |_| false).width(), ENTRY - 1);
    }

    #[test]
    fn clicks_hit_entries_but_not_gaps_or_outside() {
        let entries = Entries::new(true, |slot| slot == 5);
        let rect = default_rect(640, 480, entries.width());
        assert_eq!(rect, Rect(248, 448, 143, 24));
        assert_eq!(
            entries.hit(rect, 248),
            Some(Entry::App { index: 0, slot: 0 })
        );
        assert_eq!(entries.hit(rect, 248 + ENTRY - 1), None);
        assert_eq!(entries.hit(rect, 248 + ENTRY), Some(Entry::Window(5)));
        assert_eq!(entries.hit(rect, 247), None);
        assert_eq!(entries.hit(rect, 248 + 2 * ENTRY), None);
        assert_eq!(Entries::new(false, |_| false).hit(rect, 250), None);
    }
}
