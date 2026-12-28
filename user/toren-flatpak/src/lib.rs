// SPDX-License-Identifier: MIT OR Apache-2.0
//! Reads Flatpak repositories such as Flathub (ADR-0065), without a network, files or windows of its own: the caller
//! fetches what [`path`] names and hands the bytes in.
//!
//! The order is always the same, and each step proves the next one:
//!
//! 1. [`Keys::check`]: the index (`summary.idx`) is signed with a key that is part of Toren.
//! 2. [`Index::list`]: the index names the list of apps for a processor by its SHA-256.
//! 3. [`Summary::find`]: the list names each app's commit by its SHA-256.
//! 4. [`Commit`]: names the top folder, which names all others and all files ([`tree::walk`]).
//!
//! What people read about the apps is a file in the list too, and [`Condenser`] makes it short.
//!
//! How the files travel proves nothing and needs no trust: a [`delta`] and a [`LooseFile`] give out an object only if it has
//! the checksum it is asked for by.
//!
//! Everything here is from a stranger until it is checked. Nothing panics on it, and what it can make us allocate has limits.
//! The format was learned from the documentation of OSTree and Flatpak, from the MIT-licensed crate `ostrya`, and from what
//! the tools write. Their own source (LGPL) was not read.
#![cfg_attr(not(test), no_std)]
#![forbid(unsafe_code)]
#![deny(clippy::arithmetic_side_effects, clippy::indexing_slicing)]
#![cfg_attr(test, allow(clippy::arithmetic_side_effects, clippy::indexing_slicing))]

extern crate alloc;

mod catalogue;
pub mod delta;
mod loose;
mod manifest;
mod object;
pub mod path;
mod signature;
mod summary;
pub mod tree;
mod variant;
mod xml;

pub use catalogue::{Condenser, seal, whole};
pub use loose::LooseFile;
pub use manifest::{Manifest, file_arguments};
pub use object::{Checksum, Commit, FileInfo, Kind};
pub use signature::Keys;
pub use summary::{App, Apps, Index, PROCESSOR, Summary, app_id, is_name, unpack};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Error {
    /// Not what the format says.
    Malformed(&'static str),
    /// The content does not have the checksum it was asked for by.
    Checksum,
    /// No signature by a known key.
    Signature,
    /// Right, but something that Toren does not do.
    Unsupported(&'static str),
    /// Larger than any honest one.
    TooLarge,
    /// Not a fault: there is not enough memory to unpack it.
    Memory,
}

pub type Result<T> = core::result::Result<T, Error>;

#[cfg(test)]
mod tests;
