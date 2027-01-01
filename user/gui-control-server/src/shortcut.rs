// SPDX-License-Identifier: MIT OR Apache-2.0
//! A shortcut to a program (ADR-0082), made here because only the desktop has the programs' pictures. Files writes it to the
//! disk, so that the compositor needs nothing of the user's home.

use libtoren::{Error, OwnedHandle, flags, rights};
use toren_gui_proto::installed::{EDGE, Name};
use toren_gui_proto::shortcut::{self, MOST};

use crate::installed::{Icon, List};
use crate::programs::Program;

/// Where one is mapped while it is written. Nothing else is near.
const AT: u64 = 0x2380_0000;
const PAGE: u64 = 4096;
const PAGES: u64 = (MOST as u64).div_ceil(PAGE);

/// The program's name as a file can have it, and a memory object, to read, with the shortcut.
pub fn make(program: Program, apps: &List) -> Result<(Name, OwnedHandle), Error> {
    let name = crate::picture::file_name(program.name(apps)).ok_or(Error::InvalidArgument)?;
    let memory = libtoren::mem_create(PAGES)?;
    let at = libtoren::window(AT);
    // SAFETY: only this thread comes here, and it takes the last one away before it is done.
    unsafe { libtoren::mem_map_object(memory.handle(), at, true) }?;
    // SAFETY: mapped to write, this long, and nobody else has the memory yet.
    let bytes = unsafe { core::slice::from_raw_parts_mut(at as *mut u8, MOST) };
    let id = program.id(apps);
    let none = None::<fn(usize) -> [u8; 4]>;
    let length = match program.icon(apps) {
        Icon::At(number) => {
            let picture = crate::installed_worker::picture(number);
            shortcut::encode(id, Some(|at: usize| picture[at]), bytes)
        }
        Icon::Own(app) => {
            let mask = crate::apps::dock_mask(Some(app.into()));
            let pixel = |at: usize| crate::picture::own(mask, (at % EDGE, at / EDGE));
            shortcut::encode(id, Some(pixel), bytes)
        }
        Icon::Unknown | Icon::Missing => shortcut::encode(id, none, bytes),
    };
    // SAFETY: no reference into it is left.
    unsafe { libtoren::mem_unmap(at, PAGES * PAGE) }?;
    length.ok_or(Error::InvalidArgument)?;
    let readable = rights::READ | rights::MAP;
    let memory = memory.handle().derive(readable, flags::TRANSFERABLE)?;
    Ok((name, memory))
}
