// SPDX-License-Identifier: MIT OR Apache-2.0
//! DFS, Disruption File System.
//!
//! Utvecklas som separat bibliotek (ADR-0010) och testas på Linux innan det integreras i
//! Disruption OS (v0.8). Kärnan är `no_std` + `alloc`; funktionen `std` lägger till sådant som
//! bara behövs på värden (t.ex. `std::error::Error`).
//!
//! Status: format v0 (utkast, inte fryst). Bara diskstrukturernas kodning och avkodning finns.
//! Se `docs/DFS_FORMAT.md`.

#![no_std]
#![forbid(unsafe_code)]
#![deny(missing_docs)]

extern crate alloc;
#[cfg(feature = "std")]
extern crate std;

pub mod dev;
pub mod format;
pub mod fs;
pub mod pool;
pub mod space;
pub mod tree;
