// SPDX-License-Identifier: MIT OR Apache-2.0
//! `linux <program> [arguments]`: run a boot program that was made for Linux (ADR-0017).
//!
//! The process starts from a bundle of `linux-runtime` and the program (`linux-image`), and gets the
//! same bundle to read as the capability `program`, for the parts that are not code. It gets nothing
//! else.

use super::launch::program_and_args;
use super::{NORMAL, RED, Shell};
use crate::text::Msg;
use core::fmt::Write;
use libtoren::{
    Error, Handle, KILL_ON_CLOSE, LINUX, OwnedHandle, SpawnGrant, launch, mem_create, mem_map,
    mem_map_object, mem_unmap, process_spawn_as, random_fill, rights, window,
};
use linux_image::{Bundle, BundleError, PAGE, bundle};

macro_rules! out {
    ($s:expr, $($arg:tt)*) => {{ let _ = write!($s.out, $($arg)*); }};
}

const RUNTIME: &str = "linux-runtime";
/// Offsets in the mapping window, further apart than the largest memory object.
const RUNTIME_AT: u64 = 0x10_0000_0000;
const PROGRAM_AT: u64 = 0x11_0000_0000;
const BUNDLE_AT: u64 = 0x12_0000_0000;
const HEADER_AT: u64 = 0x13_0000_0000;
/// The longest arguments for the runtime, as long as a line can be and three numbers.
const ARGUMENTS: usize = crate::line::LINE_MAX + 60;

enum Failed {
    Toren(Error),
    Program(BundleError),
}

impl From<Error> for Failed {
    fn from(e: Error) -> Self {
        Failed::Toren(e)
    }
}

/// Mapped pages of this process, until this is dropped.
struct Mapping {
    at: u64,
    len: u64,
}

impl Mapping {
    fn object(object: Handle, offset: u64, writable: bool) -> Result<Mapping, Error> {
        let at = window(offset);
        // SAFETY: only this file uses these places in the window, one command at a time, and they
        // are further apart than an object is long.
        let pages = unsafe { mem_map_object(object, at, writable)? };
        let len = pages.checked_mul(PAGE).ok_or(Error::InvalidArgument)?;
        Ok(Mapping { at, len })
    }

    fn page(offset: u64) -> Result<Mapping, Error> {
        let at = window(offset);
        // SAFETY: as above.
        unsafe { mem_map(at, PAGE, 1)? };
        Ok(Mapping { at, len: PAGE })
    }

    fn bytes(&self, len: u64) -> Result<&[u8], Error> {
        if len > self.len {
            return Err(Error::InvalidArgument);
        }
        // SAFETY: mapped as long as `self`, and only `bytes_mut` writes to it. The kernel made the
        // object for this process, which has not given it to anybody yet.
        Ok(unsafe { core::slice::from_raw_parts(self.at as *const u8, len as usize) })
    }

    /// Of a writable mapping.
    fn bytes_mut(&mut self) -> &mut [u8] {
        // SAFETY: as above, and `self` is borrowed for writing.
        unsafe { core::slice::from_raw_parts_mut(self.at as *mut u8, self.len as usize) }
    }
}

impl Drop for Mapping {
    fn drop(&mut self) {
        // SAFETY: the references to it cannot live longer than `self`.
        let _ = unsafe { mem_unmap(self.at, self.len) };
    }
}

/// A fixed buffer for the arguments.
struct Arguments {
    bytes: [u8; ARGUMENTS],
    len: usize,
}

impl Write for Arguments {
    fn write_str(&mut self, s: &str) -> core::fmt::Result {
        let end = self.len + s.len();
        let room = self.bytes.get_mut(self.len..end).ok_or(core::fmt::Error)?;
        room.copy_from_slice(s.as_bytes());
        self.len = end;
        Ok(())
    }
}

/// Bundle the two files.
fn make_bundle(
    runtime: (Handle, u64),
    program: (Handle, u64),
) -> Result<(OwnedHandle, Bundle), Failed> {
    let mut random = [0; 16];
    random_fill(&mut random)?;
    let random = u128::from_le_bytes(random);
    let random = [random as u64, (random >> 64) as u64];

    let runtime_map = Mapping::object(runtime.0, RUNTIME_AT, false)?;
    let program_map = Mapping::object(program.0, PROGRAM_AT, false)?;
    let (runtime, program) = (runtime_map.bytes(runtime.1)?, program_map.bytes(program.1)?);
    let mut header = Mapping::page(HEADER_AT)?;
    let page = header.bytes_mut();
    let page = page.first_chunk_mut().ok_or(Error::InvalidArgument)?;
    let plan = bundle(runtime, program, random, page).map_err(Failed::Program)?;

    let object = mem_create(plan.len.div_ceil(PAGE))?;
    let mut out = Mapping::object(object.handle(), BUNDLE_AT, true)?;
    let parts: [(u64, &[u8]); 3] = [
        (0, page),
        (plan.runtime_at, runtime),
        (plan.program_at, program),
    ];
    for (at, data) in parts {
        let room = out.bytes_mut().get_mut(at as usize..);
        let room = room.and_then(|r| r.get_mut(..data.len()));
        room.ok_or(Error::InvalidArgument)?.copy_from_slice(data);
    }
    Ok((object, plan))
}

impl Shell {
    pub(super) fn linux(&mut self, args: &str) {
        let Some(launcher) = self.launcher() else {
            return;
        };
        let programs = self.programs(launcher);
        let (name, rest) = program_and_args(args.trim());
        if name.is_empty() {
            let (usage, program) = (self.t(Msg::Usage), self.t(Msg::ArgProgram));
            out!(self, "{usage} linux {program}\n");
            return;
        }
        if !self.known(&programs, &[RUNTIME, name]) {
            return;
        }
        let name = programs.find(name).unwrap_or(name);
        self.out.flush();
        match self.start_linux(launcher, name, rest) {
            Ok(child) => self.wait_child(child),
            Err(e) => {
                let text = self.t(Msg::LinuxFailed);
                let _ = match e {
                    Failed::Toren(e) => writeln!(self.out, "{RED}{text}: {e:?}{NORMAL}"),
                    Failed::Program(e) => writeln!(self.out, "{RED}{text}: {e:?}{NORMAL}"),
                };
            }
        }
    }

    fn start_linux(
        &mut self,
        launcher: Handle,
        name: &str,
        args: &str,
    ) -> Result<OwnedHandle, Failed> {
        let spawner = self.spawner.ok_or(Error::CapDenied)?;
        let (runtime, runtime_len) = launch::image(launcher, RUNTIME)?;
        let (program, len) = launch::image(launcher, name)?;
        let (image, plan) = make_bundle((runtime.handle(), runtime_len), (program.handle(), len))?;
        let mut line = Arguments {
            bytes: [0; ARGUMENTS],
            len: 0,
        };
        let (base, at) = (plan.program_base, plan.program_at);
        write!(line, "{base:x} {at:x} {len:x} {name} {args}")
            .map_err(|_| Error::InvalidArgument)?;
        let line = core::str::from_utf8(&line.bytes[..line.len]).unwrap_or_default();
        let grants = [SpawnGrant {
            name: "program",
            handle: image.handle(),
            rights: rights::READ | rights::MAP,
            flags: 0,
        }];
        let image = image.handle();
        Ok(process_spawn_as(
            LINUX,
            spawner,
            image,
            plan.len,
            KILL_ON_CLOSE,
            &grants,
            line,
        )?)
    }
}
