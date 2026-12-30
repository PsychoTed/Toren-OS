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
/// The locator of a system slot, in the same sector: this, then `u32` sector and `u32` bytes of the
/// slot's own menu, which is in one piece. Zeros: that menu does not name the selector.
pub const SLOT_LOCATOR: &[u8; 16] = b"TOREN-SYSTEM-001";
/// How a slot's menu names the selector: by the number of its partition, always in three digits.
pub const START: &[u8] = b"module_path: boot(001):/toren/boot.conf";
/// Where the digits are in [`START`].
pub const START_DIGITS: core::ops::Range<usize> = 18..21;
/// Most bytes in a slot's menu.
const SLOT_MENU_MAX: u32 = 1 << 20;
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
    /// The numbers of slot A and slot B among the disk's partitions, as Limine counts them.
    pub numbers: Numbers,
    /// Windows is on the disk too, and can be started from here.
    pub windows: bool,
}

/// Partition numbers, from 1.
pub type Numbers = [u8; 2];
/// The numbers when Toren has the disk for itself (`gpt::SLOT_ENTRY` + 1). A menu with these has no
/// line for them, and is byte for byte the one from before there could be others.
pub const USUAL_NUMBERS: Numbers = [3, 4];

const HEADER: &str = "# TOREN-SLOTS-1 ";
/// The line after it, when the slots have other numbers.
const NUMBERS: &str = "# partitions ";
/// The next line, on a disk with Windows.
const WINDOWS: &str = "# windows";
/// Restarts the computer into the first thing in its own list with this name, once. Windows is not
/// started from here directly: disk encryption that watches the start (BitLocker) could ask for its
/// recovery key.
const WINDOWS_ENTRY: &str =
    "\n/Windows\n    protocol: efi_boot_entry\n    entry: Windows Boot Manager\n";

