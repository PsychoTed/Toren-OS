// SPDX-License-Identifier: MIT OR Apache-2.0
//! `disk-manager`: changes the partitions of the computer's disks while Toren runs (ADR-0078, docs/INSTALLER.md, "Disks in the
//! running system"). The kernel starts it when the window for it opens (`apps/disks`), and it ends with that window.
//!
//! The window only says what the person wants (`toren-setup`). What will happen is shown in the view behind Ctrl+Alt+Del
//! (`toren-ask`), which no program can draw or read, together with a code. Nothing is written until that code has been typed
//! there, and then only what was shown: the disk is read again first, and must look as it did.
//!
//! Three threads: one answers the window, one the desktop's view, and one writes.
#![cfg_attr(target_os = "none", no_std)]
#![cfg_attr(target_os = "none", no_main)]

#[cfg(target_os = "none")]
extern crate alloc;

#[cfg(not(target_os = "none"))]
fn main() {}

#[cfg(target_os = "none")]
#[path = "../../gpt.rs"]
#[allow(dead_code)] // shared with the drivers
mod gpt;

#[cfg(target_os = "none")]
#[path = "../../block-protocol.rs"]
#[allow(dead_code)] // shared with the drivers
mod blockproto;

#[cfg(target_os = "none")]
#[path = "../../tfs-server/src/block.rs"]
#[allow(dead_code)] // shared with the file service
mod block;

#[cfg(target_os = "none")]
#[path = "../../volume-label.rs"]
#[allow(dead_code)] // the partition server reads the names
mod volume_label;

#[cfg(target_os = "none")]
#[path = "../../disk-changes.rs"]
#[allow(dead_code)] // the installer repairs tables too
mod disk_changes;

#[cfg(target_os = "none")]
#[path = "../../packages/src/heap.rs"]
mod heap;

#[cfg(target_os = "none")]
#[path = "../../packages/src/lock.rs"]
mod lock;

#[cfg(all(target_os = "none", feature = "test-guard"))]
mod guard;
#[cfg(target_os = "none")]
mod manager;
