// SPDX-License-Identifier: MIT OR Apache-2.0
//! What this version of Toren OS is, and the public keys it trusts for update files: every
//! `keys/*.pub`, and with the feature `test-key` the file that TOREN_UPDATE_TEST_KEY names.

use std::fmt::Write;
use std::path::{Path, PathBuf};

fn main() {
    let here = PathBuf::from(std::env::var("CARGO_MANIFEST_DIR").expect("CARGO_MANIFEST_DIR"));
    let mut code = String::new();

    let kernel = here.join("../../kernel/Cargo.toml");
    println!("cargo:rerun-if-changed={}", kernel.display());
    let text = std::fs::read_to_string(&kernel).expect("kernel/Cargo.toml");
    let version = text
        .lines()
        .find_map(|line| line.strip_prefix("version = \"")?.strip_suffix('"'))
        .expect("the version in kernel/Cargo.toml");
    writeln!(code, "pub const VERSION: &str = {version:?};").expect("a string");

    let folder = here.join("keys");
    println!("cargo:rerun-if-changed={}", folder.display());
    println!("cargo:rerun-if-env-changed=TOREN_UPDATE_TEST_KEY");
    let mut keys: Vec<PathBuf> = std::fs::read_dir(&folder)
        .expect("keys/")
        .map(|entry| entry.expect("keys/").path())
        .filter(|path| path.extension().is_some_and(|e| e == "pub"))
        .collect();
    keys.sort();
    if std::env::var_os("CARGO_FEATURE_TEST_KEY").is_some() {
        let test = std::env::var("TOREN_UPDATE_TEST_KEY").unwrap_or_default();
        keys.extend((!test.is_empty()).then(|| Path::new(&test).to_path_buf()));
    }
    code.push_str("pub static KEYS: &[&[u8]] = &[");
    for key in &keys {
        println!("cargo:rerun-if-changed={}", key.display());
        write!(code, "include_bytes!({key:?}), ").expect("a string");
    }
    code.push_str("];\n");
    let out = PathBuf::from(std::env::var("OUT_DIR").expect("OUT_DIR"));
    std::fs::write(out.join("built.rs"), code).expect("built.rs");
}
