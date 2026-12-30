// SPDX-License-Identifier: MIT OR Apache-2.0
//! What this version of Toren OS is, and whom it trusts.

use crate::built;
use alloc::vec::Vec;
use tfs::format::{FORMAT_MAJOR, FORMAT_MINOR, KNOWN_INCOMPAT, KNOWN_RO_COMPAT};
use toren_update::{Files, PublicKey, SECURITY_VERSION, System, Version, commit};

/// The version of Toren OS that this program is part of.
pub fn running() -> System {
    let number = |text: Option<&str>| text.and_then(|t| t.parse().ok()).unwrap_or(0);
    System {
        version: Version::parse(built::VERSION).expect("the version in kernel/Cargo.toml"),
        security: SECURITY_VERSION,
        made: number(option_env!("TOREN_COMMIT_TIME")),
        commit: option_env!("TOREN_COMMIT")
            .and_then(commit)
            .unwrap_or_default(),
        files: Files {
            major: FORMAT_MAJOR,
            minor: FORMAT_MINOR,
            ro_compat: KNOWN_RO_COMPAT,
            incompat: KNOWN_INCOMPAT,
        },
    }
}

/// The main keys, which sign updates.
pub fn keys() -> Vec<PublicKey<'static>> {
    let keys = built::KEYS.iter();
    keys.filter_map(|file| PublicKey::parse(file)).collect()
}
