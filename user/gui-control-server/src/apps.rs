// SPDX-License-Identifier: MIT OR Apache-2.0
//! The installed apps, generated at build time from `apps/*/app.conf`
//! (ADR-0036): the launcher's app list and the Programs group of the Apps
//! menu. Adding an app adds a manifest; this source does not change.
#![forbid(unsafe_code)]

use crate::menu_tree::{Row, app};
use crate::picker::GRANT_HOME;
use toren_gui_proto::installed::rights;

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

/// The grants `network` and `sound`, and the bit with which an app begins without the internet (docs/ABI.md, "Session launcher").
const GRANT_NETWORK: u32 = 1 << 6;
const GRANT_SOUND: u32 = 1 << 10;
const NETWORK_OFF: u32 = 1 << 11;

/// The grant `packages` (docs/ABI.md, "Session launcher").
const GRANT_PACKAGES: u32 = 1 << 9;

/// The app that installs others, in [`APPS`]. The build gives that grant to one app at most.
pub fn installer() -> Option<usize> {
    APPS.iter().position(|app| app.grants & GRANT_PACKAGES != 0)
}

/// The app that installs Toren itself, in [`APPS`]. The build gives the grant `setup` to it alone.
pub fn setup() -> Option<u32> {
    const GRANT_SETUP: u32 = 1 << 12;
    let index = APPS.iter().position(|app| app.grants & GRANT_SETUP != 0)?;
    u32::try_from(index).ok()
}

/// What of the installed apps' [`rights`] an app of Toren's own asks for in its manifest.
pub fn asks(app: &App) -> u8 {
    let part = |grant, right| if app.grants & grant != 0 { right } else { 0 };
    part(GRANT_NETWORK, rights::INTERNET) | part(GRANT_SOUND, rights::SOUND)
}

/// The launch request for app `index`: grant bits, then the module name. `without_internet`: it begins without it.
/// Returns the used length of `out`.
pub fn request(index: usize, without_internet: bool, out: &mut [u8; 28]) -> Option<usize> {
    let app = APPS.get(index)?;
    let name = app.id.as_bytes();
    let off = if without_internet && app.grants & GRANT_NETWORK != 0 {
        NETWORK_OFF
    } else {
        0
    };
    out[..4].copy_from_slice(&(app.grants & !GRANT_HOME | off).to_le_bytes());
    out.get_mut(4..4 + name.len())?.copy_from_slice(name);
    Some(4 + name.len())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::menu_tree::Target;

    #[test]
    fn the_terminal_comes_first_and_every_app_has_a_menu_row() {
        assert_eq!(APPS[0].id, "terminal");
        assert_eq!(APPS[0].grants, 0);
        assert_eq!(APPS[files().unwrap() as usize].id, "files");
        for app in APPS {
            let mut rows = PROGRAM_ROWS.iter().chain(SETUP_ROWS);
            assert!(rows.any(|row| matches!(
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
        // It asks for no internet, so it cannot begin without.
        for without_internet in [false, true] {
            let len = request(calculator, without_internet, &mut out).unwrap();
            assert_eq!(&out[..len], b"\x03\0\0\0calculator");
        }
        assert_eq!(request(APPS.len(), false, &mut out), None);
        let weather = APPS.iter().position(|a| a.id == "weather").unwrap();
        let mut bits = |without_internet| {
            request(weather, without_internet, &mut out).unwrap();
            u32::from_le_bytes([out[0], out[1], out[2], out[3]])
        };
        assert_eq!(bits(true) ^ bits(false), NETWORK_OFF);
    }
}
