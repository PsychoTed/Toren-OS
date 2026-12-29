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
// Values from the disk or from a caller are used with checked arithmetic (DOS-229, docs/TESTING.md
// "Checked arithmetic"). An exception is an `#[expect]` with its reason.
#![cfg_attr(not(test), deny(clippy::arithmetic_side_effects))]

extern crate alloc;
#[cfg(feature = "std")]
extern crate std;

// Not gone through yet (#640).
#[allow(clippy::arithmetic_side_effects)]
mod blockset;
#[allow(clippy::arithmetic_side_effects)]
mod cache;
pub mod crypto;
pub mod dev;
pub mod format;
pub mod fs;
mod kdf;
pub mod keys;
pub mod pool;
pub mod space;
// Not gone through yet (#640).
#[allow(clippy::arithmetic_side_effects)]
pub mod tree;
pub mod words;
