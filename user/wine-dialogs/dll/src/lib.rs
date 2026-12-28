// SPDX-License-Identifier: MIT OR Apache-2.0
//! `comdlg32.dll` for the Windows programs in Wine: where they ask for a file to open or to save, the desktop's own dialog opens
//! instead of Windows'. A program sees nothing of the user's files (ADR-0038), so Windows' dialog would show only its own `C:`.
//! What the user picks in the desktop's dialog, the program gets, and nothing else.
//!
//! Both ways to ask are here: [`classic`], `GetOpenFileName` and `GetSaveFileName`, and [`modern`], `IFileOpenDialog` and
//! `IFileSaveDialog`. `../ask` asks the desktop. What the desktop's dialog cannot do, such as to pick a folder, goes to Wine's own
//! `comdlg32.dll`, which `C:` has as `wcomdlg32.dll`. All other functions go there directly (`exports.txt`).
//!
//! Written from Microsoft's documentation of these functions and interfaces.
#![cfg_attr(windows, no_std)]
#![deny(clippy::arithmetic_side_effects, clippy::indexing_slicing)]
#![cfg_attr(not(windows), forbid(unsafe_code))]

extern crate alloc;

#[cfg(windows)]
mod api;
#[cfg(windows)]
mod ask;
#[cfg(windows)]
mod classic;
#[cfg(windows)]
mod modern;
pub mod text;
