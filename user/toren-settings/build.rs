// SPDX-License-Identifier: MIT OR Apache-2.0
use std::{env, fs, path::Path};

fn main() {
    // All participants in a boot image use the same installed ID list for local validation.
    // The persistent document only ever sees the manifest strings.
    let root = Path::new("../../apps");
    // Every installed app is an explicit workspace member (check-apps.py).
    // Watching the entire root includes apps/target and makes each build
    // invalidate its own inputs, forcing a fresh LTO link per ISO (GUI-156).
    println!("cargo:rerun-if-changed=../../apps/Cargo.toml");
    // check-menu-growth adds temporary manifests outside the workspace.
    println!("cargo:rerun-if-env-changed=TOREN_MENU_TEST_COUNT");
    let mut ids = Vec::new();
    for dir in fs::read_dir(root).unwrap() {
        let path = dir.unwrap().path().join("app.conf");
        if !path.is_file() {
            continue;
        }
        println!("cargo:rerun-if-changed={}", path.display());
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
    let path = Path::new(&env::var_os("OUT_DIR").unwrap()).join("pin_ids.rs");
    fs::write(path, format!("&{ids:?}")).unwrap();
}
