// SPDX-License-Identifier: MIT OR Apache-2.0
//! Message IDs as Rust constants from `i18n/en.ftl` (ADR-0033 section 6),
//! and a syntax check of every translation.

use std::{env, fs, path::Path};

fn main() {
    let mut english = None;
    for language in ["en", "sv", "de", "fr"] {
        let path = format!("../install-toren/i18n/{language}.ftl");
        println!("cargo:rerun-if-changed={path}");
        let source = fs::read_to_string(&path).unwrap();
        if let Err(error) = toren_i18n::Bundle::parse(language, &source) {
            panic!("{path}: {error:?}");
        }
        if language == "en" {
            english = Some(source);
        }
    }
    let ids = toren_i18n::ids_rs(&english.unwrap()).unwrap();
    let out = env::var_os("OUT_DIR").unwrap();
    fs::write(Path::new(&out).join("ids.rs"), ids).unwrap();
}
