// SPDX-License-Identifier: MIT OR Apache-2.0
#![cfg_attr(target_os = "none", no_std)]
#![cfg_attr(target_os = "none", no_main)]

#[cfg(not(target_os = "none"))]
fn main() {}

#[cfg(target_os = "none")]
const FIRST_FRAME: u64 = 17;

#[cfg(target_os = "none")]
#[path = "../client.rs"]
mod client;
