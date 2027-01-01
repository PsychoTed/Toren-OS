// SPDX-License-Identifier: MIT OR Apache-2.0
//! Puts the EFI system partition's image of `make esp-image` into the installer (`TOREN_SELECTOR_IMAGE`), and the length and
//! SHA-256 of a system slot's (`TOREN_SYSTEM_IMAGE`), which is a file of its own beside it. Without them (a plain
//! workspace build, the host tests) the installer gets an empty image and refuses to install.

use sha2::{Digest, Sha256};
use std::path::PathBuf;

fn main() {
    let out = PathBuf::from(std::env::var("OUT_DIR").expect("OUT_DIR"));
    for (variable, name) in [
        ("TOREN_SELECTOR_IMAGE", "selector.sparse"),
        ("TOREN_SYSTEM_IMAGE", "system.digest"),
    ] {
        println!("cargo:rerun-if-env-changed={variable}");
        let data = match std::env::var(variable) {
            Ok(path) if !path.is_empty() => {
                println!("cargo:rerun-if-changed={path}");
                std::fs::read(&path).unwrap_or_else(|e| panic!("{variable} {path}: {e}"))
            }
            _ => Vec::new(),
        };
        let data = if name == "system.digest" {
            let mut digest = (data.len() as u64).to_le_bytes().to_vec();
            digest.extend_from_slice(&Sha256::digest(&data));
            digest
        } else {
            data
        };
        std::fs::write(out.join(name), data).expect("write the image");
    }
}
