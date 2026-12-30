// SPDX-License-Identifier: MIT OR Apache-2.0
//! The start menu that chooses between the two system slots of an installed disk (ADR-0058,
//! step 2; docs/INSTALLER.md "Two system slots"). Shared with `#[path]` by the partition server,
//! which changes the choice when a new version has worked, by the installer, and by the selector
//! for Secure Boot (`boot/selector`), which reads only the first line.
//!
//! The EFI system partition (the "selector") holds only Limine, this menu as its `limine.conf`,
//! and `toren/boot.conf`. The menu is a file of exactly one 512-byte sector, which a disk writes
//! whole or not at all. Its first line says which slot is the usual one and what the other one
//! holds; the rest is what Limine reads.
//!
//! The FAT is never written after the image was made, so the two files stay where they are, and a
//! *locator* in the FAT's reserved area says where that is (`tools/esp_sparse.py` writes it).
//! That way nobody needs a FAT reader to find them. No allocation, no `unsafe`.

/// Bytes of the menu file, and of `boot.conf`.
pub const SECTOR: usize = 512;

/// Where the locator is, in bytes from the start of the selector: a reserved sector that FAT32
/// does not use (it uses 0, 1, 6 and 7 of the 32).
pub const LOCATOR_AT: u64 = 16 * SECTOR as u64;
/// Locator: this, then `u32` sector of the menu and `u32` sector of `toren/boot.conf`
/// (512-byte sectors from the start of the selector, little-endian).
pub const LOCATOR: &[u8; 16] = b"TOREN-SELECTOR-1";
/// The reserved sectors: neither file can be there.
const RESERVED: u32 = 32;

/// The start of what the installer writes over the selector's first sector while the rest of the
/// system partitions are being written (`installer/src/settings.rs`). A selector with it was cut
/// off half-way.
pub const CUT_OFF: &str = "TOREN-UPDATE-1\n";

/// One of the two system slots.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Slot {
    A,
    B,
}

impl Slot {
    pub fn index(self) -> usize {
        self as usize
    }

    pub fn other(self) -> Slot {
        match self {
            Slot::A => Slot::B,
            Slot::B => Slot::A,
        }
    }

    fn letter(self) -> &'static str {
        ["a", "b"][self.index()]
    }

    /// Its number among the disk's partitions, as Limine counts them (`gpt::SLOT_ENTRY` + 1).
    fn partition(self) -> &'static str {
        ["3", "4"][self.index()]
    }

    /// The same as a number.
    pub fn partition_number(self) -> u32 {
        [3, 4][self.index()]
    }
}

/// What the slot that is not the usual one holds.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Other {
    /// Nothing that may be started.
    Nothing,
    /// A new version that has not worked yet.
    Trial,
    /// The version that was the usual one before.
    Previous,
}

/// The choice the menu holds.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Menu {
    /// Started unless the person chooses the other one.
    pub usual: Slot,
    pub other: Other,
}

const HEADER: &str = "# TOREN-SLOTS-1 ";

impl Menu {
    /// The choice in a menu file, from its first line. `None` when it is not such a file.
    pub fn parse(file: &[u8]) -> Option<Menu> {
        let line = file.get(..SECTOR)?.split(|&b| b == b'\n').next()?;
        let words = line.strip_prefix(HEADER.as_bytes())?;
        [Slot::A, Slot::B]
            .into_iter()
            .flat_map(|usual| {
                [Other::Nothing, Other::Trial, Other::Previous].map(|other| Menu { usual, other })
            })
            .find(|menu| {
                let [slot, space, rest @ ..] = words else {
                    return false;
                };
                [*slot] == *menu.usual.letter().as_bytes()
                    && *space == b' '
                    && rest == menu.word().as_bytes()
            })
    }

    fn word(self) -> &'static str {
        match self.other {
            Other::Nothing => "none",
            Other::Trial => "trial",
            Other::Previous => "previous",
        }
    }

    /// What the person can start, the usual one first.
    pub fn choices(self) -> [Option<(&'static str, Slot)>; 2] {
        let other = match self.other {
            Other::Nothing => None,
            Other::Trial => Some("Toren OS, new version (not tried)"),
            Other::Previous => Some("Toren OS, previous version"),
        };
        [
            Some(("Toren OS", self.usual)),
            other.map(|name| (name, self.usual.other())),
        ]
    }

    /// The menu file. Without a choice there is no waiting; the menu of the slot's own Limine
    /// comes next in any case, and has its waiting time.
    pub fn file(self) -> [u8; SECTOR] {
        let mut file = [b'\n'; SECTOR];
        let mut at = 0;
        let mut put = |parts: &[&str]| {
            for part in parts {
                file[at..at + part.len()].copy_from_slice(part.as_bytes());
                at += part.len();
            }
        };
        put(&[HEADER, self.usual.letter(), " ", self.word(), "\n"]);
        let wait = if self.other == Other::Nothing {
            "0"
        } else {
            "3"
        };
        put(&["timeout: ", wait, "\n"]);
        for (name, slot) in self.choices().into_iter().flatten() {
            put(&["\n/", name, "\n    protocol: efi\n    path: boot("]);
            put(&[slot.partition(), "):/EFI/BOOT/BOOTX64.EFI\n"]);
        }
        file
    }

    /// The menu once the version in slot `running` has worked: when that was the one on trial,
    /// it becomes the usual one and the old one the previous. `None`: nothing changes. Starting
    /// the previous version never makes it the usual one again.
    pub fn worked(self, running: Slot) -> Option<Menu> {
        (self.other == Other::Trial && running == self.usual.other()).then_some(Menu {
            usual: running,
            other: Other::Previous,
        })
    }
}

