// SPDX-License-Identifier: MIT OR Apache-2.0
//! The sound service (ADR-0071, docs/SOUND.md): mixes what the programs play, sets the volume, and gives the result to
//! whatever has the sound controller.
//!
//! It has no device, no files, no network and no heap, and can only read the settings.

#![cfg_attr(target_os = "none", no_std)]
#![cfg_attr(target_os = "none", no_main)]

#[cfg(not(target_os = "none"))]
fn main() {}

#[cfg(any(test, target_os = "none"))]
mod mixer;
#[cfg(any(test, target_os = "none"))]
#[path = "../../sound-protocol.rs"]
#[allow(dead_code)] // shared with the programs
mod protocol;
#[cfg(any(test, target_os = "none"))]
#[path = "../../sound-ring.rs"]
#[allow(dead_code)] // shared with the programs
mod ring;
#[cfg(target_os = "none")]
mod server;
#[cfg(any(test, target_os = "none"))]
mod silent;
#[cfg(test)]
mod tests;

#[cfg(target_os = "none")]
libtoren::entry!(server::run);
