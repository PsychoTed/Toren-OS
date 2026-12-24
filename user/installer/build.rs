// SPDX-License-Identifier: MIT OR Apache-2.0
//! Puts the two images of `make esp-image` into the installer: the EFI system partition's
//! (`TOREN_SELECTOR_IMAGE`) and a system slot's (`TOREN_SYSTEM_IMAGE`). Without them (a plain
//! workspace build, the host tests) the installer gets empty images and refuses to install.

use std::path::PathBuf;

fn main() {
    let out = PathBuf::from(std::env::var("OUT_DIR").expect("OUT_DIR"));
    for (variable, name) in [
        ("TOREN_SELECTOR_IMAGE", "selector.sparse"),
        ("TOREN_SYSTEM_IMAGE", "system.sparse"),
    ] {
        println!("cargo:rerun-if-env-changed={variable}");
        let data = match std::env::var(variable) {
            Ok(path) if !path.is_empty() => {
                println!("cargo:rerun-if-changed={path}");
                std::fs::read(&path).unwrap_or_else(|e| panic!("{variable} {path}: {e}"))
            }
            _ => Vec::new(),
        };
        std::fs::write(out.join(name), data).expect("write the image");
    }
}
