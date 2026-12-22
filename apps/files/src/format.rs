// SPDX-License-Identifier: MIT OR Apache-2.0
//! How a file's name, size, type and time are shown and ordered.

use crate::ids;
use alloc::format;
use alloc::string::String;
use alloc::vec::Vec;
use core::cmp::Ordering;
use toren_gui::app::{EntryKind, HomeEntry, Text, visible};

/// A name to show. Invisible and reordering characters become visible.
pub fn name(name: &[u8]) -> String {
    visible(&String::from_utf8_lossy(name))
}

/// What follows the last dot, if it looks like a file type.
pub fn extension(name: &[u8]) -> Option<&str> {
    let dot = name.iter().rposition(|&b| b == b'.')?;
    let ext = core::str::from_utf8(&name[dot + 1..]).ok()?;
    let plain = (1..=8).contains(&ext.len()) && ext.bytes().all(|b| b.is_ascii_alphanumeric());
    (dot > 0 && plain).then_some(ext)
}

pub fn kind(entry: &HomeEntry) -> Text {
    match entry.kind {
        EntryKind::Folder => Text::id(ids::KIND_FOLDER),
        EntryKind::Link => Text::id(ids::KIND_LINK),
        EntryKind::File => match extension(&entry.name) {
            Some(ext) => Text::id(ids::KIND_TYPED).with("type", ext.to_ascii_uppercase()),
            None => Text::id(ids::KIND_FILE),
        },
    }
}

/// Whole units, rounded up, so that only an empty file has size 0.
pub fn size(bytes: u64) -> Text {
    const KIB: u64 = 1024;
    let (id, unit) = match bytes {
        0..KIB => (ids::SIZE_BYTES, 1),
        KIB..0xa0_0000 => (ids::SIZE_KB, KIB),
        0xa0_0000..0x2_8000_0000 => (ids::SIZE_MB, KIB * KIB),
        _ => (ids::SIZE_GB, KIB * KIB * KIB),
    };
    Text::id(id).with("n", bytes.div_ceil(unit) as i64)
}

/// `2026-12-22 19:45`: UTC, as the desktop's clock. Empty for no time.
pub fn time(ns: u64) -> String {
    if ns == 0 {
        return String::new();
    }
    let minutes = ns / 60_000_000_000;
    let (days, minute) = (minutes / 1440, minutes % 1440);
    // Days since 1970 to a date (Howard Hinnant's civil_from_days, for days
    // that are never negative).
    let z = days + 719_468;
    let era = z / 146_097;
    let day_of_era = z % 146_097;
    let year_of_era =
        (day_of_era - day_of_era / 1460 + day_of_era / 36_524 - day_of_era / 146_096) / 365;
    let day_of_year = day_of_era - (365 * year_of_era + year_of_era / 4 - year_of_era / 100);
    let shifted = (5 * day_of_year + 2) / 153;
    let day = day_of_year - (153 * shifted + 2) / 5 + 1;
    let month = if shifted < 10 {
        shifted + 3
    } else {
        shifted - 9
    };
    let year = year_of_era + era * 400 + u64::from(month <= 2);
    format!(
        "{year:04}-{month:02}-{day:02} {:02}:{:02}",
        minute / 60,
        minute % 60
    )
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Column {
    Name,
    Modified,
    Kind,
    Size,
}

/// Something in the trash can, as the list shows it.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Thrown {
    pub id: u64,
    /// The path it had below the home.
    pub from: Vec<u8>,
    /// Its name, and as the time when it was removed.
    pub entry: HomeEntry,
}

/// What the list can sort.
pub trait Sorted: Clone {
    fn entry(&self) -> &HomeEntry;
    /// What [`Column::Kind`] compares.
    fn kind_key(&self) -> String;
}

impl Sorted for HomeEntry {
    fn entry(&self) -> &HomeEntry {
        self
    }

    fn kind_key(&self) -> String {
        extension(&self.name)
            .unwrap_or_default()
            .to_ascii_lowercase()
    }
}

impl Sorted for Thrown {
    fn entry(&self) -> &HomeEntry {
        &self.entry
    }

    /// For the trash that column is the folder it was in.
    fn kind_key(&self) -> String {
        String::from_utf8_lossy(parent(&self.from)).to_lowercase()
    }
}

/// The folder a path is in.
pub fn parent(path: &[u8]) -> &[u8] {
    path.iter()
        .rposition(|&b| b == b'/')
        .map_or(&[], |cut| &path[..cut])
}

/// The last name of a path.
pub fn leaf(path: &[u8]) -> &[u8] {
    path.rsplit(|&b| b == b'/').next().unwrap_or_default()
}

/// Order the entries: folders always first, then by the column, then by name.
pub fn sort<T: Sorted>(items: &mut [T], column: Column, descending: bool) {
    // Each key once, not at every comparison.
    let mut keyed: Vec<_> = items
        .iter()
        .map(|item| {
            let entry = item.entry();
            let folded = String::from_utf8_lossy(&entry.name).to_lowercase();
            (
                entry.kind != EntryKind::Folder,
                folded,
                item.kind_key(),
                item.clone(),
            )
        })
        .collect();
    keyed.sort_by(|a, b| {
        let (x, y) = (a.3.entry(), b.3.entry());
        let order = match column {
            Column::Name => Ordering::Equal,
            Column::Modified => x.modified_ns.cmp(&y.modified_ns),
            Column::Kind => a.2.cmp(&b.2),
            Column::Size => x.size.cmp(&y.size),
        }
        .then_with(|| a.1.cmp(&b.1))
        .then_with(|| x.name.cmp(&y.name));
        a.0.cmp(&b.0)
            .then(if descending { order.reverse() } else { order })
    });
    for (item, key) in items.iter_mut().zip(keyed) {
        *item = key.3;
    }
}

/// `name`, or with a number before the type if it is taken: `a (2).txt`.
pub fn free_name(name: &[u8], entries: &[HomeEntry]) -> Vec<u8> {
    let taken = |name: &[u8]| entries.iter().any(|e| e.name == name);
    if !taken(name) {
        return name.to_vec();
    }
    let cut = name.len() - extension(name).map_or(0, |ext| ext.len() + 1);
    (2u32..)
        .map(|n| [&name[..cut], format!(" ({n})").as_bytes(), &name[cut..]].concat())
        .find(|name| !taken(name))
        .unwrap_or_default()
}
