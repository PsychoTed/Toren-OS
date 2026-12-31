//! Static ELF64 executables for user mode (0.5, the program loader).
//!
//! The loader reads only what it needs: the file header and the program
//! headers. Every field is checked before it is used, with checked
//! arithmetic, so a damaged or hostile file gives an error and never a fault
//! or an out-of-bounds read in the kernel. What it accepts:
//!
//! - ELF64, little-endian, version 1, System V ABI, for the machine the
//!   kernel runs on.
//! - `ET_DYN` (static-PIE): loaded at a random address in
//!   `process::IMAGE_REGION`, a new one for every start (DOS-228). **The
//!   program applies its own relocations** (`libtoren::entry!`), as static
//!   PIE does on Linux: the kernel never reads the relocation table, so it
//!   is no attack surface, and relocations can only reach memory the program
//!   may write (W^X stays whole).
//! - `ET_EXEC`: loaded at its link address. Kept for programs that cannot be
//!   built position-independent; Toren's own programs all are PIE
//!   (user/check-elf.py).
//! - At most `process::MAX_SEGMENTS` `PT_LOAD` segments, none both writable
//!   and executable (W^X), none in `process::STACK_REGION`.
//! - No `PT_INTERP` (no dynamic linking), no `PT_DYNAMIC` in an `ET_EXEC`
//!   file, and no `PT_TLS` (the loader sets up no thread-local storage yet).
//!   Other program headers (`PT_NOTE`, `PT_PHDR`, `PT_GNU_STACK`, ...) are
//!   ignored.
//!
//! The segments returned borrow the file; `process::spawn` checks the whole
//! image again (`check_image`) and copies it into the new address space.

#![deny(clippy::arithmetic_side_effects)] // DOS-229

use crate::mm::{MapFlags, PAGE_SIZE};
use crate::process::{IMAGE_REGION, MAX_SEGMENTS, STACK_REGION, Segment};
use alloc::vec::Vec;

const EHDR_SIZE: usize = 64;
const PHDR_SIZE: usize = 56;
/// At most this many program headers are looked at.
pub const MAX_PHDRS: usize = 64;

/// Largest segment alignment a position-independent image may ask for (2 MiB).
const MAX_ALIGN: u64 = 2 << 20;
const _: () = assert!(IMAGE_REGION.start.is_multiple_of(MAX_ALIGN));

const ET_EXEC: u16 = 2;
const ET_DYN: u16 = 3;
#[cfg(target_arch = "x86_64")]
const MACHINE: u16 = 62; // EM_X86_64
#[cfg(target_arch = "aarch64")]
const MACHINE: u16 = 183; // EM_AARCH64

const PT_LOAD: u32 = 1;
const PT_DYNAMIC: u32 = 2;
const PT_INTERP: u32 = 3;
const PT_TLS: u32 = 7;

const PF_X: u32 = 1;
const PF_W: u32 = 2;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ElfError {
    /// Shorter than the header, or the program headers lie outside the file.
    Truncated,
    /// Not an ELF file.
    BadMagic,
    /// ELF, but not ELF64 little-endian version 1 for this machine.
    WrongKind,
    /// Neither `ET_EXEC` nor `ET_DYN` (an object file, a core dump).
    NotExecutable,
    /// A header field has an impossible value (sizes, counts).
    BadHeader,
    /// A segment's file bytes lie outside the file, its memory size is
    /// smaller than its file size, its address and offset disagree within a
    /// page, or a position-independent image is too large for its region or
    /// asks for an impossible alignment.
    BadSegment,
    /// `PT_INTERP`, or `PT_DYNAMIC` in an `ET_EXEC` file: the program needs
    /// dynamic linking.
    Dynamic,
    /// `PT_TLS`: not supported yet.
    Tls,
    /// A segment is both writable and executable.
    WriteExecute,
    /// More than `MAX_SEGMENTS` loadable segments, or no loadable segment.
    Segments,
    /// A segment lies in the region of the stack and the startup block.
    Reserved,
}

/// A parsed executable: its segments (borrowing the file) and entry point.
pub struct Image<'a> {
    pub segments: Vec<Segment<'a>>,
    pub entry: u64,
}

