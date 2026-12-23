// SPDX-License-Identifier: MIT OR Apache-2.0
//! TFS, Toren File System (called DFS before the project was renamed to Toren OS).
//!
//! Developed as a separate library (ADR-0010) and tested on Linux before it is integrated into
//! Toren OS (v0.8). The core is `no_std` + `alloc`; the `std` feature adds what is only needed on
//! the host (e.g. `std::error::Error`).
//!
//! Status: format v0 (draft, not frozen). See `docs/TFS_FORMAT.md`.

#![no_std]
#![forbid(unsafe_code)]
#![deny(missing_docs)]

extern crate alloc;
#[cfg(feature = "std")]
extern crate std;

mod cache;
pub mod crypto;
pub mod dev;
pub mod format;
pub mod fs;
pub mod keys;
pub mod pool;
pub mod space;
pub mod tree;
pub mod words;
