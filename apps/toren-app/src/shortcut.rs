// SPDX-License-Identifier: MIT OR Apache-2.0
//! A shortcut that the desktop hands over (ADR-0082): the bytes of the file to make, out of a memory object.

extern crate alloc;

use alloc::vec::Vec;
use libtoren::{Handle, OwnedHandle};
use toren_gui_proto::shortcut::{MOST, Shortcut};

/// Where it is mapped while it is copied: between the fonts (0x2500_0000) and the app library's pictures (0x2800_0000).
const AT: u64 = 0x2600_0000;
const PAGE: u64 = 4096;

/// The shortcut in this memory object, which is closed then. `None` if there is none.
pub fn read(memory: Handle) -> Option<Vec<u8>> {
    let memory = OwnedHandle::from_received(memory);
    let at = libtoren::window(AT);
    // SAFETY: nothing else is ever there, and only the window's thread comes here.
    let pages = unsafe { libtoren::mem_map_object(memory.handle(), at, false) }.ok()?;
    let length = pages.saturating_mul(PAGE).min(MOST as u64) as usize;
    // SAFETY: mapped to read, at least this long. The desktop wrote it before it sent it, and does not again.
    let bytes = unsafe { core::slice::from_raw_parts(at as *const u8, length) };
    let copy = Shortcut::decode(bytes).map(|(_, length)| bytes[..length].to_vec());
    // SAFETY: no reference into it is left.
    let _ = unsafe { libtoren::mem_unmap(at, pages * PAGE) };
    copy
}
