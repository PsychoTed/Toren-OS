// SPDX-License-Identifier: MIT OR Apache-2.0
//! Dock layout and hit testing share one list. Pins name apps, never slots. Toren's own come first, and then the installed ones.
//!
//! Each window has an entry of its own as long as there is room. With more windows than that, those of the same program
//! share one (ADR-0074), so that every window can still be reached from here.
use crate::slots::{NoRoom, Slots};
use crate::{apps::APPS, installed::MOST, rect::Rect};
use toren_settings::{MAX_PINS, Pins};

pub const HEIGHT: u32 = 32;
const PAD: u32 = 4;
const ENTRY: u32 = 36;
/// An entry is not narrower than this: its icon is 20 wide.
const NARROW: u32 = 24;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Entry {
    /// An idle shortcut, by launch index in this image.
    App(usize),
    /// The same for an installed program, by its place in the list that the menu has.
    Installed(usize),
    /// Running instances stay individually addressable.
    Window(usize),
    /// Several windows of one program: the one in front.
    Group(usize),
}

impl Default for Entry {
    fn default() -> Self {
        Self::App(0)
    }
}

/// What the user wants to have there, also when it does not run.
#[derive(Clone, Copy)]
pub struct Pinned<'a> {
    pub own: Pins,
    /// Installed programs, by their places in the list that the menu has.
    pub installed: &'a [u16],
}

/// What the dock is made from.
#[derive(Clone, Copy)]
pub struct Windows<'a> {
    /// The app of each window, by launch index in this image.
    pub apps: &'a [Option<usize>],
    /// The icon of each window of an installed app.
    pub pictures: &'a [Option<u8>],
    /// The installed program of each window, by its place in the list that the menu has.
    pub installed: &'a [Option<u16>],
    /// Every slot, the window in front last.
    pub order: &'a [usize],
}

/// What changed in the dock.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Change {
    None,
    /// Which of the windows are minimized.
    Marks,
    /// An entry came, went or changed its place.
    Entries,
}

impl Windows<'_> {
    /// Whether two windows have the same icon, and so the same entry when there is no room for one each.
    pub fn alike(&self, one: usize, other: usize) -> bool {
        self.apps.get(one) == self.apps.get(other)
            && self.pictures.get(one) == self.pictures.get(other)
            && self.installed.get(one) == self.installed.get(other)
    }

    /// After a click on the entry of a group whose window `front` has the focus: the one that has been behind the
    /// longest, so that one click after another goes through them all.
    pub fn next(&self, front: usize, listed: impl Fn(usize) -> bool) -> usize {
        let mut order = self.order.iter().copied();
        order
            .find(|&slot| listed(slot) && self.alike(slot, front))
            .unwrap_or(front)
    }
}

#[derive(Default)]
pub struct Entries {
    list: Slots<Entry>,
    len: usize,
    stride: u32,
    /// For the next list, until it is compared with this one.
    new: Slots<Entry>,
    /// The windows that have no entry in it yet.
    left: Slots<bool>,
    /// Which windows were minimized.
    minimized: Slots<bool>,
}

impl Entries {
    /// Have room for this many windows.
    pub fn make_room(&mut self, windows: usize) -> Result<(), NoRoom> {
        self.list.make_room(windows + MAX_PINS + MOST)?;
        self.new.make_room(windows + MAX_PINS + MOST)?;
        self.minimized.make_room(windows)?;
        self.left.make_room(windows)
    }

    /// Follow the windows.
    pub fn update(
        &mut self,
        pins: Pinned<'_>,
        windows: Windows<'_>,
        listed: impl Fn(usize) -> bool,
        minimized: impl Fn(usize) -> bool,
        width: u32,
    ) -> Change {
        let mut marks = false;
        // There may be room here for more windows than there are places for.
        let count = windows.order.len();
        for (slot, was) in self.minimized.iter_mut().enumerate().take(count) {
            marks |= core::mem::replace(was, minimized(slot)) != *was;
        }
        let room = width.saturating_sub(2 * PAD);
        let most = (room / NARROW).max(1) as usize;
        let mut len = self.collect(pins, windows, &listed, false);
        if len > most {
            len = self.collect(pins, windows, &listed, true);
            // What runs comes before what only could, the last of which goes first. A window that does not fit even so is reached
            // with Alt+Tab.
            let idle = |entry: &Entry| matches!(entry, Entry::App(_) | Entry::Installed(_));
            while len > most
                && let Some(at) = self.new[..len].iter().rposition(idle)
            {
                self.new[at..len].rotate_left(1);
                len -= 1;
            }
            len = len.min(most);
        }
        let stride = ENTRY.min(room / len.max(1) as u32);
        let same = (len, stride) == (self.len, self.stride) && self.new[..len] == self.list[..len];
        core::mem::swap(&mut self.list, &mut self.new);
        (self.len, self.stride) = (len, stride);
        match (same, marks) {
            (false, _) => Change::Entries,
            (true, true) => Change::Marks,
            (true, false) => Change::None,
        }
    }

