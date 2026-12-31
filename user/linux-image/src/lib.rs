// SPDX-License-Identifier: MIT OR Apache-2.0
//! Puts a Linux program and the runtime that answers its system calls (`../linux-runtime`) into
//! one ELF file for `process_spawn` (ADR-0017, ADR-0042).
//!
//! Code that comes later, such as libraries, the runtime maps itself (ADR-0047). The bundle has the
//! runtime's segments, and only the executable ones of the program: the runtime maps the others too,
//! from the program file. The kernel sees an ordinary file with fixed addresses, and starts it in the runtime.
//!
//! Nothing here is trusted. The kernel checks the bundle like every other file.
#![no_std]
#![forbid(unsafe_code)]
#![cfg_attr(not(test), deny(clippy::arithmetic_side_effects))]

#[cfg(test)]
extern crate alloc;

pub mod input;
pub mod places;
pub mod starter;
pub mod x_server;

use core::ops::Range;

pub const PAGE: u64 = 4096;
const EHDR: usize = 64;
const PHDR: usize = 56;
/// What the kernel takes (`process::MAX_SEGMENTS`).
const MAX_SEGMENTS: usize = 16;
const PT_LOAD: u32 = 1;
const PT_INTERP: u32 = 3;
const PF_X: u32 = 1;
const ET_EXEC: u16 = 2;
const ET_DYN: u16 = 3;

/// Where a program that can run anywhere goes.
pub const PROGRAM_REGION: Range<u64> = 0x4000_0000_0000..0x5000_0000_0000;
/// Where the runtime goes. Not higher: Windows libraries are made for addresses below 0x7000_0000_0000.
pub const RUNTIME_REGION: Range<u64> = PROGRAM_REGION.end..0x6000_0000_0000;
/// The addresses that a Linux program may use, except for the runtime's. As on Linux, the last page
/// is not one of them.
pub const PROGRAM_SPACE: Range<u64> = 0x1_0000..0x7fff_ffff_f000;

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum BundleError {
    /// Not an ELF program for x86-64, or damaged.
    Invalid,
    /// The program wants addresses that it cannot have.
    Address,
    /// Too many segments.
    Segments,
}

/// Where the parts are in the bundle: the header page, the runtime's file and the program's file,
/// with zeroes in between.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct Bundle {
    pub runtime_at: u64,
    pub program_at: u64,
    pub len: u64,
    /// What to add to the addresses in the program's file.
    pub program_base: u64,
}

struct Segment {
    flags: u32,
    offset: u64,
    address: u64,
    file_size: u64,
    size: u64,
}

struct Elf<'a> {
    movable: bool,
    entry: u64,
    table: &'a [u8],
}

fn field<const N: usize>(bytes: &[u8], at: usize) -> Option<[u8; N]> {
    bytes.get(at..)?.first_chunk().copied()
}

fn u16_at(bytes: &[u8], at: usize) -> Option<u16> {
    field(bytes, at).map(u16::from_le_bytes)
}

fn u32_at(bytes: &[u8], at: usize) -> Option<u32> {
    field(bytes, at).map(u32::from_le_bytes)
}

fn u64_at(bytes: &[u8], at: usize) -> Option<u64> {
    field(bytes, at).map(u64::from_le_bytes)
}

impl<'a> Elf<'a> {
    fn parse(file: &'a [u8]) -> Option<Elf<'a>> {
        // 64-bit, little-endian, x86-64.
        if !file.starts_with(b"\x7fELF\x02\x01\x01") || u16_at(file, 18)? != 62 {
            return None;
        }
        let movable = match u16_at(file, 16)? {
            ET_EXEC => false,
            ET_DYN => true,
            _ => return None,
        };
        let start = usize::try_from(u64_at(file, 32)?).ok()?;
        let len = usize::from(u16_at(file, 56)?).checked_mul(PHDR)?;
        if usize::from(u16_at(file, 54)?) != PHDR {
            return None;
        }
        Some(Elf {
            movable,
            entry: u64_at(file, 24)?,
            table: file.get(start..start.checked_add(len)?)?,
        })
    }

    /// The segments that are loaded.
    fn segments(&self) -> impl Iterator<Item = Segment> {
        self.table.as_chunks::<PHDR>().0.iter().filter_map(|h| {
            let segment = Segment {
                flags: u32_at(h, 4)?,
                offset: u64_at(h, 8)?,
                address: u64_at(h, 16)?,
                file_size: u64_at(h, 32)?,
                size: u64_at(h, 40)?,
            };
            (u32_at(h, 0)? == PT_LOAD && segment.size != 0).then_some(segment)
        })
    }

    /// The first address after all segments.
    fn end(&self) -> Option<u64> {
        self.segments().try_fold(0, |end: u64, s| {
            Some(end.max(s.address.checked_add(s.size)?))
        })
    }

    /// A random base in `region` where all segments fit.
    fn place(&self, region: Range<u64>, random: u64) -> Option<u64> {
        let room = region.end.checked_sub(region.start)?;
        let places = room
            .checked_sub(self.end()?)?
            .checked_div(PAGE)?
            .checked_add(1)?;
        let offset = random.checked_rem(places)?.checked_mul(PAGE)?;
        region.start.checked_add(offset)
    }
}

/// Whether the program needs another one from the disk to start: the loader, which then looks for libraries. `None`: it is no
/// program for Linux on x86-64.
pub fn needs_loader(file: &[u8]) -> Option<bool> {
    let headers = Elf::parse(file)?.table.as_chunks::<PHDR>().0;
    Some(headers.iter().any(|h| u32_at(h, 0) == Some(PT_INTERP)))
}

/// The page after `len` bytes.
fn round_up(len: u64) -> Option<u64> {
    len.checked_next_multiple_of(PAGE)
}

struct Header<'a> {
    bytes: &'a mut [u8],
    count: u16,
}

