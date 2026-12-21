// SPDX-License-Identifier: MIT OR Apache-2.0
#[path = "src/pin_capacity.rs"]
mod pin_capacity;
mod pin_dictionary;
use std::{env, fs, path::Path};

fn main() {
    // All participants in a boot image use the same compact IPC dictionary.
    // The persistent document only ever sees the manifest strings.
    let root = Path::new("../../apps");
    println!("cargo:rerun-if-changed={}", root.display());
    let mut ids = Vec::new();
    for dir in fs::read_dir(root).unwrap() {
        let path = dir.unwrap().path().join("app.conf");
        if !path.is_file() {
            continue;
        }
        let text = fs::read_to_string(path).unwrap();
        let id = text
            .lines()
            .filter_map(|line| line.split_once('='))
            .find(|(k, _)| k.trim() == "id")
            .unwrap()
            .1
            .trim();
        assert!(
            (1..=24).contains(&id.len())
                && id
                    .bytes()
                    .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'-')
        );
        ids.push(id.to_owned());
    }
    ids.sort();
    ids.insert(0, "terminal".into());
    pin_dictionary::check(&ids);
    let path = Path::new(&env::var_os("OUT_DIR").unwrap()).join("pin_ids.rs");
    fs::write(path, format!("&{ids:?}")).unwrap();
}
