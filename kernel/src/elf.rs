//! Static ELF64 executables for user mode (0.5, the program loader).
//!
//! The loader reads only what it needs: the file header and the program
//! headers. Every field is checked before it is used, with checked
//! arithmetic, so a damaged or hostile file gives an error and never a fault
//! or an out-of-bounds read in the kernel. What it accepts:
//!
//! - ELF64, little-endian, version 1, System V ABI, `ET_EXEC` (static and
//!   not position-independent: there is no relocation in the kernel), for
//!   the machine the kernel runs on.
//! - At most `process::MAX_SEGMENTS` `PT_LOAD` segments, none both writable
//!   and executable (W^X), none overlapping the startup page.
//! - No `PT_INTERP` or `PT_DYNAMIC` (no dynamic linking) and no `PT_TLS`
//!   (the loader sets up no thread-local storage yet). Other program
//!   headers (`PT_NOTE`, `PT_PHDR`, `PT_GNU_STACK`, ...) are ignored.
//!
//! The segments returned borrow the file; `process::spawn` checks the whole
//! image again (`check_image`) and copies it into the new address space.

use crate::mm::{MapFlags, PAGE_SIZE};
use crate::process::{MAX_SEGMENTS, Segment};
use alloc::vec::Vec;

const EHDR_SIZE: usize = 64;
const PHDR_SIZE: usize = 56;
/// At most this many program headers are looked at.
pub const MAX_PHDRS: usize = 64;

const ET_EXEC: u16 = 2;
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
    /// Not `ET_EXEC` (shared objects and position-independent executables
    /// need relocation, which the kernel does not do).
    NotExecutable,
    /// A header field has an impossible value (sizes, counts).
    BadHeader,
    /// A segment's file bytes lie outside the file, its memory size is
    /// smaller than its file size, or its address and offset disagree within
    /// a page.
    BadSegment,
    /// `PT_INTERP` or `PT_DYNAMIC`: the program needs dynamic linking.
    Dynamic,
    /// `PT_TLS`: not supported yet.
    Tls,
    /// A segment is both writable and executable.
    WriteExecute,
    /// More than `MAX_SEGMENTS` loadable segments, or no loadable segment.
    Segments,
    /// A segment covers the page reserved for the startup block.
    Reserved,
}

impl ElfError {
    /// Stable code for events and test output.
    pub fn code(self) -> &'static str {
        match self {
            ElfError::Truncated => "truncated",
            ElfError::BadMagic => "bad_magic",
            ElfError::WrongKind => "wrong_kind",
            ElfError::NotExecutable => "not_executable",
            ElfError::BadHeader => "bad_header",
            ElfError::BadSegment => "bad_segment",
            ElfError::Dynamic => "dynamic",
            ElfError::Tls => "tls",
            ElfError::WriteExecute => "write_execute",
            ElfError::Segments => "segments",
            ElfError::Reserved => "reserved",
        }
    }
}

/// A parsed executable: its segments (borrowing the file) and entry point.
pub struct Image<'a> {
    pub segments: Vec<Segment<'a>>,
    pub entry: u64,
}

fn u16_at(b: &[u8], off: usize) -> u16 {
    u16::from_le_bytes([b[off], b[off + 1]])
}

fn u32_at(b: &[u8], off: usize) -> u32 {
    u32::from_le_bytes([b[off], b[off + 1], b[off + 2], b[off + 3]])
}

fn u64_at(b: &[u8], off: usize) -> u64 {
    let mut a = [0u8; 8];
    a.copy_from_slice(&b[off..off + 8]);
    u64::from_le_bytes(a)
}

/// Parse `file`. `reserved` is a page no segment may cover (the startup
/// block). Allocation failure gives `None` (the caller reports no memory).
pub fn parse(file: &[u8], reserved: u64) -> Option<Result<Image<'_>, ElfError>> {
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
        layout(&file[h.table.clone()], len, reserved, &mut layouts)?;
        Ok(h.entry)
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

/// The checked file header: entry point and where the program header table
/// lies in the file (within `file_len`).
pub struct Header {
    pub entry: u64,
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
    if u16_at(file, 16) != ET_EXEC {
        return Err(ElfError::NotExecutable);
    }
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
    Ok(Header { entry, table: start..end })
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
/// file of `file_len` bytes and append its loadable segments to `out`,
/// which must have room for `MAX_SEGMENTS`.
pub fn layout(phdrs: &[u8], file_len: u64, reserved: u64, out: &mut Vec<Layout>) -> Result<(), ElfError> {
    for ph in phdrs.chunks_exact(PHDR_SIZE) {
        let kind = u32_at(ph, 0);
        match kind {
            PT_INTERP | PT_DYNAMIC => return Err(ElfError::Dynamic),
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
        let from = offset - pad;
        let to = offset.checked_add(filesz).filter(|&t| t <= file_len).ok_or(ElfError::BadSegment)?;
        let pages = memsz.checked_add(pad).and_then(|n| n.checked_add(PAGE_SIZE - 1)).ok_or(ElfError::BadSegment)? / PAGE_SIZE;
        let base = vaddr - pad;
        let covers = |page: u64| base <= page && pages.checked_mul(PAGE_SIZE).and_then(|n| base.checked_add(n)).is_none_or(|e| page < e);
        if covers(reserved) {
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
    Ok(())
}
