// SPDX-License-Identifier: MIT OR Apache-2.0

//! Reading a Linux program file. Only 64-bit x86 programs, fixed-address or position-independent.

use crate::Protection;
use crate::layout::{u16_at, u32_at, u64_at};
use crate::memory::{PAGE, align_down, align_up};
use alloc::vec::Vec;
use core::ops::Range;

const HEADER: usize = 64;
const PHDR: usize = 56;
/// More program headers than any real program has.
const MAX_PHDRS: u16 = 64;
const ET_EXEC: u16 = 2;
const ET_DYN: u16 = 3;
const EM_X86_64: u16 = 62;
const PT_LOAD: u32 = 1;
const PT_INTERP: u32 = 3;
/// The longest path of a loader, with its closing zero byte (`PATH_MAX`).
const MAX_INTERPRETER: u64 = 4096;
const PF_X: u32 = 1;
const PF_W: u32 = 2;

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum ElfError {
    /// Not an ELF file for 64-bit x86, or a header points outside the file.
    Invalid,
    /// A segment that is both writable and executable (W^X, ADR-0015).
    WriteExecute,
}

/// One part of the file to map. Addresses are relative to the image base.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct Segment {
    /// Page-aligned start and end in memory.
    pub start: u64,
    pub end: u64,
    /// Where the file's bytes go, and which they are.
    pub data_at: u64,
    pub file: Range<usize>,
    pub prot: Protection,
}

/// A checked program file.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct Image {
    /// The program can be placed at any base. Otherwise the base is 0.
    pub relocatable: bool,
    /// Relative to the base, like all addresses here.
    pub entry: u64,
    /// The program headers in memory (`AT_PHDR`), if a segment contains them.
    pub phdrs: Option<u64>,
    pub phdr_count: u16,
    /// The path of the loader (`ld.so`) that a dynamically linked program starts with.
    pub interpreter: Option<Vec<u8>>,
    /// In increasing order, without shared pages.
    pub segments: Vec<Segment>,
}

impl Image {
    pub fn parse(file: &[u8]) -> Result<Image, ElfError> {
        let read = |range| file.get(range).map(Vec::from);
        Image::read(file.len() as u64, read)
    }

    /// From a file of `size` bytes, of which only the headers are read. `read` returns all of a part, or
    /// `None` if it is not there.
    pub fn read(
        size: u64,
        read: impl FnMut(Range<usize>) -> Option<Vec<u8>>,
    ) -> Result<Image, ElfError> {
        parse(size, read).unwrap_or(Err(ElfError::Invalid))
    }

    /// The address of the first segment.
    pub fn start(&self) -> u64 {
        self.segments.first().map_or(0, |s| s.start)
    }

    /// The address after the last segment.
    pub fn end(&self) -> u64 {
        self.segments.last().map_or(0, |s| s.end)
    }
}

