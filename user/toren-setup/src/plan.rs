// SPDX-License-Identifier: MIT OR Apache-2.0
//! What a disk will look like, while the person still chooses. Nothing here reaches a disk: at the end the
//! [`Plan`] gives the changes for an [`crate::Order`].

use crate::{Change, Disk, Format, Part, Range, Room, Use};
use alloc::string::String;
use alloc::vec::Vec;

pub const MIB: u64 = 1 << 20;
pub const GIB: u64 = 1 << 30;
/// The least that Toren can have: the start partition, two copies of the system and 1 GiB for files.
pub const TOREN_MIN: u64 = 1600 * MIB;
/// The smallest partition that is offered.
pub const DATA_MIN: u64 = 64 * MIB;

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Fate {
    Kept,
    /// It gets a new file system, and everything in it goes.
    Formatted(Format),
    Created(Format),
    /// Toren, with its start partition and the two copies of the system.
    Toren,
}

/// A partition that will be there, or free space.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct Item {
    pub area: Range,
    /// `None`: free.
    pub part: Option<(Part, Fate)>,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Refused {
    /// The disk's partitions cannot be changed one by one.
    Table,
    /// There is no such partition or space, or it is not of a kind that can be changed so.
    Item,
    Small,
    /// More changes than fit in one order.
    Many,
    /// Toren runs from it.
    Runs,
}

/// The changes to one disk.
#[derive(Clone, Debug)]
pub struct Plan {
    pub disk: Disk,
    emptied: bool,
    repaired: bool,
    deleted: Vec<u32>,
    formatted: Vec<(u32, Format, String)>,
    created: Vec<(Range, Format, String)>,
    toren: Option<Range>,
    /// The most changes in the order.
    most: usize,
}

impl Plan {
    pub fn new(disk: Disk) -> Self {
        Self {
            disk,
            emptied: false,
            repaired: false,
            deleted: Vec::new(),
            formatted: Vec::new(),
            created: Vec::new(),
            toren: None,
            most: crate::CHANGES_MAX,
        }
    }

    /// For the disk manager, where the person allows each change on a line of its own.
    pub fn asked(disk: Disk) -> Self {
        Self {
            most: crate::ASKED_MAX,
            ..Self::new(disk)
        }
    }

    /// Single partitions can be changed.
    pub fn editable(&self) -> bool {
        self.emptied || self.disk.editable && self.disk.listed()
    }

    /// Toren runs from this disk, so it cannot be emptied.
    pub fn runs(&self) -> bool {
        self.disk.parts.iter().any(|part| part.runs)
    }

    /// Back to what is there.
    pub fn undo_all(&mut self) {
        let (disk, most) = (core::mem::take(&mut self.disk), self.most);
        *self = Self {
            most,
            ..Self::new(disk)
        };
    }

    /// Everything on the disk goes.
    pub fn empty(&mut self) -> Result<(), Refused> {
        if self.runs() {
            return Err(Refused::Runs);
        }
        self.undo_all();
        self.emptied = true;
        Ok(())
    }

    /// The table's copies differ, or one of them is damaged. That can be made whole, if a change that was cut off did it.
    pub fn damaged(&self) -> bool {
        self.disk.room == Room::Damaged
    }

    /// Only the table is made whole.
    pub fn repair(&mut self) -> Result<(), Refused> {
        if !self.damaged() {
            return Err(Refused::Item);
        }
        self.undo_all();
        self.repaired = true;
        Ok(())
    }

    pub fn repaired(&self) -> bool {
        self.repaired
    }

    /// Something of what is on the disk goes.
    pub fn erases(&self) -> bool {
        self.emptied && self.disk.partitions > 0
            || !self.deleted.is_empty()
            || !self.formatted.is_empty()
    }

    pub fn changed(&self) -> bool {
        self.emptied || self.repaired || self.toren.is_some() || self.changes().next().is_some()
    }

    pub fn emptied(&self) -> bool {
        self.emptied
    }

    pub fn toren(&self) -> Option<Range> {
        self.toren
    }

    /// The partitions of the disk that go, all of them if it is emptied.
    pub fn removed(&self) -> impl Iterator<Item = &Part> {
        let parts = self.disk.parts.iter();
        parts.filter(|part| self.emptied || self.deleted.contains(&part.number))
    }

