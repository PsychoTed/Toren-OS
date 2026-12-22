// SPDX-License-Identifier: MIT OR Apache-2.0

//! The translation part of Toren's Linux personality (ADR-0017, docs/COMPATIBILITY.md).
//!
//! A Linux program's system calls are answered by [`Process::syscall`] inside the program's own
//! process. Everything the library needs from the outside goes through the [`Host`] trait, so the
//! same code runs on Toren and, for the tests, on an ordinary Linux machine.
//!
//! The library holds no authority. A program can overwrite the memory it lives in, and gains
//! nothing by it: the process has the same capabilities either way.

#![cfg_attr(not(test), no_std)]
#![forbid(unsafe_code)]
// Every number here can come from an untrusted program (#640).
#![cfg_attr(not(test), deny(clippy::arithmetic_side_effects))]

extern crate alloc;
#[cfg(test)]
extern crate self as toren_linux;

mod calls;
mod elf;
mod errno;
mod file_calls;
mod files;
mod host;
mod layout;
mod memory;
mod paths;
mod process;
mod signals;
mod stack;
#[cfg(test)]
#[path = "../tests/host/tree.rs"]
mod tree;

pub use elf::{ElfError, Image, Segment};
pub use errno::Errno;
pub use host::{Clock, Entry, Files, Host, HostError, Kind, Metadata, Node, Protection, Stream};
pub use memory::{AddressSpace, Range};
pub use process::{Config, LoadError, Outcome, Process, Program, Start};