    pub fn minimized(&self, slot: usize) -> bool {
        self.minimized.get(slot) == Some(&true)
    }

    /// The new list, and how long it is.
    fn collect(
        &mut self,
        pins: Pinned<'_>,
        windows: Windows<'_>,
        listed: impl Fn(usize) -> bool,
        grouped: bool,
    ) -> usize {
        let left = &mut self.left;
        for (slot, left) in left.iter_mut().enumerate().take(windows.order.len()) {
            *left = listed(slot);
        }
        // The entry of the window in `slot`, and of those that share it.
        let take = |left: &mut Slots<bool>, slot: usize| {
            if !grouped {
                left[slot] = false;
                return Entry::Window(slot);
            }
            let mut like = 0;
            for other in 0..left.len() {
                if other == slot || left[other] && windows.alike(slot, other) {
                    (left[other], like) = (false, like + 1);
                }
            }
            if like == 1 {
                return Entry::Window(slot);
            }
            let mut order = windows.order.iter().rev().copied();
            let front = order.find(|&other| listed(other) && windows.alike(slot, other));
            Entry::Group(front.unwrap_or(slot))
        };
        let mut len = 0;
        let mut push = |entry| {
            if let Some(place) = self.new.get_mut(len) {
                *place = entry;
                len += 1;
            }
        };
        for id in pins.own.ids() {
            let Some(index) = APPS.iter().position(|a| a.id == id) else {
                continue;
            };
            let own = |&slot: &usize| left[slot] && windows.apps.get(slot) == Some(&Some(index));
            match (0..left.len()).find(own) {
                Some(slot) => push(take(left, slot)),
                None => push(Entry::App(index)),
            }
        }
        for &place in pins.installed {
            let own =
                |&slot: &usize| left[slot] && windows.installed.get(slot) == Some(&Some(place));
            match (0..left.len()).find(own) {
                Some(slot) => push(take(left, slot)),
                None => push(Entry::Installed(place.into())),
            }
        }
        for slot in 0..left.len() {
            if left[slot] {
                push(take(left, slot));
            }
        }
        len
    }

    pub fn iter(&self) -> impl Iterator<Item = Entry> + '_ {
        self.list[..self.len].iter().copied()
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
        self.list.get(index as usize).copied()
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

    /// The entries when `open` says which of `apps`' windows there are, slot 0 behind all others.
    fn entries(
        pins: Pins,
        apps: &[Option<usize>],
        open: impl Fn(usize) -> bool,
        width: u32,
    ) -> Entries {
        let mut entries = Entries::default();
        entries.make_room(apps.len()).unwrap();
        let order: Vec<_> = (0..apps.len()).collect();
        let windows = Windows {
            apps,
            pictures: &vec![None; apps.len()],
            installed: &vec![None; apps.len()],
            order: &order,
        };
        let pins = Pinned {
            own: pins,
            installed: &[],
        };
        let change = entries.update(pins, windows, &open, |_| false, width);
        assert_eq!(change, Change::Entries);
        let marks = entries.update(pins, windows, &open, |slot| slot == 2, width);
        assert_eq!(marks, Change::Marks);
        assert!(entries.minimized(2) && !entries.minimized(3));
        let change = entries.update(pins, windows, open, |slot| slot == 2, width);
        assert_eq!(change, Change::None);
        entries
    }