/// `None` when a field lies outside the file or a sum overflows.
fn parse(
    size: u64,
    mut read: impl FnMut(Range<usize>) -> Option<Vec<u8>>,
) -> Option<Result<Image, ElfError>> {
    let header = &read(0..HEADER)?;
    // Magic, 64-bit, little-endian, version 1.
    if !header.starts_with(b"\x7fELF\x02\x01\x01") || u16_at(header, 18)? != EM_X86_64 {
        return None;
    }
    let relocatable = match u16_at(header, 16)? {
        ET_EXEC => false,
        ET_DYN => true,
        _ => return None,
    };
    let entry = u64_at(header, 24)?;
    let table_at = u64_at(header, 32)?;
    let phdr_count = u16_at(header, 56)?;
    if usize::from(u16_at(header, 54)?) != PHDR || phdr_count == 0 || phdr_count > MAX_PHDRS {
        return None;
    }
    let table_len = usize::from(phdr_count).checked_mul(PHDR)?;
    let table_end = table_at.checked_add(table_len as u64)?;
    let table = read(usize::try_from(table_at).ok()?..usize::try_from(table_end).ok()?)?;

    let mut segments: Vec<Segment> = Vec::new();
    let mut phdrs = None;
    let mut interpreter = None;
    let mut entry_ok = false;
    for ph in table.as_chunks::<PHDR>().0 {
        let (kind, flags) = (u32_at(ph, 0)?, u32_at(ph, 4)?);
        let (offset, vaddr) = (u64_at(ph, 8)?, u64_at(ph, 16)?);
        let (file_size, mem_size) = (u64_at(ph, 32)?, u64_at(ph, 40)?);
        let file_end = offset.checked_add(file_size)?;
        if kind == PT_INTERP && interpreter.is_none() {
            let range = usize::try_from(offset).ok()?..usize::try_from(file_end).ok()?;
            if file_size > MAX_INTERPRETER {
                return None;
            }
            let mut path = read(range)?;
            if path.pop()? != 0 || path.is_empty() || path.contains(&0) {
                return None;
            }
            interpreter = Some(path);
        }
        if kind != PT_LOAD || mem_size == 0 {
            continue;
        }
        let mem_end = vaddr.checked_add(mem_size)?;
        if file_size > mem_size || offset % PAGE != vaddr % PAGE {
            return None;
        }
        let prot = match (flags & PF_W != 0, flags & PF_X != 0) {
            (true, true) => return Some(Err(ElfError::WriteExecute)),
            (true, false) => Protection::ReadWrite,
            (false, true) => Protection::ReadExecute,
            (false, false) => Protection::Read,
        };
        let range = usize::try_from(offset).ok()?..usize::try_from(file_end).ok()?;
        if file_end > size {
            return None;
        }
        let segment = Segment {
            start: align_down(vaddr),
            end: align_up(mem_end)?,
            data_at: vaddr,
            file: range,
            prot,
        };
        if segments.last().is_some_and(|last| segment.start < last.end) {
            return None;
        }
        if offset <= table_at && table_end <= file_end {
            phdrs = table_at.checked_sub(offset)?.checked_add(vaddr);
        }
        entry_ok |= prot == Protection::ReadExecute && (vaddr..mem_end).contains(&entry);
        segments.push(segment);
    }
    (entry_ok).then_some(Ok(Image {
        relocatable,
        entry,
        phdrs,
        phdr_count,
        interpreter,
        segments,
    }))
}

/// `AT_PHENT`.
pub const PHDR_SIZE: u64 = PHDR as u64;

#[cfg(test)]
pub mod tests {
    use super::*;
    use proptest::prelude::*;

    /// A program file with the given `(type, flags, offset, vaddr, filesz, memsz)` headers.
    pub fn build(
        kind: u16,
        entry: u64,
        phdrs: &[(u32, u32, u64, u64, u64, u64)],
        len: usize,
    ) -> Vec<u8> {
        let mut f = vec![0u8; len];
        f[..7].copy_from_slice(b"\x7fELF\x02\x01\x01");
        f[16..18].copy_from_slice(&kind.to_le_bytes());
        f[18..20].copy_from_slice(&EM_X86_64.to_le_bytes());
        f[24..32].copy_from_slice(&entry.to_le_bytes());
        f[32..40].copy_from_slice(&64u64.to_le_bytes());
        f[54..56].copy_from_slice(&56u16.to_le_bytes());
        f[56..58].copy_from_slice(&(phdrs.len() as u16).to_le_bytes());
        for (i, &(kind, flags, offset, vaddr, filesz, memsz)) in phdrs.iter().enumerate() {
            let at = 64 + i * 56;
            f[at..at + 4].copy_from_slice(&kind.to_le_bytes());
            f[at + 4..at + 8].copy_from_slice(&flags.to_le_bytes());
            for (j, v) in [offset, vaddr, vaddr, filesz, memsz, 4096]
                .into_iter()
                .enumerate()
            {
                f[at + 8 + j * 8..at + 16 + j * 8].copy_from_slice(&v.to_le_bytes());
            }
        }
        f
    }

    const TEXT: (u32, u32, u64, u64, u64, u64) = (PT_LOAD, 5, 0, 0x40_0000, 0x1000, 0x1000);

