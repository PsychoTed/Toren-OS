// SPDX-License-Identifier: MIT OR Apache-2.0
//! `linux-runtime`: runs one Linux program in its own process and answers its system calls with
//! the library in `../../linux` (ADR-0017, ADR-0042, docs/COMPATIBILITY.md).
//!
//! The launcher (`linux` in the shell) starts it from a file that it bundles with `../linux-image`,
//! with the personality for Linux and the capabilities `program` (that same file), `input`
//! (a page with what the user types, `linux_image::input`), `wake` (raised when there is more; the
//! runtime raises it too, to wake its own thread that waits for it),
//! `console` (to write to, also with the cursor moved) and `files` (the folder that is the program's `/`,
//! `files.rs`). The arguments are four numbers: where in
//! memory the program's code is, where its own file starts in the bundle, how long that is, and the
//! folder's object number. Then come the program's name and its arguments.
//!
//! The program can overwrite everything here. That gains it nothing: the process has only the
//! capabilities that the launcher gave it (ADR-0017 requirement 10).
//!
//! What it cannot do yet: more than one process, more than 16 threads, signals that arrive while
//! the program computes, and code that was not in the program's file.
#![cfg_attr(target_os = "none", no_std)]
#![cfg_attr(target_os = "none", no_main)]

#[cfg(any(test, target_os = "none"))]
extern crate alloc;

#[cfg(not(target_os = "none"))]
fn main() {}

#[cfg(target_os = "none")]
mod files;
#[cfg(any(test, target_os = "none"))]
#[cfg_attr(not(target_os = "none"), allow(dead_code))]
mod pages;
#[cfg(target_os = "none")]
#[path = "../../tfs-protocol.rs"]
#[allow(dead_code)] // The tree ops only.
mod protocol;
#[cfg(target_os = "none")]
mod target;
#[cfg(any(test, target_os = "none"))]
#[cfg_attr(not(target_os = "none"), allow(dead_code))]
mod text;
