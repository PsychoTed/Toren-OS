// SPDX-License-Identifier: MIT OR Apache-2.0

//! Files and pipes in the host's own memory, for hosts that have nothing better: the tests, and
//! programs on Toren until they reach the file service.

#![expect(
    clippy::arithmetic_side_effects,
    reason = "counts of things in memory, and sizes that were checked against the limits here"
)]

mod locks;
mod pipes;
mod tree;

pub use locks::LockTable;
pub use pipes::PipeTable;
pub use tree::Tree;
