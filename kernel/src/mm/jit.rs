//! Minne för kod som skapas medan systemet kör (JIT): emulatorer, Wine,
//! JavaScript- och WebAssembly-motorer, skriptspråk med kompilator.
//!
//! Policy: W^X gäller utan undantag. Ingen sida är någonsin både skrivbar och
//! körbar på samma adress. I stället *dubbelmappas* samma fysiska minne:
//!
//! - en skrivbar vy (aldrig körbar) där JIT-kompilatorn skriver koden
//! - en körbar vy (aldrig skrivbar) som koden körs från
//!
//! Samma teknik används av bl.a. Firefox, V8 och .NET på system med strikt W^X.
//! (macOS gör det med MAP_JIT + per-tråd-växling, OpenBSD kräver det.)
//! Senare blir "skapa JIT-minne" en capability som ett program måste ha fått,
//! precis som MAP_JIT kräver ett tillstånd på macOS. Vanliga program får den inte.
//!
//! På ARM måste instruktionscachen dessutom synkas efter skrivning
//! (`arch::sync_icache`), på x86 sköter hårdvaran det.

use super::{MapFlags, PAGE_SIZE, SLOT_JIT_RW, SLOT_JIT_RX, frame, slot_base};
use crate::arch;
use crate::sync::Mutex;

pub struct JitBlock {
    pub rw: *mut u8,
    pub rx: *const u8,
    pub len: usize,
}

static NEXT: Mutex<u64> = Mutex::new(0);

pub fn alloc(pages: u64) -> Option<JitBlock> {
    let offset = {
        let mut n = NEXT.lock();
        if *n == 0 {
            *n = PAGE_SIZE + super::random_pages(1 << 24) * PAGE_SIZE;
        }
        let o = *n;
        *n += (pages + 1) * PAGE_SIZE; // +1: skyddssida mellan block
        o
    };
    let rw = slot_base(SLOT_JIT_RW) + offset;
    let rx = slot_base(SLOT_JIT_RX) + offset;
    let block = JitBlock { rw: rw as *mut u8, rx: rx as *const u8, len: (pages * PAGE_SIZE) as usize };
    for i in 0..pages {
        let Some(page) = frame::alloc() else {
            // Rulla tillbaka det som redan mappats.
            free(JitBlock { len: (i * PAGE_SIZE) as usize, ..block });
            return None;
        };
        if arch::paging::map(rw + i * PAGE_SIZE, page.phys(), PAGE_SIZE, MapFlags::RW).is_err() {
            frame::free_block(page);
            free(JitBlock { len: (i * PAGE_SIZE) as usize, ..block });
            return None;
        }
        // Vyerna äger sidan nu (tillbaka i `free`, som också tar bort en
        // halvfärdig sida med bara den skrivbara vyn).
        let phys = page.into_raw();
        if arch::paging::map(rx + i * PAGE_SIZE, phys, PAGE_SIZE, MapFlags::RX).is_err() {
            free(JitBlock { len: ((i + 1) * PAGE_SIZE) as usize, ..block });
            return None;
        }
    }
    Some(block)
}

/// Ta bort båda vyerna och lämna tillbaka minnet (som nollställs vid nästa
/// allokering). Efter det finns inget alias kvar för granskningen att se.
pub fn free(block: JitBlock) {
    let pages = block.len as u64 / PAGE_SIZE;
    for i in 0..pages {
        let rx = arch::paging::unmap(block.rx as u64 + i * PAGE_SIZE);
        let rw = arch::paging::unmap(block.rw as u64 + i * PAGE_SIZE);
        if let Some(p) = rw.or(rx) {
            // SAFETY: sidan lämnades ut med into_raw i `alloc` och båda vyerna
            // är borta.
            unsafe { frame::free_raw(p, 0) };
        }
    }
}

impl JitBlock {
    /// Kopiera in maskinkod via den skrivbara vyn och gör den körbar.
    pub fn write(&self, offset: usize, code: &[u8]) {
        assert!(offset + code.len() <= self.len);
        unsafe { core::ptr::copy_nonoverlapping(code.as_ptr(), self.rw.add(offset), code.len()) };
        arch::sync_icache(self.rx as u64 + offset as u64, code.len());
    }
}
