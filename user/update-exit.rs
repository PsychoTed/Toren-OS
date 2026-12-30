// SPDX-License-Identifier: MIT OR Apache-2.0
//! The exit codes of `update-check` (`updater/src/check.rs`) that are not the network's, for it and the shell.

/// This is the latest version.
pub const LATEST: u32 = 0;
/// There is a newer one. The program has written its name, or downloaded it if it was asked to.
pub const NEWER: u32 = 300;
/// The notice is genuine, but too old to say that there is nothing newer.
pub const STALE: u32 = 301;
/// What came is not a notice that may be believed, or the clock is wrong.
pub const UNUSABLE: u32 = 302;
/// This Toren was built without a key for notices.
pub const NO_KEY: u32 = 303;