/// Where the selector's two files are, in bytes from its start.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Locator {
    pub menu: u64,
    pub boot_conf: u64,
}

impl Locator {
    /// Read the locator's sector, for a selector of `bytes` bytes. `None` when it is not one, or
    /// points outside the selector's files.
    pub fn parse(sector: &[u8], bytes: u64) -> Option<Locator> {
        let rest = sector.strip_prefix(LOCATOR)?;
        let place = |at: usize| {
            let number = u32::from_le_bytes(rest.get(at..at + 4)?.try_into().ok()?);
            let place = u64::from(number) * SECTOR as u64;
            (number >= RESERVED && place + SECTOR as u64 <= bytes).then_some(place)
        };
        let found = Locator {
            menu: place(0)?,
            boot_conf: place(4)?,
        };
        (found.menu != found.boot_conf).then_some(found)
    }
}

/// The settings in `toren/boot.conf` that the settings service may change, with a value that the kernel could take
/// (`apply_boot_conf`): lower case letters and digits.
fn conf_ok(key: &str, value: &str) -> bool {
    matches!(
        key,
        "lang" | "keymap" | "cards" | "threads" | "barrier" | "branches"
    ) && (1..=8).contains(&value.len())
        && value
            .bytes()
            .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit())
}

/// The key and value of a line `key = "value"`.
fn conf_line(line: &str) -> Option<(&str, &str)> {
    let (key, value) = line.split_once('=')?;
    let value = value.trim().strip_prefix('"')?.strip_suffix('"')?;
    Some((key.trim(), value))
}

/// The value of `key` in a `toren/boot.conf`. The last line with it counts, as for the kernel.
pub fn conf_get<'a>(file: &'a [u8; SECTOR], key: &str) -> Option<&'a str> {
    let text = core::str::from_utf8(file).ok()?;
    let mut found = text.lines().filter_map(conf_line).filter(|l| l.0 == key);
    found
        .next_back()
        .map(|(_, value)| value)
        .filter(|value| conf_ok(key, value))
}

/// The same `toren/boot.conf` with `key` set to `value` and every other line as it was. `None` for what may not be
/// set, when the file is not one of ours, or when it has no room.
pub fn conf_set(file: &[u8; SECTOR], key: &str, value: &str) -> Option<[u8; SECTOR]> {
    let text = core::str::from_utf8(file).ok()?;
    if !conf_ok(key, value) || !text.lines().any(|line| line == "schema = 1") {
        return None;
    }
    let mut new = [b'\n'; SECTOR];
    let mut at = 0;
    let mut put = |part: &str| {
        new.get_mut(at..at + part.len())?
            .copy_from_slice(part.as_bytes());
        at += part.len();
        Some(())
    };
    let others = text
        .trim_end()
        .lines()
        .filter(|line| conf_line(line).is_none_or(|(k, _)| k != key));
    for part in others.flat_map(|line| [line, "\n"]) {
        put(part)?;
    }
    for part in [key, " = \"", value, "\"\n"] {
        put(part)?;
    }
    Some(new)
}

#[cfg(test)]
mod tests {
    use super::*;
    extern crate std;

    fn conf(text: &str) -> [u8; SECTOR] {
        let mut file = [b'\n'; SECTOR];
        file[..text.len()].copy_from_slice(text.as_bytes());
        file
    }

    #[test]
    fn a_boot_setting_changes_alone() {
        let start = "# Toren\nschema = 1\n";
        let file = conf("# Toren\nschema = 1\nlang = \"sv\"\nkeymap = \"us\"\ntime = \"off\"\n");
        assert_eq!(conf_get(&file, "lang"), Some("sv"));
        assert_eq!(conf_get(&file, "cards"), None);
        // Not one that this may touch.
        assert_eq!(conf_get(&file, "time"), None);
        let new = conf_set(&file, "cards", "shielded").unwrap();
        let rest = "lang = \"sv\"\nkeymap = \"us\"\ntime = \"off\"\ncards = \"shielded\"\n";
        assert_eq!(new, conf(&[start, rest].concat()));
        assert_eq!(conf_get(&new, "cards"), Some("shielded"));
        let again = conf_set(&new, "keymap", "se").unwrap();
        let rest = "lang = \"sv\"\ntime = \"off\"\ncards = \"shielded\"\nkeymap = \"se\"\n";
        assert_eq!(again, conf(&[start, rest].concat()));
        // Setting the same thing for ever does not fill the file.
        let mut file = again;
        for _ in 0..100 {
            file = conf_set(&file, "cards", "all").unwrap();
        }
        assert_eq!(conf_get(&file, "cards"), Some("all"));
        assert_eq!(conf_get(&file, "keymap"), Some("se"));
        for (key, value) in [
            ("threads", "shared"),
            ("barrier", "off"),
            ("branches", "guard"),
        ] {
            file = conf_set(&file, key, value).unwrap();
            assert_eq!(conf_get(&file, key), Some(value));
        }
    }

