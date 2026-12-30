// SPDX-License-Identifier: MIT OR Apache-2.0

//! What Linux programs share after `fork`: open files, pipes, sockets, locks and each other.
//!
//! Each program has the library, and with it all that is its own, in its own process. The rest is in one
//! [`Group`]. A host puts it where all its programs can reach it (on Toren in a service), and gives each
//! program a [`Member`], which turns what the library asks the host into messages for the group.

mod cards;
mod confined;
mod direct;
mod folders;
mod group;
mod member;
mod memory;
pub mod ring;
mod servers;
#[cfg(test)]
mod tests;
mod told;
mod wire;

use crate::system_files;
use crate::{Entry, Node};
use alloc::vec::Vec;

pub use crate::system_files::is_system;
pub use cards::{CARD_STEP, Connection as CardConnection, Graphics, ShownArea};
pub use direct::MAX_DIRECT;
pub(crate) use folders::{is_card, over};
pub use group::{BadRequest, Group, HasOpenFiles, MAX_SENT};
pub use member::{Channel, Direct, Member};
pub use memory::{Memory, is_in_memory};
pub use ring::Left;
pub use servers::{FromProgram, SentFile, Served};
pub use wire::FileAccess;

/// Whether the group has this node, and not the host.
pub fn is_of_group(node: Node) -> bool {
    is_in_memory(node) || is_system(node)
}

/// What the group has in the root folder instead of the host's files: `/proc`, `/run`, `/dev` and `/sys`, if `name` in `folder` means
/// one of them. `root` is the root folder.
pub fn enter(root: Node, folder: Node, name: &[u8]) -> Option<Node> {
    system_files::enter(root, folder, name).or_else(|| folders::enter(root, folder, name))
}

/// Add them to what is in `folder`, instead of files with those names.
pub fn add_entries(root: Node, folder: Node, entries: &mut Vec<Entry>) {
    system_files::add_entry(root, folder, entries);
    folders::add_entries(root, folder, entries);
}
