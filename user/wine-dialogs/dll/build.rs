// SPDX-License-Identifier: MIT OR Apache-2.0
//! The functions that go to Wine's own library directly.

fn main() {
    println!("cargo:rerun-if-changed=exports.txt");
    for name in include_str!("exports.txt").lines() {
        println!("cargo:rustc-cdylib-link-arg=/EXPORT:{name}=wcomdlg32.{name}");
    }
}
