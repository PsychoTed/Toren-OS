// SPDX-License-Identifier: MIT OR Apache-2.0
//! A shortcut to a program (ADR-0082), made here because only the desktop has the programs' pictures. Files writes it to the
//! disk, so that the compositor needs nothing of the user's home.

use libtoren::{Error, OwnedHandle, flags, rights};
use toren_gui_proto::clip::{self, Clip};
use toren_gui_proto::installed::{EDGE, Name};
use toren_gui_proto::shortcut::{self, MOST};

use crate::installed::{Icon, List};
use crate::programs::Program;

/// Where one is mapped while it is written. Nothing else is near.
const AT: u64 = 0x2380_0000;
const PAGE: u64 = 4096;
const _: () = assert!(clip::MOST <= MOST);
const PAGES: u64 = (MOST as u64).div_ceil(PAGE);

/// A memory object, to read, with what the user has copied or cut in a window of Files (ADR-0084).
pub fn of_clip(clip: Option<Clip<'_>>) -> Result<OwnedHandle, Error> {
    write(|bytes| clip::encode(clip, bytes))
}

/// The program's name as a file can have it, and a memory object, to read, with the shortcut.
pub fn make(program: Program, apps: &List) -> Result<(Name, OwnedHandle), Error> {
    let name = crate::picture::file_name(program.name(apps)).ok_or(Error::InvalidArgument)?;
    let id = program.id(apps);
    let none = None::<fn(usize) -> [u8; 4]>;
    let memory = write(|bytes| match program.icon(apps) {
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
    })?;
    Ok((name, memory))
}

/// A memory object, to read, with what `bytes` writes there. It says how long that is, or `None` if it cannot.
fn write(bytes: impl FnOnce(&mut [u8]) -> Option<usize>) -> Result<OwnedHandle, Error> {
    let memory = libtoren::mem_create(PAGES)?;
    let at = libtoren::window(AT);
    // SAFETY: only this thread comes here, and it takes the last one away before it is done.
    unsafe { libtoren::mem_map_object(memory.handle(), at, true) }?;
    // SAFETY: mapped to write, this long, and nobody else has the memory yet.
    let length = bytes(unsafe { core::slice::from_raw_parts_mut(at as *mut u8, MOST) });
    // SAFETY: no reference into it is left.
    unsafe { libtoren::mem_unmap(at, PAGES * PAGE) }?;
    length.ok_or(Error::InvalidArgument)?;
    let readable = rights::READ | rights::MAP;
    memory.handle().derive(readable, flags::TRANSFERABLE)
}
