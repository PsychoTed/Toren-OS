// SPDX-License-Identifier: MIT OR Apache-2.0
//! The installed apps, generated at build time from `apps/*/app.conf`
//! (ADR-0036): the launcher's app list and the Programs group of the Apps
//! menu. Adding an app adds a manifest; this source does not change.
#![forbid(unsafe_code)]

use crate::menu_tree::{Row, Target, app};
use crate::picker::GRANT_HOME;

/// One app the launcher can start.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct App {
    /// The app ID: also its boot module and binary.
    pub id: &'static str,
    /// The menu and dock label (a message ID in the desktop's texts).
    pub label: &'static str,
    /// The grant bits its manifest asks for (docs/ABI.md, "Session
    /// launcher"); the kernel gives no more. [`GRANT_HOME`] is not for the
    /// kernel: the powerbox acts on it.
    pub grants: u32,
    /// The file types it opens from Files, as lower-case extensions.
    pub opens: &'static [&'static str],
}

include!(concat!(env!("OUT_DIR"), "/apps.rs"));

/// The app for the file at `path`, in [`APPS`]: by the last extension of its
/// name. The name only chooses who shows the file. An app gets it as data,
/// to read, and decides from the content whether it can.
pub fn opener(path: &str) -> Option<usize> {
    let name = path.rsplit('/').next()?;
    let (stem, extension) = name.rsplit_once('.')?;
    if stem.is_empty() {
        return None;
    }
    APPS.iter()
        .position(|app| app.opens.iter().any(|t| t.eq_ignore_ascii_case(extension)))
}

/// Toren's file manager, in [`APPS`]. The build gives the grant for the home to that app alone.
pub fn files() -> Option<u32> {
    let index = APPS.iter().position(|app| app.grants & GRANT_HOME != 0)?;
    u32::try_from(index).ok()
}

/// The grant `packages` (docs/ABI.md, "Session launcher").
const GRANT_PACKAGES: u32 = 1 << 9;

/// The app that installs others, in [`APPS`]. The build gives that grant to one app at most.
pub fn installer() -> Option<usize> {
    APPS.iter().position(|app| app.grants & GRANT_PACKAGES != 0)
}

/// The launch request for app `index`: grant bits, then the module name.
/// Returns the used length of `out`.
pub fn request(index: usize, out: &mut [u8; 28]) -> Option<usize> {
    let app = APPS.get(index)?;
    let name = app.id.as_bytes();
    out[..4].copy_from_slice(&(app.grants & !GRANT_HOME).to_le_bytes());
    out.get_mut(4..4 + name.len())?.copy_from_slice(name);
    Some(4 + name.len())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_terminal_comes_first_and_every_app_has_a_menu_row() {
        assert_eq!(APPS[0].id, "terminal");
        assert_eq!(APPS[0].grants, 0);
        assert_eq!(APPS[files().unwrap() as usize].id, "files");
        for app in APPS {
            assert!(PROGRAM_ROWS.iter().any(|row| matches!(
                row,
                Row::Entry { label, target: Target::App(id), .. } if *id == app.id && *label == app.label
            )));
            assert_ne!(
                crate::i18n::text(app.label),
                app.label,
                "{} has no label",
                app.id
            );
        }
    }

    #[test]
    fn every_app_but_the_terminal_has_a_permissions_row() {
        assert_eq!(PERMISSION_ROWS.len(), APPS.len() - 1);
        for app in &APPS[1..] {
            assert!(PERMISSION_ROWS.iter().any(|row| matches!(
                row,
                Row::Entry { label, target: Target::Permissions(id), .. } if *id == app.id && *label == app.label
            )));
        }
    }

    #[test]
    fn a_name_chooses_the_app_and_only_by_its_last_extension() {
        let pictures = APPS.iter().position(|a| a.id == "picture-viewer");
        assert!(pictures.is_some());
        for path in [
            "a.png",
            "Photos/2026/IMG 1.JPG",
            "x.tar.jpeg",
            ".hidden.png",
        ] {
            assert_eq!(opener(path), pictures, "{path}");
        }
        for path in [
            "",
            "png",
            ".png",
            "a.png/b",
            "a.png.exe",
            "a.",
            "photos.png/",
        ] {
            assert_eq!(opener(path), None, "{path}");
        }
    }

    #[test]
    fn the_calculator_is_known_only_from_its_manifest() {
        let calculator = APPS.iter().position(|a| a.id == "calculator").unwrap();
        assert_eq!(APPS[calculator].grants, 0b11);
        let mut out = [0; 28];
        let len = request(calculator, &mut out).unwrap();
        assert_eq!(&out[..len], b"\x03\0\0\0calculator");
        assert_eq!(request(APPS.len(), &mut out), None);
    }
}