impl Menu {
    /// The choice in a menu file, from its first lines. `None` when it is not such a file.
    pub fn parse(file: &[u8]) -> Option<Menu> {
        let mut lines = file.get(..SECTOR)?.split(|&b| b == b'\n');
        let line = lines.next()?;
        let mut next = lines.next()?;
        let numbers = match next.strip_prefix(NUMBERS.as_bytes()) {
            Some(rest) => {
                next = lines.next()?;
                let (a, b) = core::str::from_utf8(rest).ok()?.split_once(' ')?;
                let number = |text: &str| text.parse().ok().filter(|&n| n > 0);
                let numbers = [number(a)?, number(b)?];
                (numbers[0] != numbers[1]).then_some(numbers)?
            }
            None => USUAL_NUMBERS,
        };
        let windows = next == WINDOWS.as_bytes();
        let words = line.strip_prefix(HEADER.as_bytes())?;
        [Slot::A, Slot::B]
            .into_iter()
            .flat_map(|usual| {
                [Other::Nothing, Other::Trial, Other::Previous].map(|other| Menu {
                    usual,
                    other,
                    numbers,
                    windows,
                })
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
        let mut digits = [[0u8; 3]; 2];
        let [a, b] = &mut digits;
        let numbers = [decimal(self.numbers[0], a), decimal(self.numbers[1], b)];
        put(&[HEADER, self.usual.letter(), " ", self.word(), "\n"]);
        if self.numbers != USUAL_NUMBERS {
            put(&[NUMBERS, numbers[0], " ", numbers[1], "\n"]);
        }
        if self.windows {
            put(&[WINDOWS, "\n"]);
        }
        let wait = match (self.windows, self.other) {
            (true, _) => "5",
            (false, Other::Nothing) => "0",
            (false, _) => "3",
        };
        put(&["timeout: ", wait, "\n"]);
        for (name, slot) in self.choices().into_iter().flatten() {
            put(&["\n/", name, "\n    protocol: efi\n    path: boot("]);
            put(&[numbers[slot.index()], "):/EFI/BOOT/BOOTX64.EFI\n"]);
        }
        if self.windows {
            put(&[WINDOWS_ENTRY]);
        }
        file
    }

    /// The same, with Windows in it if `there`. What is in it already stays.
    pub fn with_windows(self, there: bool) -> Menu {
        Menu {
            windows: self.windows || there,
            ..self
        }
    }

    /// The menu once the version in slot `running` has worked: when that was the one on trial,
    /// it becomes the usual one and the old one the previous. `None`: nothing changes. Starting
    /// the previous version never makes it the usual one again.
    pub fn worked(self, running: Slot) -> Option<Menu> {
        (self.other == Other::Trial && running == self.usual.other()).then_some(Menu {
            usual: running,
            other: Other::Previous,
            ..self
        })
    }
}

/// `number` in decimal digits, written into `out`.
fn decimal(mut number: u8, out: &mut [u8; 3]) -> &str {
    let mut at = out.len();
    loop {
        at -= 1;
        out[at] = b'0' + number % 10;
        number /= 10;
        if number == 0 {
            break;
        }
    }
    // Only digits.
    core::str::from_utf8(&out[at..]).unwrap_or("0")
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

/// Where a system slot's menu is, in bytes from the start of the slot, from its locator's sector, for
/// a slot of `bytes` bytes: an empty range when it does not name the selector. `None` when it is not
/// a locator, or points outside the slot's files.
pub fn slot_menu(sector: &[u8], bytes: u64) -> Option<core::ops::Range<u64>> {
    let rest = sector.strip_prefix(SLOT_LOCATOR)?;
    let number = |at: usize| Some(u32::from_le_bytes(rest.get(at..at + 4)?.try_into().ok()?));
    let (sector, len) = (number(0)?, number(4)?);
    if (sector, len) == (0, 0) {
        return Some(0..0);
    }
    let first = u64::from(sector) * SECTOR as u64;
    let end = first + u64::from(len);
    (sector >= RESERVED && (1..=SLOT_MENU_MAX).contains(&len) && end <= bytes).then_some(first..end)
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
                let menu = Menu {
                    usual,
                    other,
                    numbers: USUAL_NUMBERS,
                    windows: false,
                };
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
            numbers: USUAL_NUMBERS,
            windows: false,
        };
        assert_eq!(
            text(menu).trim_end(),
            "# TOREN-SLOTS-1 b trial\ntimeout: 3\n\n/Toren OS\n    protocol: efi\n    path: \
             boot(4):/EFI/BOOT/BOOTX64.EFI\n\n/Toren OS, new version (not tried)\n    protocol: \
             efi\n    path: boot(3):/EFI/BOOT/BOOTX64.EFI"
        );
    }

    #[test]
    fn slots_beside_other_systems_have_their_own_numbers() {
        let menu = Menu {
            usual: Slot::A,
            other: Other::Previous,
            numbers: [7, 128],
            windows: false,
        };
        assert!(
            text(menu).starts_with("# TOREN-SLOTS-1 a previous\n# partitions 7 128\ntimeout: 3\n")
        );
        assert!(text(menu).contains("path: boot(7):/"));
        assert!(text(menu).contains("path: boot(128):/"));
        for numbers in [[7, 128], [255, 254], [4, 3], USUAL_NUMBERS] {
            let menu = Menu {
                numbers,
                other: Other::Trial,
                ..menu
            };
            assert_eq!(Menu::parse(&menu.file()), Some(menu));
            assert!(menu.file().ends_with(b"\n\n"));
            assert_eq!(menu.worked(Slot::B).unwrap().numbers, numbers);
        }
        for line in ["7", "7 7", "0 4", "7 256", "7 8 9", "a b", ""] {
            let text = std::format!("# TOREN-SLOTS-1 a none\n# partitions {line}\n");
            assert_eq!(Menu::parse(&conf(&text)), None, "{line}");
        }
    }

    #[test]
    fn windows_is_the_last_choice() {
        for numbers in [[127, 128], USUAL_NUMBERS] {
            for other in [Other::Nothing, Other::Trial, Other::Previous] {
                let menu = Menu {
                    usual: Slot::B,
                    other,
                    numbers,
                    windows: true,
                };
                let text = text(menu);
                assert_eq!(Menu::parse(&menu.file()), Some(menu));
                assert!(text.contains("\n# windows\ntimeout: 5\n"));
                assert!(
                    text.trim_end()
                        .ends_with("\n    entry: Windows Boot Manager")
                );
                assert!(text.ends_with("\n\n"));
                if let Some(after) = menu.worked(Slot::A) {
                    assert!(after.windows);
                }
            }
        }
    }

    #[test]
    fn only_a_new_version_that_ran_becomes_the_usual_one() {
        for usual in [Slot::A, Slot::B] {
            for other in [Other::Nothing, Other::Trial, Other::Previous] {
                let menu = Menu {
                    usual,
                    other,
                    numbers: USUAL_NUMBERS,
                    windows: false,
                };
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
    fn a_slots_locator_points_inside_the_files() {
        assert_eq!(&START[START_DIGITS], b"001");
        let parse = |sector: u32, len: u32| {
            let mut s = [0u8; SECTOR];
            s[..16].copy_from_slice(SLOT_LOCATOR);
            s[16..20].copy_from_slice(&sector.to_le_bytes());
            s[20..24].copy_from_slice(&len.to_le_bytes());
            slot_menu(&s, 100 * SECTOR as u64)
        };
        assert_eq!(parse(40, 1000), Some(40 * 512..40 * 512 + 1000));
        assert_eq!(parse(98, 1024), Some(98 * 512..100 * 512));
        assert_eq!(parse(0, 0), Some(0..0));
        for (sector, len) in [(98, 1025), (31, 10), (0, 10), (40, 0), (u32::MAX, u32::MAX)] {
            assert_eq!(parse(sector, len), None);
        }
        assert_eq!(slot_menu(&[0; SECTOR], 1 << 20), None);
        assert_eq!(slot_menu(SLOT_LOCATOR, 1 << 20), None);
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