    #[test]
    fn pins_follow_ids_and_leave_duplicate_windows_clickable() {
        let index = 1;
        let pins = Pins::parse(&format!("{},terminal", APPS[index].id), false).unwrap();
        let mut apps = [None; 8];
        apps[4] = Some(index);
        apps[5] = Some(index);
        let some = entries(pins, &apps, |s| matches!(s, 2 | 4 | 5), 640);
        assert!(some.iter().eq([
            Entry::Window(4),
            Entry::App(0),
            Entry::Window(2),
            Entry::Window(5)
        ]));
        assert_eq!(some.width(), 4 * ENTRY + 2 * PAD);
        let idle = entries(pins, &apps, |_| false, 640);
        assert!(idle.iter().eq([Entry::App(index), Entry::App(0)]));
        let none = entries(Pins::EMPTY, &apps, |_| false, 640);
        assert_eq!(none.width(), ENTRY + 2 * PAD);
    }
    #[test]
    fn clicks_hit_centres_but_not_gaps_or_outside() {
        let entries = |pins, open: fn(usize) -> bool| entries(pins, &[None; 8], open, 640);
        let two = entries(Pins::DEFAULT, |s| s == 5);
        let rect = default_rect(640, 480, two.width());
        assert_eq!(rect, Rect(280, 444, 80, 32));
        assert_eq!(two.hit(rect, 280 + PAD), Some(Entry::App(0)));
        assert_eq!(two.hit(rect, 280 + PAD + ENTRY - 1), None);
        assert_eq!(two.hit(rect, 280 + PAD + ENTRY), Some(Entry::Window(5)));
        for x in [279, 280, 359, 360] {
            assert_eq!(two.hit(rect, x), None);
        }
        for (i, e) in two.iter().enumerate() {
            assert_eq!(two.hit(rect, rect.0 + two.centre(i)), Some(e));
        }
        assert_eq!(entries(Pins::EMPTY, |_| false).hit(rect, 300), None);
    }
    #[test]
    fn narrow_outputs_shrink_slots_without_losing_windows() {
        let entries = entries(Pins::DEFAULT, &[None; 8], |_| true, 280);
        assert!(entries.width() <= 280);
        assert_eq!(entries.iter().count(), 9);
        for (i, e) in entries.iter().enumerate() {
            assert_eq!(
                entries.hit(Rect(0, 0, entries.width(), HEIGHT), entries.centre(i)),
                Some(e)
            );
        }
    }

    #[test]
    fn many_windows_share_entries_by_program_and_all_can_be_reached() {
        // The terminal, windows of two apps in turn, and one of a third.
        let mut apps: Vec<_> = (0..500).map(|slot| Some(1 + slot % 2)).collect();
        (apps[0], apps[7]) = (Some(0), Some(3));
        let entries = entries(Pins::DEFAULT, &apps, |_| true, 1920);
        // The last of each is in front.
        let expected = [
            Entry::Window(0),
            Entry::Group(499),
            Entry::Group(498),
            Entry::Window(7),
        ];
        assert_eq!(entries.iter().collect::<Vec<_>>(), expected);
        assert_eq!(entries.width(), 4 * ENTRY + 2 * PAD);

        // One click after another brings each window of a group forward once.
        let mut order: Vec<_> = (0..apps.len()).collect();
        let mut seen = std::collections::BTreeSet::from([499]);
        for _ in 0..248 {
            let windows = Windows {
                apps: &apps,
                pictures: &[],
                installed: &[],
                order: &order,
            };
            let next = windows.next(*order.last().unwrap(), |_| true);
            assert!(seen.insert(next) && apps[next] == Some(2));
            order.retain(|&slot| slot != next);
            order.push(next);
        }
        assert_eq!(
            seen.len(),
            apps.iter().filter(|app| **app == Some(2)).count()
        );
    }

    #[test]
    fn installed_programs_have_a_place_and_give_way_to_windows() {
        let mut entries = Entries::default();
        entries.make_room(4).unwrap();
        let pins = Pinned {
            own: Pins::DEFAULT,
            installed: &[7, 3, 9],
        };
        let windows = Windows {
            apps: &[None; 4],
            pictures: &[None; 4],
            installed: &[None, Some(3), Some(3), Some(5)],
            order: &[0, 1, 2, 3],
        };
        let mut all = |width| {
            entries.update(pins, windows, |slot| slot != 0, |_| false, width);
            entries.iter().collect::<Vec<_>>()
        };
        let wide = [
            Entry::App(0),
            Entry::Installed(7),
            Entry::Window(1),
            Entry::Installed(9),
            Entry::Window(2),
            Entry::Window(3),
        ];
        assert_eq!(all(640), wide);
        let least = 2 * PAD + NARROW;
        let narrow = [Entry::App(0), Entry::Group(2), Entry::Window(3)];
        assert_eq!(all(least + 2 * NARROW), narrow);
        assert_eq!(all(least), narrow[1..2]);
    }

    #[test]
    fn an_entry_is_never_too_narrow_to_hit() {
        let apps: Vec<_> = (0..64).map(Some).collect();
        let entries = entries(Pins::EMPTY, &apps, |_| true, 640);
        assert!(entries.width() <= 640 && entries.stride >= NARROW);
        assert_eq!(entries.iter().count(), 26);
    }
}