    #[test]
    fn nothing_else_gets_into_the_boot_settings() {
        let file = conf("schema = 1\n");
        for (key, value) in [
            ("time", "off"),
            ("schema", "2"),
            ("cards", ""),
            ("cards", "shielded1"),
            ("cards", "a\"\nb"),
            ("lang", "SV"),
            ("", "a"),
        ] {
            assert_eq!(conf_set(&file, key, value), None, "{key}={value}");
        }
        // Not ours, not text, and full.
        assert_eq!(conf_set(&conf("lang = \"sv\"\n"), "cards", "all"), None);
        assert_eq!(conf_set(&[0xff; SECTOR], "cards", "all"), None);
        assert_eq!(conf_get(&[0xff; SECTOR], "cards"), None);
        let mut full = [b'#'; SECTOR];
        full[..11].copy_from_slice(b"schema = 1\n");
        assert_eq!(conf_set(&full, "cards", "all"), None);
    }
    use std::string::String;

    fn text(menu: Menu) -> String {
        String::from_utf8(menu.file().to_vec()).unwrap()
    }

    #[test]
    fn every_menu_fits_and_reads_back() {
        for usual in [Slot::A, Slot::B] {
            for other in [Other::Nothing, Other::Trial, Other::Previous] {
                let menu = Menu { usual, other };
                assert_eq!(Menu::parse(&menu.file()), Some(menu));
                let text = text(menu);
                assert!(text.ends_with("\n\n"));
                assert_eq!(
                    text.matches("\n/").count(),
                    1 + usize::from(other != Other::Nothing)
                );
                assert_eq!(text.contains("timeout: 0"), other == Other::Nothing);
            }
        }
    }

    #[test]
    fn the_usual_slot_comes_first() {
        let menu = Menu {
            usual: Slot::B,
            other: Other::Trial,
        };
        assert_eq!(
            text(menu).trim_end(),
            "# TOREN-SLOTS-1 b trial\ntimeout: 3\n\n/Toren OS\n    protocol: efi\n    path: \
             boot(4):/EFI/BOOT/BOOTX64.EFI\n\n/Toren OS, new version (not tried)\n    protocol: \
             efi\n    path: boot(3):/EFI/BOOT/BOOTX64.EFI"
        );
    }

    #[test]
    fn only_a_new_version_that_ran_becomes_the_usual_one() {
        for usual in [Slot::A, Slot::B] {
            for other in [Other::Nothing, Other::Trial, Other::Previous] {
                let menu = Menu { usual, other };
                assert_eq!(menu.worked(usual), None);
                let after = menu.worked(usual.other());
                assert_eq!(after.is_some(), other == Other::Trial);
                if let Some(after) = after {
                    assert_eq!((after.usual, after.other), (usual.other(), Other::Previous));
                    assert_eq!(after.worked(usual), None);
                }
            }
        }
    }

    #[test]
    fn other_files_are_not_menus() {
        assert_eq!(Menu::parse(&[]), None);
        assert_eq!(Menu::parse(&[b'\n'; SECTOR]), None);
        for line in [
            "# TOREN-SLOTS-1 c none",
            "# TOREN-SLOTS-1 a",
            "# TOREN-SLOTS-1 a other",
            "# TOREN-SLOTS-1 a trial ",
            "# TOREN-SLOTS-2 a trial",
        ] {
            let mut file = [b'\n'; SECTOR];
            file[..line.len()].copy_from_slice(line.as_bytes());
            assert_eq!(Menu::parse(&file), None, "{line}");
        }
    }

    #[test]
    fn a_locator_points_inside_the_files() {
        let sector = |menu: u32, conf: u32| {
            let mut s = [0u8; SECTOR];
            s[..16].copy_from_slice(LOCATOR);
            s[16..20].copy_from_slice(&menu.to_le_bytes());
            s[20..24].copy_from_slice(&conf.to_le_bytes());
            s
        };
        let parse = |s: &[u8]| Locator::parse(s, 100 * SECTOR as u64);
        assert_eq!(
            parse(&sector(40, 99)),
            Some(Locator {
                menu: 40 * 512,
                boot_conf: 99 * 512
            })
        );
        for bad in [
            sector(40, 100),
            sector(31, 40),
            sector(40, 40),
            sector(u32::MAX, 40),
            [0; SECTOR],
        ] {
            assert_eq!(parse(&bad), None);
        }
        assert_eq!(parse(&LOCATOR[..]), None);
    }
}