impl Header<'_> {
    fn put(&mut self, at: usize, value: &[u8]) -> Option<()> {
        let end = at.checked_add(value.len())?;
        self.bytes.get_mut(at..end)?.copy_from_slice(value);
        Some(())
    }

    /// `None` if there are too many.
    fn segment(&mut self, s: &Segment) -> Option<()> {
        let index = usize::from(self.count);
        if index >= MAX_SEGMENTS {
            return None;
        }
        self.count = self.count.checked_add(1)?;
        let at = index.checked_mul(PHDR)?.checked_add(EHDR)?;
        let kind = u64::from(PT_LOAD) | u64::from(s.flags) << 32;
        let fields = [
            kind,
            s.offset,
            s.address,
            s.address,
            s.file_size,
            s.size,
            PAGE,
        ];
        for (n, value) in fields.iter().enumerate() {
            self.put(at.checked_add(n.checked_mul(8)?)?, &value.to_le_bytes())?;
        }
        Some(())
    }
}

/// Plan the bundle of `runtime` and `program` and write its first page. The caller puts the two
/// files where the answer says. `random` decides where in memory everything goes.
pub fn bundle(
    runtime: &[u8],
    program: &[u8],
    random: [u64; 2],
    page: &mut [u8; PAGE as usize],
) -> Result<Bundle, BundleError> {
    use BundleError::{Address, Invalid, Segments};
    let (runtime_len, program_len) = (runtime.len() as u64, program.len() as u64);
    let runtime = Elf::parse(runtime).filter(|e| e.movable).ok_or(Invalid)?;
    let program = Elf::parse(program).ok_or(Invalid)?;
    let [for_runtime, for_program] = random;
    let runtime_base = runtime.place(RUNTIME_REGION, for_runtime).ok_or(Address)?;
    let program_base = if program.movable {
        program.place(PROGRAM_REGION, for_program).ok_or(Address)?
    } else {
        0
    };

    let runtime_at = PAGE;
    let program_at = round_up(runtime_len)
        .and_then(|len| len.checked_add(runtime_at))
        .ok_or(Invalid)?;
    let len = program_at.checked_add(program_len).ok_or(Invalid)?;

    page.fill(0);
    let mut header = Header {
        bytes: page,
        count: 0,
    };
    let runtime_parts = runtime.segments().map(|s| (s, runtime_base, runtime_at));
    let program_parts = program
        .segments()
        .filter(|s| s.flags & PF_X != 0)
        .map(|s| (s, program_base, program_at));
    for (n, (mut s, base, at)) in runtime_parts.chain(program_parts).enumerate() {
        s.address = s.address.checked_add(base).ok_or(Address)?;
        s.offset = s.offset.checked_add(at).ok_or(Invalid)?;
        let end = s.address.checked_add(s.size).ok_or(Address)?;
        let own = n < runtime.segments().count();
        if !own && (s.address < PROGRAM_SPACE.start || end > RUNTIME_REGION.start) {
            return Err(Address);
        }
        header.segment(&s).ok_or(Segments)?;
    }

    let entry = runtime.entry.checked_add(runtime_base).ok_or(Invalid)?;
    let count = header.count;
    let fields: [(usize, &[u8]); 9] = [
        (0, b"\x7fELF\x02\x01\x01"),
        (16, &ET_EXEC.to_le_bytes()),
        (18, &62u16.to_le_bytes()),
        (20, &1u32.to_le_bytes()),
        (24, &entry.to_le_bytes()),
        (32, &(EHDR as u64).to_le_bytes()),
        (52, &(EHDR as u16).to_le_bytes()),
        (54, &(PHDR as u16).to_le_bytes()),
        (56, &count.to_le_bytes()),
    ];
    for (at, value) in fields {
        header.put(at, value).ok_or(Invalid)?;
    }
    Ok(Bundle {
        runtime_at,
        program_at,
        len,
        program_base,
    })
}

#[cfg(test)]
mod tests {
    extern crate std;
    use super::*;
    use std::vec;
    use std::vec::Vec;

    /// Flags, file offset, address, bytes in the file and in memory.
    type Load = (u32, u64, u64, u64, u64);

