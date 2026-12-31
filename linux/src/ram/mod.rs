// SPDX-License-Identifier: MIT OR Apache-2.0

//! What programs share, kept in the host's own memory. On Toren the files are on a disk; the tests have
//! them here too.

#![expect(
    clippy::arithmetic_side_effects,
    reason = "counts of things in memory, and sizes that were checked against the limits here"
)]

mod errands;
mod locks;
mod opens;
mod pairs;
mod pipes;
mod programs;
mod tree;
mod watches;

pub use errands::{Errands, MAX_ERRAND};
pub use locks::LockTable;
pub use opens::OpenFiles;
pub use pairs::PairTable;
pub(crate) use pipes::CAPACITY;
pub use pipes::PipeTable;
pub use programs::ProgramTable;
pub use tree::Tree;
pub use watches::{MOST_WATCHERS, MOST_WATCHES, WatchTable};
