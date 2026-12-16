// SPDX-License-Identifier: MIT OR Apache-2.0
//! Puts the ESP image (`make esp-image`, `TOREN_ESP_IMAGE`) into the installer. Without it (a
//! plain workspace build, the host tests) the installer gets an empty image and refuses to
//! install.

use std::path::PathBuf;

fn main() {
    println!("cargo:rerun-if-env-changed=TOREN_ESP_IMAGE");
    let out = PathBuf::from(std::env::var("OUT_DIR").expect("OUT_DIR")).join("esp.sparse");
    let data = match std::env::var("TOREN_ESP_IMAGE") {
        Ok(path) if !path.is_empty() => {
            println!("cargo:rerun-if-changed={path}");
            std::fs::read(&path).unwrap_or_else(|e| panic!("TOREN_ESP_IMAGE {path}: {e}"))
        }
        _ => Vec::new(),
    };
    std::fs::write(out, data).expect("write the ESP image");
}
