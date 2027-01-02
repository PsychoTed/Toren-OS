// SPDX-License-Identifier: MIT OR Apache-2.0
//! `driver-service`: fetches the driver packages that the system lists for a device of this computer, and has the kernel start them
//! (ADR-0071, section 3; docs/DRIVER_VM.md, "Driver packages").
//!
//! The kernel starts it with the desktop, if there is such a device and a disk to keep the files on, with:
//! * `drivers`: RECEIVE on the endpoint where the desktop and the app Settings ask (`toren_gui_proto::drivers`);
//! * `driver-packages`: the right to start what the system lists, and nothing else;
//! * `tfs`: a way to the file service that leads to `/system/drivers` only;
//! * `net`: the internet, and not the home network.
//!
//! Nothing that it fetches has to be believed: the kernel copies the files and checks the copy against the system's signed list. This
//! program checks them too, so that a wrong file is not kept.
#![cfg_attr(target_os = "none", no_std)]
#![cfg_attr(target_os = "none", no_main)]

#[cfg(any(target_os = "none", test))]
extern crate alloc;

#[cfg(target_os = "none")]
#[path = "../../packages/src/disk.rs"]
mod disk;
#[cfg(target_os = "none")]
#[path = "../../packages/src/files.rs"]
#[allow(dead_code)] // `open` is for the package service.
mod files;
#[cfg(target_os = "none")]
#[path = "../../packages/src/heap.rs"]
mod heap;
#[cfg(target_os = "none")]
#[path = "../../packages/src/lock.rs"]
mod lock;
#[cfg(any(target_os = "none", test))]
mod needed;
#[cfg(target_os = "none")]
#[path = "../../tfs-protocol.rs"]
#[allow(dead_code)] // Only the tree ops and how to get there are needed.
mod protocol;
#[cfg(target_os = "none")]
mod service;
#[cfg(any(target_os = "none", test))]
mod store;

#[cfg(not(target_os = "none"))]
fn main() {}