    fn changes(&self) -> impl Iterator<Item = Change> + '_ {
        let deleted = self.deleted.iter().map(|number| Change::Delete(*number));
        let formatted = self.formatted.iter().map(|(number, format, name)| {
            let (number, format, name) = (*number, *format, name.clone());
            Change::Format {
                number,
                format,
                name,
            }
        });
        let created = self.created.iter().map(|(area, format, name)| {
            let (area, format, name) = (*area, *format, name.clone());
            Change::New { area, format, name }
        });
        deleted.chain(formatted).chain(created)
    }

    /// For the order: first what takes away, then what makes.
    pub fn order(&self) -> Vec<Change> {
        let empty = self.emptied.then_some(Change::Empty);
        let repair = self.repaired.then_some(Change::Repair);
        empty
            .into_iter()
            .chain(repair)
            .chain(self.changes())
            .collect()
    }

    fn per_mib(&self) -> u64 {
        MIB / u64::from(self.disk.sector_size.max(512))
    }

    /// What is on the disk afterwards, in the disk's order. Free space of less than [`DATA_MIN`] is left out.
    pub fn items(&self) -> Vec<Item> {
        let mut items = Vec::new();
        if !self.emptied {
            for part in &self.disk.parts {
                if self.deleted.contains(&part.number) {
                    continue;
                }
                let new = self.formatted.iter().find(|(n, ..)| *n == part.number);
                let part = match new {
                    None => (part.clone(), Fate::Kept),
                    Some((_, format, name)) => {
                        let mut part = part.clone();
                        (part.system, part.name) = (String::new(), name.clone());
                        (part, Fate::Formatted(*format))
                    }
                };
                items.push(Item {
                    area: part.0.area,
                    part: Some(part),
                });
            }
        }
        let new = |area, name: &str, usage, fate| {
            let part = Part {
                area,
                usage,
                name: name.into(),
                ..Part::default()
            };
            Item {
                area,
                part: Some((part, fate)),
            }
        };
        for (area, format, name) in &self.created {
            let usage = match format {
                Format::Linux => Use::Linux,
                Format::Swap => Use::Swap,
                _ => Use::Data,
            };
            items.push(new(*area, name, usage, Fate::Created(*format)));
        }
        // "Toren" is its name in every language.
        items.extend((self.toren).map(|area| new(area, "Toren", Use::Toren, Fate::Toren)));
        let taken: Vec<Range> = items.iter().map(|item| item.area).collect();
        let free = self.free_beside(&taken).into_iter();
        items.extend(
            free.filter(|area| self.disk.bytes(*area) >= DATA_MIN)
                .map(|area| Item { area, part: None }),
        );
        items.sort_by_key(|item| item.area.0);
        items
    }

    /// What is free when `taken` is there, whole MiB.
    fn free_beside(&self, taken: &[Range]) -> Vec<Range> {
        // What the disk has free, and what becomes so.
        let mut free = if self.emptied {
            Vec::from([self.disk.whole])
        } else {
            let mut free = self.disk.free.clone();
            free.extend(self.removed().map(|part| part.area));
            free.sort_unstable();
            free
        };
        let mib = self.per_mib();
        // Two with less than a MiB between them have only what is lost to the alignment there.
        free.dedup_by(|next, before| {
            let near = next.0 <= before.1.saturating_add(mib)
                && !taken.iter().any(|t| before.1 < t.0 && t.0 < next.0);
            if near {
                before.1 = before.1.max(next.1);
            }
            near
        });
        let mut left = Vec::new();
        for (first, last) in free {
            let mut from = first;
            let mut inside: Vec<Range> = (taken.iter().copied())
                .filter(|t| t.0 <= last && t.1 >= first)
                .collect();
            inside.sort_unstable();
            for t in inside {
                if t.0 > from {
                    left.push((from, t.0 - 1));
                }
                from = from.max(t.1 + 1);
            }
            if from <= last {
                left.push((from, last));
            }
        }
        left.into_iter()
            .filter_map(|(first, last)| {
                let (from, end) = (first.div_ceil(mib) * mib, (last + 1) / mib * mib);
                (from < end).then(|| (from, end - 1))
            })
            .collect()
    }

    /// The largest free space, now.
    pub fn largest(&self) -> Option<Range> {
        let free = self.items().into_iter().filter(|item| item.part.is_none());
        // Of two as large, the first.
        free.map(|item| item.area).fold(None, |best, area| {
            let larger = best.is_none_or(|(first, last): Range| area.1 - area.0 > last - first);
            if larger { Some(area) } else { best }
        })
    }

    /// The part of `space` with this many bytes, from its start. `None`: all of it.
    fn cut(&self, space: Range, bytes: Option<u64>, min: u64) -> Result<Range, Refused> {
        let area = match bytes {
            None => space,
            Some(bytes) => {
                let sectors = (bytes / MIB)
                    .checked_mul(self.per_mib())
                    .filter(|&n| n > 0)
                    .ok_or(Refused::Small)?;
                (space.0, (space.0 + sectors - 1).min(space.1))
            }
        };
        if self.disk.bytes(area) < min {
            return Err(Refused::Small);
        }
        Ok(area)
    }

    fn is_free(&self, space: Range) -> bool {
        let mut items = self.items().into_iter();
        items.any(|item| item.part.is_none() && item.area == space)
    }

    /// A swap partition can be made: the disk has none, and none is planned.
    pub fn may_swap(&self) -> bool {
        self.disk.swap > 0 && !self.created.iter().any(|new| new.1 == Format::Swap)
    }

    fn may_change(&self) -> Result<(), Refused> {
        if !self.editable() {
            Err(Refused::Table)
        } else if self.changes().count() + usize::from(self.emptied) >= self.most {
            Err(Refused::Many)
        } else {
            Ok(())
        }
    }

    /// A new partition in the free `space`, at its start. `bytes`: `None` for all of it.
    pub fn create(
        &mut self,
        space: Range,
        bytes: Option<u64>,
        format: Format,
        name: &str,
    ) -> Result<Range, Refused> {
        self.may_change()?;
        if !self.is_free(space) || format == Format::Swap && !self.may_swap() {
            return Err(Refused::Item);
        }
        let area = self.cut(space, bytes, DATA_MIN)?;
        self.created.push((area, format, name.into()));
        Ok(area)
    }

    /// Toren in the free `space`, at its start. Where it was before in the plan is free again.
    pub fn place(&mut self, space: Range, bytes: Option<u64>) -> Result<(), Refused> {
        if !self.editable() {
            return Err(Refused::Table);
        }
        let before = self.toren.take();
        let area = if self.is_free(space) {
            self.cut(space, bytes, TOREN_MIN)
        } else {
            Err(Refused::Item)
        };
        self.toren = area.ok().or(before);
        area.map(|_| ())
    }

    /// Takes a partition away, or what was planned: a new partition, or Toren.
    pub fn delete(&mut self, area: Range) -> Result<(), Refused> {
        if self.toren == Some(area) {
            self.toren = None;
            return Ok(());
        }
        if let Some(at) = self.created.iter().position(|new| new.0 == area) {
            self.created.remove(at);
            return Ok(());
        }
        self.may_change()?;
        let number = self.number(area)?;
        self.formatted.retain(|(n, ..)| *n != number);
        self.deleted.push(number);
        Ok(())
    }

    /// A new file system in a partition for ordinary files.
    pub fn format(&mut self, area: Range, format: Format, name: &str) -> Result<(), Refused> {
        if format == Format::Swap {
            return Err(Refused::Item);
        }
        if let Some(new) = self.created.iter_mut().find(|new| new.0 == area) {
            (new.1, new.2) = (format, name.into());
            return Ok(());
        }
        self.may_change()?;
        let number = self.number(area)?;
        let is_data = |part: &Part| part.number == number && part.usage == Use::Data;
        // What is left for another system to format has to be made anew for it.
        if !self.disk.parts.iter().any(is_data) || matches!(format, Format::Windows | Format::Linux)
        {
            return Err(Refused::Item);
        }
        self.formatted.retain(|(n, ..)| *n != number);
        self.formatted.push((number, format, name.into()));
        Ok(())
    }

    /// Of a partition that is on the disk and stays there.
    fn number(&self, area: Range) -> Result<u32, Refused> {
        let mut parts = self.disk.parts.iter().filter(|part| part.area == area);
        let there = parts.next().filter(|_| !self.emptied);
        if there.is_some_and(|part| part.runs) {
            return Err(Refused::Runs);
        }
        there
            .map(|part| part.number)
            .filter(|number| !self.deleted.contains(number))
            .ok_or(Refused::Item)
    }
}
