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
}

include!(concat!(env!("OUT_DIR"), "/apps.rs"));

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
    fn the_calculator_is_known_only_from_its_manifest() {
        let calculator = APPS.iter().position(|a| a.id == "calculator").unwrap();
        assert_eq!(APPS[calculator].grants, 0b11);
        let mut out = [0; 28];
        let len = request(calculator, &mut out).unwrap();
        assert_eq!(&out[..len], b"\x03\0\0\0calculator");
        assert_eq!(request(APPS.len(), &mut out), None);
    }
}
