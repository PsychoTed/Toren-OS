// SPDX-License-Identifier: MIT OR Apache-2.0
//! `linux-runtime`: runs one Linux program in its own process and answers its system calls with
//! the library in `../../linux` (ADR-0017, ADR-0042, docs/COMPATIBILITY.md).
//!
//! The launcher (`linux` in the shell) starts it from a file that it bundles with `../linux-image`,
//! with the personality for Linux and the capabilities `program` (that same file), `input`
//! (a page with what the user types, `linux_image::input`), `console` (to write to, also with the cursor moved),
//! `files` (the folder that is the program's `/`, `files.rs`, and up to five more for folders in it,
//! `linux_image::places`), `new-code` (to make code, ADR-0047), `copier` (to copy this
//! process for `fork`, ADR-0050), `service` (what the programs share) and `wake` (raised when something of that or the
//! input changes; the runtime raises it too, to wake its own thread that waits for it). For an installed app that the desktop starts there is also `font-regular`, the system's font (`wine.rs`). The arguments are seven words: where in
//! memory the program's code is, where its own file starts in the bundle, how long that is, the
//! folders' object numbers, whether there is a desktop for windows, the user's language and time zone, and the colours of the desktop or `-`. Then come the program's name and its arguments.
//!
//! The program can overwrite everything here. That gains it nothing: the process has only the
//! capabilities that the launcher gave it (ADR-0017 requirement 10).
//!
//! With the capability `requests` it is that service instead (`target/service.rs`, ADR-0051), an ordinary Toren process. If it has
//! `windows` too, programs can open windows on the desktop (`target/windows.rs`, ADR-0055).
//!
//! What it cannot do yet: more than 16 threads, and memory that processes share.
#![cfg_attr(target_os = "none", no_std)]
#![cfg_attr(target_os = "none", no_main)]

#[cfg(any(test, target_os = "none"))]
extern crate alloc;

#[cfg(not(target_os = "none"))]
fn main() {}

#[cfg(any(test, target_os = "none"))]
#[cfg_attr(not(target_os = "none"), allow(dead_code))]
mod app;
#[cfg(any(test, target_os = "none"))]
#[cfg_attr(not(target_os = "none"), allow(dead_code))]
mod blocks;
#[cfg(target_os = "none")]
mod files;
#[cfg(target_os = "none")]
#[path = "../../graphics-protocol.rs"]
#[allow(dead_code)] // The program's side only.
mod graphics_protocol;
#[cfg(any(test, target_os = "none"))]
#[cfg_attr(not(target_os = "none"), allow(dead_code))]
mod pace;
#[cfg(any(test, target_os = "none"))]
#[cfg_attr(not(target_os = "none"), allow(dead_code))]
mod pages;
#[cfg(any(test, target_os = "none"))]
#[cfg_attr(not(target_os = "none"), allow(dead_code))]
mod picks;
#[cfg(any(test, target_os = "none"))]
#[cfg_attr(not(target_os = "none"), allow(dead_code))]
mod pixels;
#[cfg(target_os = "none")]
#[path = "../../tfs-protocol.rs"]
#[allow(dead_code)] // The tree ops only.
mod protocol;
#[cfg(target_os = "none")]
mod target;
#[cfg(any(test, target_os = "none"))]
#[cfg_attr(not(target_os = "none"), allow(dead_code))]
mod text;
#[cfg(any(test, target_os = "none"))]
#[cfg_attr(not(target_os = "none"), allow(dead_code))]
mod vectors;
#[cfg(any(test, target_os = "none"))]
#[cfg_attr(not(target_os = "none"), allow(dead_code))]
mod wine;
