// SPDX-License-Identifier: MIT OR Apache-2.0
//! The security version of this Toren OS (docs/BOOT.md "Versions"), for whoever makes and checks update files and for
//! the file service, which remembers the highest one that has worked on this computer (ADR-0058).

/// Raise it only when a release closes a serious hole: a Toren with this number never goes back to a lower one, from the
/// moment that it has worked for a minute.
pub const SECURITY_VERSION: u32 = 1;