    #[test]
    fn a_static_program_is_read() {
        let f = build(
            ET_EXEC,
            0x40_0100,
            &[TEXT, (PT_LOAD, 6, 0x1010, 0x40_2010, 0x20, 0x3000)],
            0x2000,
        );
        let image = Image::parse(&f).unwrap();
        assert!(!image.relocatable);
        assert_eq!(
            (image.entry, image.phdrs, image.phdr_count),
            (0x40_0100, Some(0x40_0040), 2)
        );
        assert_eq!(image.end(), 0x40_6000);
        let data = &image.segments[1];
        assert_eq!(
            (data.start, data.data_at, data.prot),
            (0x40_2000, 0x40_2010, Protection::ReadWrite)
        );
        assert_eq!(data.file, 0x1010..0x1030);
    }

    #[test]
    fn unsupported_and_broken_files_are_refused() {
        let ok = build(ET_EXEC, 0x40_0100, &[TEXT], 0x1000);
        assert!(Image::parse(&ok).is_ok());
        let parse = |phdrs: &[_]| Image::parse(&build(ET_EXEC, 0x40_0100, phdrs, 0x1000));
        assert_eq!(
            parse(&[(PT_LOAD, 7, 0, 0x40_0000, 0x1000, 0x1000)]),
            Err(ElfError::WriteExecute)
        );
        for bad in [
            (PT_LOAD, 5, 0, 0x40_0000, 0x1001, 0x2000), // past the end of the file
            (PT_LOAD, 5, 0, 0x40_0000, 0x1000, 0xfff),  // more file than memory
            (PT_LOAD, 5, 1, 0x40_0000, 0x10, 0x10),     // offset and address disagree
            (PT_LOAD, 5, 0, u64::MAX - 0xfff, 0x1000, 0x1000), // wraps
            (PT_LOAD, 4, 0, 0x40_0000, 0x1000, 0x1000), // entry not executable
        ] {
            assert_eq!(parse(&[bad]), Err(ElfError::Invalid), "{bad:x?}");
        }
        assert_eq!(parse(&[TEXT, TEXT]), Err(ElfError::Invalid)); // shared pages
        assert_eq!(parse(&[]), Err(ElfError::Invalid));
        for len in 0..200 {
            assert_eq!(Image::parse(&ok[..len]), Err(ElfError::Invalid));
        }
    }

    #[test]
    fn the_loader_is_found() {
        let parse = |text: &[u8], len| {
            let interpreter = (PT_INTERP, 4, 0x800, 0x40_0800, len, len);
            let mut f = build(ET_EXEC, 0x40_0100, &[interpreter, TEXT], 0x1000);
            f[0x800..0x800 + text.len()].copy_from_slice(text);
            Image::parse(&f).map(|image| image.interpreter)
        };
        assert_eq!(parse(b"/ld.so\0", 7), Ok(Some(b"/ld.so".to_vec())));
        for (text, len) in [
            (b"/ld.so\0".as_slice(), 6), // no end
            (b"/ld\0so\0", 7),
            (b"\0", 1),
            (b"", 0),
            (b"", 0x801), // past the end of the file
        ] {
            assert_eq!(parse(text, len), Err(ElfError::Invalid), "{text:?} {len}");
        }
    }

    proptest! {
        #[test]
        fn damaged_files_never_panic(at in 0usize..176, value: [u8; 8]) {
            let mut f = build(ET_DYN, 0x100, &[(PT_LOAD, 5, 0, 0, 0x1000, 0x1000), (PT_LOAD, 6, 0x1000, 0x1000, 8, 0x100)], 0x1008);
            f[at..at + 8].copy_from_slice(&value);
            if let Ok(image) = Image::parse(&f) {
                for s in &image.segments {
                    prop_assert!(s.start % PAGE == 0 && s.end % PAGE == 0);
                    prop_assert!(s.start <= s.data_at && s.data_at + s.file.len() as u64 <= s.end);
                    prop_assert!(s.file.end <= f.len());
                }
            }
        }
    }
}
