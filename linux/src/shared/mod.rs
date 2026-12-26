// SPDX-License-Identifier: MIT OR Apache-2.0

//! What Linux programs share after `fork`: open files, pipes, sockets, locks and each other.
//!
//! Each program has the library, and with it all that is its own, in its own process. The rest is in one
//! [`Group`]. A host puts it where all its programs can reach it (on Toren in a service), and gives each
//! program a [`Member`], which turns what the library asks the host into messages for the group.

mod confined;
mod group;
mod member;
mod memory;
mod servers;
#[cfg(test)]
mod tests;
mod told;
mod wire;

pub use crate::system_files::{add_entry, enter, is_system};
pub use group::{BadRequest, Group, HasOpenFiles};
pub use member::{Channel, Member};
pub use memory::{Memory, is_in_memory};
pub use servers::{FromProgram, SentFile, Served};
pub use wire::FileAccess;