    fn elf(kind: u16, entry: u64, loads: &[Load]) -> Vec<u8> {
        let mut file = vec![0; 3 * PAGE as usize + 100];
        file[..7].copy_from_slice(b"\x7fELF\x02\x01\x01");
        file[16..18].copy_from_slice(&kind.to_le_bytes());
        file[18..20].copy_from_slice(&62u16.to_le_bytes());
        file[24..32].copy_from_slice(&entry.to_le_bytes());
        file[32..40].copy_from_slice(&64u64.to_le_bytes());
        file[54..56].copy_from_slice(&56u16.to_le_bytes());
        file[56..58].copy_from_slice(&(loads.len() as u16).to_le_bytes());
        for (at, l) in (64..).step_by(PHDR).zip(loads) {
            for (n, v) in [1 | u64::from(l.0) << 32, l.1, l.2, l.2, l.3, l.4, PAGE]
                .into_iter()
                .enumerate()
            {
                file[at + n * 8..at + n * 8 + 8].copy_from_slice(&v.to_le_bytes());
            }
        }
        file
    }

    fn runtime() -> Vec<u8> {
        elf(
            ET_DYN,
            0x1010,
            &[
                (4, 0, 0, 500, 500),
                (5, 0x1000, 0x1000, 100, 100),
                (6, 0x2000, 0x2000, 16, 0x5000),
            ],
        )
    }

    fn parts(page: &[u8]) -> Vec<Load> {
        let elf = Elf::parse(page).expect("a program");
        assert!(!elf.movable);
        elf.segments()
            .map(|s| (s.flags, s.offset, s.address, s.file_size, s.size))
            .collect()
    }

    #[test]
    fn a_program_that_names_a_loader_needs_it() {
        let mut file = runtime();
        assert_eq!(needs_loader(&file), Some(false));
        file[64 + 2 * PHDR] = PT_INTERP as u8;
        assert_eq!(needs_loader(&file), Some(true));
        assert_eq!(needs_loader(&file[..100]), None);
        assert_eq!(needs_loader(b"#!/bin/sh\n"), None);
    }

    #[test]
    fn only_the_code_of_the_program_is_in_the_bundle() {
        let program = elf(
            ET_EXEC,
            0x40_1000,
            &[
                (4, 0, 0x40_0000, 300, 300),
                (5, 0x1000, 0x40_1000, 200, 200),
                (6, 0x2000, 0x40_2000, 10, 9000),
            ],
        );
        let mut page = [0xff; PAGE as usize];
        let b = bundle(&runtime(), &program, [5, 7], &mut page).unwrap();
        assert_eq!((b.runtime_at, b.program_at), (0x1000, 0x5000));
        assert_eq!(b.len, 0x5000 + program.len() as u64);
        assert_eq!(b.program_base, 0);
        let base = RUNTIME_REGION.start + 5 * PAGE;
        assert_eq!(
            parts(&page),
            [
                (4, 0x1000, base, 500, 500),
                (5, 0x2000, base + 0x1000, 100, 100),
                (6, 0x3000, base + 0x2000, 16, 0x5000),
                (5, 0x6000, 0x40_1000, 200, 200),
            ]
        );
        assert_eq!(u64_at(&page, 24), Some(base + 0x1010));
    }

    #[test]
    fn everything_stays_in_its_region() {
        let program = elf(ET_DYN, 0, &[(5, 0x1000, 0x1000, 200, 200)]);
        for random in [0, 1, u64::MAX, 0x0123_4567_89ab_cdef] {
            let mut page = [0; PAGE as usize];
            let b = bundle(&runtime(), &program, [random; 2], &mut page).unwrap();
            assert!(
                PROGRAM_REGION.contains(&b.program_base) && b.program_base.is_multiple_of(PAGE)
            );
            let parts = parts(&page);
            for part in &parts[..3] {
                assert!(RUNTIME_REGION.contains(&part.2) && part.2 + part.4 <= RUNTIME_REGION.end);
            }
            assert_eq!(parts[3].2, b.program_base + 0x1000);
        }
    }

    #[test]
    fn bad_programs() {
        let mut page = [0; PAGE as usize];
        let mut try_it = |program: &[u8]| bundle(&runtime(), program, [0; 2], &mut page).err();
        assert_eq!(try_it(b""), Some(BundleError::Invalid));
        assert_eq!(try_it(b"\x7fELF"), Some(BundleError::Invalid));
        // An object file.
        assert_eq!(try_it(&elf(1, 0, &[])), Some(BundleError::Invalid));
        for address in [0, RUNTIME_REGION.start, u64::MAX - 100] {
            let file = elf(ET_EXEC, 0, &[(5, 0, address, 200, 200)]);
            assert_eq!(try_it(&file), Some(BundleError::Address), "{address:#x}");
        }
        let huge = elf(ET_DYN, 0, &[(5, 0, 0, 200, u64::MAX)]);
        assert_eq!(try_it(&huge), Some(BundleError::Address));
        let many = [(5, 0, 0x40_0000, 10, 10); MAX_SEGMENTS - 2];
        assert_eq!(try_it(&elf(ET_EXEC, 0, &many)), Some(BundleError::Segments));
        // Every cut of a file.
        let file = elf(ET_EXEC, 0, &[(5, 0, 0x40_0000, 10, 10)]);
        for end in 0..200 {
            let _ = try_it(&file[..end]);
        }
    }
}
