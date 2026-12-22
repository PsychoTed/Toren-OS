// SPDX-License-Identifier: MIT OR Apache-2.0
//! `linux-runtime`: runs one Linux program in its own process and answers its system calls with
//! the library in `../../linux` (ADR-0017, ADR-0042, docs/COMPATIBILITY.md).
//!
//! The launcher (`linux` in the shell) starts it from a file that it bundles with `../linux-image`,
//! with the personality for Linux and the capabilities `program` (that same file), `input`
//! (a page with what the user types, `linux_image::input`) and `wake` (raised when there is more). The arguments are
//! three numbers: where in memory the program's code is, where its own file starts in the bundle and
//! how long that is. Then come the program's name and its arguments.
//!
//! The program can overwrite everything here. That gains it nothing: the process has only the
//! capabilities that the launcher gave it (ADR-0017 requirement 10).
//!
//! What it cannot do yet: more than one thread or process, signals that arrive while the program
//! computes, code that was not in the program's file, and files other than those the program makes,
//! which are gone when it ends.
#![cfg_attr(target_os = "none", no_std)]
#![cfg_attr(target_os = "none", no_main)]

#[cfg(any(test, target_os = "none"))]
extern crate alloc;

#[cfg(not(target_os = "none"))]
fn main() {}

#[cfg(any(test, target_os = "none"))]
#[cfg_attr(not(target_os = "none"), allow(dead_code))]
mod pages;
#[cfg(target_os = "none")]
mod target;
#[cfg(any(test, target_os = "none"))]
#[cfg_attr(not(target_os = "none"), allow(dead_code))]
mod text;
