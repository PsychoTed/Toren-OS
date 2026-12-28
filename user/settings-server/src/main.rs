// SPDX-License-Identifier: MIT OR Apache-2.0
#![cfg_attr(target_os = "none", no_std)]
#![cfg_attr(target_os = "none", no_main)]

#[cfg(not(target_os = "none"))]
fn main() {}

#[cfg(target_os = "none")]
mod boot;
#[cfg(any(test, target_os = "none"))]
mod document;
#[cfg(target_os = "none")]
mod server;
#[cfg(any(test, target_os = "none"))]
mod theme;
#[cfg(any(test, target_os = "none"))]
mod trial;

#[cfg(target_os = "none")]
libtoren::entry!(server::run);
