//! Fast minne för den interna testgästen. Inga enheter mappas här.

use crate::mm::{PAGE_SIZE, frame, phys_to_virt};

const TABLE_LEVELS: usize = 4;
const READ: u64 = 1 << 0;
const WRITE: u64 = 1 << 1;
const EXECUTE: u64 = 1 << 2;
const WRITE_BACK: u64 = 6 << 3;
const ADDRESS_MASK: u64 = 0x000f_ffff_ffff_f000;

use x86_vcpu::X86NestedPagingFormat;

const NPT_PRESENT: u64 = 1 << 0;
const NPT_WRITE: u64 = 1 << 1;
const NPT_USER: u64 = 1 << 2;
const GUEST_RESULT: u64 = 0x544f_524e;

fn program(format: X86NestedPagingFormat) -> [u8; 9] {
    // Real mode: operandprefix + MOV EAX, imm32, sedan VMCALL/VMMCALL.
    let [a, b, c, d] = (GUEST_RESULT as u32).to_le_bytes();
    let call = match format {
        X86NestedPagingFormat::Ept => 0xc1,
        X86NestedPagingFormat::Npt => 0xd9,
    };
    [0x66, 0xb8, a, b, c, d, 0x0f, 0x01, call]
}

// x87: ladda 1, vänta tillräckligt länge för ett värdavbrott och
// lämna sedan tillbaka samma kontrollvärde som det korta provet.
fn long_program(format: X86NestedPagingFormat) -> [u8; 21] {
    let mut image = [0; 21];
    image[..12].copy_from_slice(&[
        0xd9, 0xe8,                         // fld1
        0x66, 0xb9, 0x00, 0x00, 0x00, 0x08, // mov ecx, 0x08000000
        0x66, 0x49, 0x75, 0xfc,             // dec ecx; jnz tillbaka
    ]);
    image[12..].copy_from_slice(&program(format));
    image
}

fn table_flags(format: X86NestedPagingFormat, leaf: bool) -> u64 {
    match (format, leaf) {
        (X86NestedPagingFormat::Ept, true) => READ | EXECUTE | WRITE_BACK,
        (X86NestedPagingFormat::Ept, false) => READ | WRITE | EXECUTE,
        (X86NestedPagingFormat::Npt, true) => NPT_PRESENT | NPT_USER,
        (X86NestedPagingFormat::Npt, false) => NPT_PRESENT | NPT_WRITE | NPT_USER,
    }
}

/// Äger alla fyra tabellsidor och gästens enda sida.
struct GuestMemory {
    tables: [Option<frame::PhysicalBlock>; TABLE_LEVELS],
    code: Option<frame::PhysicalBlock>,
    format: X86NestedPagingFormat,
}

impl GuestMemory {
    fn new(format: X86NestedPagingFormat) -> Option<Self> {
        Self::with_program(format, &program(format))
    }

    fn with_program(format: X86NestedPagingFormat, program: &[u8]) -> Option<Self> {
        if program.len() > PAGE_SIZE as usize {
            return None;
        }
        let mut memory = Self { tables: [const { None }; TABLE_LEVELS], code: None, format };
        for table in &mut memory.tables {
            *table = Some(frame::alloc()?);
        }
        let code = frame::alloc()?;
        // SAFETY: allokatorn gav oss en egen sida. Programmet ryms på sidan.
        unsafe {
            core::ptr::copy_nonoverlapping(
                program.as_ptr(), phys_to_virt(code.phys()), program.len(),
            )
        }
        memory.code = Some(code);

        for (index, table) in memory.tables.iter().enumerate() {
            let is_leaf = index + 1 == TABLE_LEVELS;
            let next = if is_leaf { memory.code.as_ref()? } else { memory.tables[index + 1].as_ref()? };
            let flags = table_flags(format, is_leaf);
            // SAFETY: tabellen är en egen, nollställd och sidjusterad sida.
            // Ingen virtuell processor använder tabellen när den byggs.
            unsafe { phys_to_virt(table.as_ref()?.phys()).cast::<u64>().write(next.phys() | flags) };
        }
        Some(memory)
    }

    fn check(&self) -> bool {
        for (index, table) in self.tables.iter().enumerate() {
            let Some(table) = table else { return false };
            let is_leaf = index + 1 == TABLE_LEVELS;
            let next = if is_leaf { self.code.as_ref() } else { self.tables[index + 1].as_ref() };
            let flags = table_flags(self.format, is_leaf);
            let Some(next) = next else { return false };
            // SAFETY: sidan ägs av oss och är fortfarande mappad via direktmappningen.
            let entries = unsafe {
                core::slice::from_raw_parts(
                    phys_to_virt(table.phys()).cast::<u64>(), PAGE_SIZE as usize / size_of::<u64>(),
                )
            };
            if next.phys() & !ADDRESS_MASK != 0
                || entries[0] != next.phys() | flags
                || entries[1..].iter().any(|&entry| entry != 0)
            {
                return false;
            }
        }
        true
    }
}

impl Drop for GuestMemory {
    fn drop(&mut self) {
        for page in self.tables.iter_mut().filter_map(Option::take) {
            frame::free_block(page);
        }
        if let Some(page) = self.code.take() {
            frame::free_block(page);
        }
    }
}

/// Bygg och städa gästens minne upprepade gånger utan att starta en gäst.
/// Kör på en kärna så att sidräkningen bara mäter det här testet.
pub(crate) fn memory_selftest() -> bool {
    if crate::arch::smp::online_count() != 1 {
        return false;
    }
    crate::sync::without_interrupts(|| {
        let (_, before) = frame::stats();
        [X86NestedPagingFormat::Ept, X86NestedPagingFormat::Npt]
            .into_iter()
            .all(|format| (0..16).all(|_| {
                let ok = GuestMemory::new(format).is_some_and(|memory| memory.check());
                ok && frame::stats().1 == before
            }))
    })
}

mod runner;
pub(crate) use runner::run_selftest;
