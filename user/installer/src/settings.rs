// SPDX-License-Identifier: MIT OR Apache-2.0
//! The boot settings an update carries over (`toren/boot.conf`, ADR-0028, the boot tier) and the
//! marker that holds them while the EFI system partition is half written (ADR-0058).
//!
//! The marker takes the place of the partition's first block, where the FAT boot sector and its
//! backup are, before anything else is written. So the firmware cannot start a half-written
//! system, and an update that was cut off finds the settings again when it is run once more. It
//! fits in the first 512 bytes, which a disk writes whole or not at all.

use crate::boot_slots::{CUT_OFF as MARKER, SECTOR};
use alloc::string::String;
use alloc::vec::Vec;
use core::fmt::Write;

/// Longest text of all settings: it must fit in the marker, and in the 512-byte `boot.conf`
/// after its comments.
const MAX_LINES: usize = 256;
/// The start of `toren/boot.conf`.
const COMMENT: &str = "# Toren OS boot settings (ADR-0028): read before the disk is unlocked.\n\
                       # Not secret and not encrypted. Written by the installer.\n\
                       schema = 1\n";
const END: &str = "end\n";

/// The `key = "value"` lines of a `boot.conf`, each key once, in the file's order.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Settings(Vec<(String, String)>);

/// A key the kernel could know: a short lower case name. `schema` belongs to the file itself.
fn key_ok(key: &str) -> bool {
    (1..=16).contains(&key.len())
        && key.bytes().all(|b| b.is_ascii_lowercase() || b == b'_')
        && key != "schema"
}

/// What the kernel accepts as a value (`boot_conf` in kernel/src/main.rs).
fn value_ok(value: &str) -> bool {
    (1..=8).contains(&value.len()) && value.bytes().all(|b| b.is_ascii_alphanumeric())
}

impl Settings {
    /// A new install's settings. `None` for a code that is not 1-8 lower case letters or digits.
    pub fn new(lang: &str, keymap: &str) -> Option<Settings> {
        let lower = |c: &str| !c.bytes().any(|b| b.is_ascii_uppercase());
        let mut settings = Settings::default();
        (lower(lang)
            && lower(keymap)
            && settings.set("lang", lang)
            && settings.set("keymap", keymap))
        .then_some(settings)
    }

    /// The settings in a `boot.conf`, read as the kernel reads it: other lines are skipped, and
    /// the last line with a key counts.
    pub fn parse(bytes: &[u8]) -> Settings {
        let mut settings = Settings::default();
        for line in core::str::from_utf8(bytes).unwrap_or("").lines() {
            let Some((key, value)) = line.split_once('=') else {
                continue;
            };
            let quoted = value.trim().strip_prefix('"');
            if let Some(value) = quoted.and_then(|v| v.strip_suffix('"')) {
                settings.set(key.trim(), value);
            }
        }
        settings
    }

    /// Set `key`. A key or value the kernel would not accept, or one that makes the
    /// text longer than `MAX_LINES`, changes nothing and gives `false`.
    pub fn set(&mut self, key: &str, value: &str) -> bool {
        if !key_ok(key) || !value_ok(value) {
            return false;
        }
        let mut new = self.clone();
        match new.0.iter_mut().find(|(k, _)| k == key) {
            Some(entry) => entry.1 = value.into(),
            None => new.0.push((key.into(), value.into())),
        }
        let fits = new.lines().len() <= MAX_LINES;
        if fits {
            *self = new;
        }
        fits
    }

    pub fn get(&self, key: &str) -> Option<&str> {
        self.0
            .iter()
            .find(|(k, _)| k == key)
            .map(|(_, v)| v.as_str())
    }

    /// The `key = "value"` lines.
    pub fn lines(&self) -> String {
        let mut text = String::new();
        for (key, value) in &self.0 {
            // Writing to a string cannot fail.
            let _ = writeln!(text, "{key} = \"{value}\"");
        }
        text
    }

    /// The whole `toren/boot.conf`: always one sector, padded with newlines, so it can be
    /// replaced in place (`boot-slots.rs`).
    pub fn file(&self) -> [u8; SECTOR] {
        const { assert!(COMMENT.len() + MAX_LINES <= SECTOR) };
        let lines = self.lines();
        let mut file = [b'\n'; SECTOR];
        let (comment, rest) = file.split_at_mut(COMMENT.len());
        comment.copy_from_slice(COMMENT.as_bytes());
        rest[..lines.len()].copy_from_slice(lines.as_bytes());
        file
    }

