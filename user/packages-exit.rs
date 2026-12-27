// SPDX-License-Identifier: MIT OR Apache-2.0
//! How `packages` tells the shell why it failed: the exit code is one of these, plus a detail in the lower 24 bits.

/// The network or the server. The detail is a code from `toren_net::why` or the network protocol.
pub const SERVER: u32 = 1 << 24;
/// The file service. The detail is its error number.
pub const DISK: u32 = 2 << 24;
pub const REPOSITORY: u32 = 3 << 24;
pub const OLD: u32 = 4 << 24;
pub const UNKNOWN: u32 = 5 << 24;
pub const NOT_INSTALLED: u32 = 6 << 24;
pub const INCOMPLETE: u32 = 7 << 24;
/// The detail is how many MB are missing.
pub const NO_SPACE: u32 = 8 << 24;
/// Nothing was found, or the app was there already.
pub const NOTHING_TO_DO: u32 = 9 << 24;
/// The user stopped it.
pub const STOPPED: u32 = 10 << 24;
/// There is not enough memory.
pub const NO_MEMORY: u32 = 11 << 24;
pub const DETAIL: u32 = (1 << 24) - 1;
