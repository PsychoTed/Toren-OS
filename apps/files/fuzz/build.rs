// SPDX-License-Identifier: MIT OR Apache-2.0
//! The message IDs of the app, as its own build script makes them.

fn main() {
    println!("cargo:rerun-if-changed=../i18n/en.ftl");
    let english = std::fs::read_to_string("../i18n/en.ftl").unwrap();
    let ids = toren_i18n::ids_rs(&english).unwrap();
    let out = std::env::var_os("OUT_DIR").unwrap();
    std::fs::write(std::path::Path::new(&out).join("ids.rs"), ids).unwrap();
}
