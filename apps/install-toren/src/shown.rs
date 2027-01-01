// SPDX-License-Identifier: MIT OR Apache-2.0
//! How disks, sizes and partitions are written and drawn.

use crate::ids;
use alloc::format;
use alloc::string::String;
use alloc::vec::Vec;
use toren_gui::app::{Canvas, Fit, Paint, Role, Text, canvas};
use toren_setup::plan::{Fate, GIB, Item, MIB};
use toren_setup::{Disk, Format, Part, Use};

/// Which language's comma.
pub fn size(bytes: u64, language: &str) -> String {
    const TIB: u64 = GIB << 10;
    let (unit, name) = match bytes {
        TIB.. => (TIB, "TiB"),
        GIB.. => (GIB, "GiB"),
        _ => (MIB, "MiB"),
    };
    let tenths = (u128::from(bytes) * 10 / u128::from(unit)) as u64;
    let (whole, tenth) = (tenths / 10, tenths % 10);
    let comma = if language == "en" { '.' } else { ',' };
    match (whole, tenth) {
        (0..100, 1..) if unit > MIB => format!("{whole}{comma}{tenth} {name}"),
        _ => format!("{whole} {name}"),
    }
}

/// What the person knows it as: its name, or else what it is for.
pub fn name(part: &Part) -> Text {
    if !part.name.is_empty() {
        return Text::data(part.name.as_str());
    }
    Text::id(match part.usage {
        Use::Start => ids::USE_START,
        Use::Reserved => ids::USE_RESERVED,
        Use::Data => ids::USE_DATA,
        Use::Linux => ids::USE_LINUX,
        Use::Toren => ids::USE_TOREN,
        Use::System => ids::USE_SYSTEM,
        Use::Swap => ids::USE_SWAP,
        Use::Recovery => ids::USE_RECOVERY,
        Use::Other => ids::USE_OTHER,
    })
}

/// The file system that will be in it.
pub fn system(part: &Part, fate: Fate) -> Text {
    match fate {
        Fate::Kept => Text::data(part.system.as_str()),
        Fate::Toren => Text::data("TFS"), // i18n: data (its name)
        Fate::Created(format) | Fate::Formatted(format) => format_name(format),
    }
}

pub fn format_name(format: Format) -> Text {
    match format {
        Format::ExFat => Text::data("exFAT"), // i18n: data (its name)
        Format::Fat32 => Text::data("FAT32"), // i18n: data (its name)
        Format::Windows => Text::id(ids::FOR_WINDOWS),
        Format::Linux => Text::id(ids::FOR_LINUX),
        Format::Swap => Text::id(ids::FOR_SWAP),
    }
}

pub fn fate(fate: Fate) -> (Text, Role) {
    let (id, role) = match fate {
        Fate::Kept => (ids::KEPT, Role::TextDim),
        Fate::Formatted(_) => (ids::FORMATTED, Role::Error),
        Fate::Created(_) => (ids::CREATED, Role::Ok),
        Fate::Toren => (ids::CREATED, Role::Accent),
    };
    (Text::id(id), role)
}

/// The volume names on the disk, as many as fit in a line.
pub fn volumes(disk: &Disk) -> String {
    let named = disk.parts.iter().filter(|part| !part.name.is_empty());
    // What only the system's own partitions are called says nothing to the person.
    let own = named.filter(|part| matches!(part.usage, Use::Data | Use::Linux | Use::Toren));
    let names: Vec<&str> = own.map(|part| part.name.as_str()).collect();
    names.join(", ")
}

/// Drawn wide, and stretched to the room it gets.
const WIDTH: f32 = 800.0;
const HEIGHT: f32 = 26.0;

fn paint(item: &Item) -> Paint {
    match &item.part {
        None => Paint::role(Role::TextDim).alpha(40),
        Some((_, Fate::Toren)) => Role::Accent.into(),
        Some((_, Fate::Created(_))) => Role::Ok.into(),
        Some((_, Fate::Formatted(_))) => Role::Error.into(),
        Some((_, Fate::Kept)) => Paint::role(Role::Text).alpha(150),
    }
}

/// The disk from its start to its end, each part as wide as it is large. The smallest can still be seen. `chosen` has a line below.
pub fn bar<M>(disk: &Disk, items: &[Item], chosen: Option<usize>, said: Text) -> Canvas<M> {
    const LEAST: f32 = 7.0;
    const GAP: f32 = 2.0;
    let mut bar = canvas(WIDTH, HEIGHT).fit(Fit::Stretch).name(said);
    let all: u64 = items.iter().map(|item| disk.bytes(item.area)).sum();
    let count = items.len() as f32;
    let room = WIDTH - count * (LEAST + GAP);
    let mut x = 0.0;
    for (at, item) in items.iter().enumerate() {
        let part = disk.bytes(item.area) as f32 / all.max(1) as f32;
        let width = LEAST + room.max(0.0) * part;
        bar = bar.fill_rect(x, 0.0, width, HEIGHT - 5.0, paint(item));
        if chosen == Some(at) {
            bar = bar.fill_rect(x, HEIGHT - 3.0, width, 3.0, Role::TextBright);
        }
        x += width + GAP;
    }
    bar
}