fn u16_at(b: &[u8], off: usize) -> u16 {
    let mut a = [0u8; 2];
    a.copy_from_slice(&b[off..][..2]);
    u16::from_le_bytes(a)
}

fn u32_at(b: &[u8], off: usize) -> u32 {
    let mut a = [0u8; 4];
    a.copy_from_slice(&b[off..][..4]);
    u32::from_le_bytes(a)
}

fn u64_at(b: &[u8], off: usize) -> u64 {
    let mut a = [0u8; 8];
    a.copy_from_slice(&b[off..][..8]);
    u64::from_le_bytes(a)
}

/// Parse `file`. `random` places a position-independent image (see
/// `layout`). Allocation failure gives `None` (the caller reports no memory).
pub fn parse(file: &[u8], random: u64) -> Option<Result<Image<'_>, ElfError>> {
    let mut layouts = Vec::new();
    if layouts.try_reserve_exact(MAX_SEGMENTS).is_err() {
        return None;
    }
    let mut segments = Vec::new();
    if segments.try_reserve_exact(MAX_SEGMENTS).is_err() {
        return None;
    }
    let len = file.len() as u64;
    let result = header(&file[..file.len().min(EHDR_SIZE)], len).and_then(|h| {
        // `header` checked that the table lies within the file.
        layout(&h, &file[h.table.clone()], len, random, &mut layouts)
    });
    Some(result.map(|entry| {
        // A file is at most `usize::MAX` bytes and `layout` checked each
        // range against its length, so these convert and stay in bounds.
        segments.extend(layouts.iter().map(|l| Segment {
            vaddr: l.vaddr,
            bytes: &file[l.from as usize..l.to as usize],
            pages: l.pages,
            flags: l.flags,
        }));
        Image { segments, entry }
    }))
}

/// The checked file header: entry point (as linked), whether the image is
/// position-independent (`ET_DYN`) and where the program header table lies in
/// the file (within `file_len`).
pub struct Header {
    entry: u64,
    pie: bool,
    pub table: core::ops::Range<usize>,
}

/// Check the file header. `head` holds the first `min(file_len, 64)` bytes
/// of a file of `file_len` bytes. Used directly by `process_spawn`, which
/// copies only the header and the table out of a memory object
/// (ADR-0030 section 2).
pub fn header(head: &[u8], file_len: u64) -> Result<Header, ElfError> {
    if head.len() < EHDR_SIZE || file_len < EHDR_SIZE as u64 {
        return Err(if head.len() >= 4 && head[..4] != *b"\x7fELF" { ElfError::BadMagic } else { ElfError::Truncated });
    }
    let file = head;
    if file[..4] != *b"\x7fELF" {
        return Err(ElfError::BadMagic);
    }
    // Class 64, little-endian, ident version 1, System V ABI version 0.
    if file[4] != 2 || file[5] != 1 || file[6] != 1 || file[7] != 0 || file[8] != 0 || u16_at(file, 18) != MACHINE || u32_at(file, 20) != 1 {
        return Err(ElfError::WrongKind);
    }
    let pie = match u16_at(file, 16) {
        ET_EXEC => false,
        ET_DYN => true,
        _ => return Err(ElfError::NotExecutable),
    };
    let entry = u64_at(file, 24);
    let phoff = u64_at(file, 32);
    let ehsize = u16_at(file, 52) as usize;
    let phentsize = u16_at(file, 54) as usize;
    let phnum = u16_at(file, 56) as usize;
    if ehsize != EHDR_SIZE || phentsize != PHDR_SIZE || phnum == 0 || phnum > MAX_PHDRS {
        return Err(ElfError::BadHeader);
    }
    let table = usize::try_from(phoff).ok().and_then(|o| Some((o, o.checked_add(phnum * PHDR_SIZE)?)));
    let Some((start, end)) = table.filter(|&(_, e)| e as u64 <= file_len) else {
        return Err(ElfError::Truncated);
    };
    Ok(Header { entry, pie, table: start..end })
}

/// One loadable segment as file offsets: bytes `from..to` of the file go
/// to `vaddr` (page-aligned, `from` too), followed by zeros up to `pages`.
#[derive(Clone, Copy)]
pub struct Layout {
    pub vaddr: u64,
    pub from: u64,
    pub to: u64,
    pub pages: u64,
    pub flags: MapFlags,
}