    /// The first sector of the partition while the update writes the rest. Its last bytes are
    /// zero, never the 0x55AA of a boot sector.
    pub fn marker(&self) -> [u8; SECTOR] {
        const { assert!(MARKER.len() + MAX_LINES + END.len() <= SECTOR - 2) };
        let lines = self.lines();
        let mut sector = [0u8; SECTOR];
        let mut at = 0;
        for part in [MARKER, &lines, END] {
            sector[at..at + part.len()].copy_from_slice(part.as_bytes());
            at += part.len();
        }
        sector
    }

    /// The settings in a marker sector, `None` if `sector` is not one.
    pub fn from_marker(sector: &[u8]) -> Option<Settings> {
        let sector = sector.get(..SECTOR)?;
        let end = sector.iter().position(|&b| b == 0)?;
        let text = core::str::from_utf8(&sector[..end]).ok()?;
        let lines = text.strip_prefix(MARKER)?.strip_suffix(END)?;
        Some(Settings::parse(lines.as_bytes()))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const FILE: &str = "# Toren OS boot settings\nschema = 1\nlang = \"sv\"\nkeymap = \"se\"\n\
                        time = \"off\"\nbad key = \"x\"\nlong = \"123456789\"\nplain = on\n\n\n";

    #[test]
    fn a_file_keeps_its_settings_through_the_marker() {
        let s = Settings::parse(FILE.as_bytes());
        assert_eq!(
            s.lines(),
            "lang = \"sv\"\nkeymap = \"se\"\ntime = \"off\"\n"
        );
        let marker = s.marker();
        assert_eq!(Settings::from_marker(&marker), Some(s));
        // Not a boot sector.
        assert_eq!(marker[510..], [0, 0]);
        let file = Settings::parse(FILE.as_bytes()).file();
        assert!(file.starts_with(b"# Toren OS boot settings"));
        assert!(file.ends_with(b"\n\n"));
        assert_eq!(Settings::parse(&file), Settings::parse(FILE.as_bytes()));
    }

    #[test]
    fn the_last_line_counts_and_set_replaces() {
        let mut s = Settings::parse(b"lang = \"en\"\nlang = \"sv\"\n");
        assert_eq!(s.get("lang"), Some("sv"));
        assert!(s.set("lang", "en"));
        assert_eq!(s.lines(), "lang = \"en\"\n");
        assert!(!s.set("lang", "e\"n"));
        assert!(!s.set("LANG", "en"));
        assert_eq!(s.lines(), "lang = \"en\"\n");
    }

    #[test]
    fn a_new_install_takes_only_plain_codes() {
        assert!(Settings::new("sv", "se").is_some());
        assert_eq!(Settings::new("SV", "se"), None);
        assert_eq!(Settings::new("sv", "s\"e"), None);
        assert_eq!(Settings::new("", "se"), None);
    }

    #[test]
    fn too_many_settings_never_overflow_the_marker() {
        let mut s = Settings::default();
        let mut kept = 0;
        for a in b'a'..=b'z' {
            for b in b'a'..=b'z' {
                let key: String = [char::from(a), char::from(b)].iter().collect();
                kept += usize::from(s.set(&key, "12345678"));
            }
        }
        assert!(kept > 10 && kept < 676);
        assert_eq!(Settings::parse(&s.file()), s);
        assert_eq!(Settings::from_marker(&s.marker()), Some(s));
    }

    #[test]
    fn other_sectors_are_not_markers() {
        assert_eq!(Settings::from_marker(&[0; SECTOR]), None);
        assert_eq!(Settings::from_marker(&[0xff; SECTOR]), None);
        assert_eq!(Settings::from_marker(MARKER.as_bytes()), None);
        // Cut off before its end line.
        let mut cut = Settings::parse(FILE.as_bytes()).marker();
        cut[30..].fill(0);
        assert_eq!(Settings::from_marker(&cut), None);
        // Damaged text inside gives no settings rather than wrong ones.
        let mut sector = [0u8; SECTOR];
        let text = b"TOREN-UPDATE-1\nlang = \"\x1b[2J\"\nend\n";
        sector[..text.len()].copy_from_slice(text);
        assert_eq!(Settings::from_marker(&sector), Some(Settings::default()));
    }
}
