// SPDX-License-Identifier: MIT OR Apache-2.0
//! What `install` can do with single partitions (docs/INSTALLER.md, "Partitions"): the words that are typed
//! after `install` and the disk's number.

use fat_format::Kind;

/// What a partition is for.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Contents<'a> {
    /// A new file system with this name.
    New(Kind, &'a str),
    /// Nothing: Windows makes NTFS in it.
    Windows,
    /// Nothing: Linux makes its own file system in it.
    Linux,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Change<'a> {
    /// A partition of so many MiB (`None`: all of the largest free space).
    New(Option<u64>, Contents<'a>),
    Format(u32, Kind, &'a str),
    Delete(u32),
    /// A new, empty partition table.
    Empty,
    /// Make a table whole that a cut-off change left.
    Repair,
    /// The words are not understood, or only `partitions` was typed.
    Help,
}

pub const HELP: &str = "\
Partitions, before Toren is installed. Each shows what will happen and asks for the code first:
    install new 100 exfat Games     a partition of 100 GiB, with the name Games
    install new 500m fat32          one of 500 MiB, without a name
    install new all exfat           one that takes the largest free space
    install new 200 windows         an empty one, for Windows to format (NTFS)
    install new 200 linux           an empty one, for Linux to format
    install format 3 exfat Games    a new, empty file system in partition 3
    install delete 3                partition 3 and everything in it goes
    install empty                   everything on the disk goes
    install repair                  after a power cut while partitions were changed
With several disks the disk's number is first: install 2 new 100 exfat Games
";

/// `None`: not about partitions (nothing, or the code).
pub fn parse(typed: &str) -> Option<Change<'_>> {
    let (word, rest) = split(typed);
    Some(match word {
        "partitions" => Change::Help,
        "new" => new(rest).unwrap_or(Change::Help),
        "format" => format(rest).unwrap_or(Change::Help),
        "delete" => number(rest).map_or(Change::Help, Change::Delete),
        "empty" if rest.is_empty() => Change::Empty,
        "repair" if rest.is_empty() => Change::Repair,
        "empty" | "repair" => Change::Help,
        _ => return None,
    })
}

fn split(text: &str) -> (&str, &str) {
    let (word, rest) = text.split_once(' ').unwrap_or((text, ""));
    (word, rest.trim())
}

fn number(text: &str) -> Option<u32> {
    text.parse().ok().filter(|&n| n > 0)
}

fn new(text: &str) -> Option<Change<'_>> {
    let (size, rest) = split(text);
    let mib = if size == "all" {
        None
    } else if let Some(mib) = size.strip_suffix(['m', 'M']) {
        Some(mib.parse().ok()?)
    } else {
        let gib = size.strip_suffix(['g', 'G']).unwrap_or(size);
        Some(gib.parse::<u64>().ok()?.checked_mul(1024)?)
    };
    if mib == Some(0) {
        return None;
    }
    let contents = match split(rest) {
        ("windows", "") => Contents::Windows,
        ("linux", "") => Contents::Linux,
        (kind, name) => Contents::New(self::kind(kind)?, name),
    };
    Some(Change::New(mib, contents))
}

fn format(text: &str) -> Option<Change<'_>> {
    let (partition, rest) = split(text);
    let (kind, name) = split(rest);
    Some(Change::Format(number(partition)?, self::kind(kind)?, name))
}

fn kind(word: &str) -> Option<Kind> {
    match word {
        "fat32" => Some(Kind::Fat32),
        "exfat" => Some(Kind::ExFat),
        _ => None,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn commands() {
        let games = Contents::New(Kind::ExFat, "My games");
        for (typed, change) in [
            ("new 100 exfat My games", Change::New(Some(102_400), games)),
            ("new 100g exfat My games", Change::New(Some(102_400), games)),
            (
                "new 500m fat32",
                Change::New(Some(500), Contents::New(Kind::Fat32, "")),
            ),
            ("new all windows", Change::New(None, Contents::Windows)),
            ("new 1 linux", Change::New(Some(1024), Contents::Linux)),
            ("format 3 exfat A", Change::Format(3, Kind::ExFat, "A")),
            ("delete 12", Change::Delete(12)),
            ("empty", Change::Empty),
            ("repair", Change::Repair),
            ("partitions", Change::Help),
        ] {
            assert_eq!(parse(typed), Some(change), "{typed}");
        }
        for typed in [
            "new",
            "new 0 exfat",
            "new 5",
            "new -1 exfat",
            "new 5 ntfs",
            "new 99999999999999999999 exfat",
            "new 18446744073709551615 exfat",
            "new 5 windows C",
            "format exfat",
            "format 0 exfat",
            "delete",
            "delete 0",
            "delete x",
            "delete 1 2",
            "empty 2",
            "repair now",
        ] {
            assert_eq!(parse(typed), Some(Change::Help), "{typed}");
        }
        // The code has four characters, and no command has.
        for typed in ["", "A2B4", "NEWS", "a2 b4"] {
            assert_eq!(parse(typed), None, "{typed}");
        }
    }
}
