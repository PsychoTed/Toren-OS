// SPDX-License-Identifier: MIT OR Apache-2.0
//! acpi-server: runs the firmware's AML in its own process (ADR-0035). See `scan.rs`.
//!
//! On the build host the same code is a corpus tool: `cargo run -p acpi-server -- FILE...`
//! reads `acpidump` text dumps and prints what it finds, then totals. `tools/acpi-corpus.sh`
//! runs it over the public linuxhw/ACPI collection.
#![cfg_attr(target_os = "none", no_std)]
#![cfg_attr(target_os = "none", no_main)]

extern crate alloc;

mod handler;
// Both sides of the protocol live in one file; the server uses its half.
#[allow(dead_code)]
#[path = "../../acpi-protocol.rs"]
mod protocol;
mod scan;

#[cfg(not(target_os = "none"))]
mod host;

#[cfg(not(target_os = "none"))]
fn main() {
    std::process::exit(host::main());
}

#[cfg(target_os = "none")]
#[path = "../../tfs-server/src/heap.rs"]
mod heap;

#[cfg(target_os = "none")]
mod native;