/// Check the program header table `phdrs` (as `header` located it) of a
/// file of `file_len` bytes and write its loadable segments to `out`, which
/// must be empty with room for `MAX_SEGMENTS`. A position-independent image
/// is moved to the place in `IMAGE_REGION` that `random` (any value) picks.
/// Returns the entry point where the image is loaded.
pub fn layout(header: &Header, phdrs: &[u8], file_len: u64, random: u64, out: &mut Vec<Layout>) -> Result<u64, ElfError> {
    let mut align = PAGE_SIZE;
    // End of the highest segment.
    let mut top = 0u64;
    for ph in phdrs.chunks_exact(PHDR_SIZE) {
        let kind = u32_at(ph, 0);
        match kind {
            PT_INTERP => return Err(ElfError::Dynamic),
            PT_DYNAMIC if !header.pie => return Err(ElfError::Dynamic),
            PT_TLS => return Err(ElfError::Tls),
            PT_LOAD => {}
            _ => continue,
        }
        let flags = u32_at(ph, 4);
        let (offset, vaddr, filesz, memsz) = (u64_at(ph, 8), u64_at(ph, 16), u64_at(ph, 32), u64_at(ph, 40));
        if memsz == 0 {
            continue;
        }
        if flags & PF_W != 0 && flags & PF_X != 0 {
            return Err(ElfError::WriteExecute);
        }
        // The page offset of the address must equal that of the file offset
        // (the ELF rule for page-aligned segments), so the bytes before the
        // segment in its first page come from the same file page.
        let pad = vaddr % PAGE_SIZE;
        if filesz > memsz || offset % PAGE_SIZE != pad {
            return Err(ElfError::BadSegment);
        }
        let from = offset & !(PAGE_SIZE - 1);
        let to = offset.checked_add(filesz).filter(|&t| t <= file_len).ok_or(ElfError::BadSegment)?;
        let pages = memsz.checked_add(pad).and_then(|n| n.checked_add(PAGE_SIZE - 1)).ok_or(ElfError::BadSegment)? / PAGE_SIZE;
        let base = vaddr & !(PAGE_SIZE - 1);
        if header.pie {
            // 0 and 1 mean no alignment (ELF).
            let want = u64_at(ph, 48).max(1);
            if !want.is_power_of_two() || want > MAX_ALIGN {
                return Err(ElfError::BadSegment);
            }
            align = align.max(want);
            let end = pages.checked_mul(PAGE_SIZE).and_then(|n| base.checked_add(n)).ok_or(ElfError::BadSegment)?;
            top = top.max(end);
        } else if base < STACK_REGION.end && pages.checked_mul(PAGE_SIZE).and_then(|n| base.checked_add(n)).is_none_or(|e| STACK_REGION.start < e) {
            return Err(ElfError::Reserved);
        }
        if out.len() == MAX_SEGMENTS {
            return Err(ElfError::Segments);
        }
        let flags = if flags & PF_X != 0 {
            MapFlags::RX
        } else if flags & PF_W != 0 {
            MapFlags::RW
        } else {
            MapFlags::READ
        };
        out.push(Layout { vaddr: base, from, to, pages, flags });
    }
    if out.is_empty() {
        return Err(ElfError::Segments);
    }
    if !header.pie {
        return Ok(header.entry);
    }
    let slide = slide(top, align, random).ok_or(ElfError::BadSegment)?;
    for l in out.iter_mut() {
        // Below `top`, which `slide` keeps inside the region.
        l.vaddr = l.vaddr.checked_add(slide).ok_or(ElfError::BadSegment)?;
    }
    header.entry.checked_add(slide).ok_or(ElfError::BadHeader)
}

/// How far to move an image linked at 0 that ends at `top`: a multiple of
/// `align` with the whole image inside `IMAGE_REGION`, every place about
/// equally likely. `None` if the image does not fit.
pub(crate) fn slide(top: u64, align: u64, random: u64) -> Option<u64> {
    let room = (IMAGE_REGION.end - IMAGE_REGION.start).checked_sub(top)?;
    let places = room.checked_div(align)?.checked_add(1)?;
    random.checked_rem(places)?.checked_mul(align)?.checked_add(IMAGE_REGION.start)
}
