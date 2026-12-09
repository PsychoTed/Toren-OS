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

/// JIT-blocken ligger inom de första 256 GiB av JIT-platserna (av 512).
/// Resten används inte.
pub const REGION_END: u64 = 256 << 30;
/// Största blocket (sidor): 64 MiB.
pub const MAX_PAGES: u64 = 16384;

/// Skapa ett JIT-block om `pages` sidor. `None` om storleken är 0 eller för
/// stor, om området är fullt, eller om minnet tar slut. Vid fel är allt som
/// hunnit mappas borttaget, och adressutrymmet lämnas tillbaka om inget annat
/// block tagits efter (DOS-013).
/// Adressutrymmet för ett block om `pages` sidor, med skyddssidan efter.
/// `None` för 0 sidor eller fler än `MAX_PAGES`.
pub fn span(pages: u64) -> Option<u64> {
    if pages == 0 || pages > MAX_PAGES {
        return None;
    }
    pages.checked_add(1)?.checked_mul(PAGE_SIZE)
}

/// Slutet på ett block som börjar vid `offset`, om hela blocket ryms i
/// området. Kontrollerad aritmetik: ingen överströmning.
pub fn reserve(offset: u64, span: u64) -> Option<u64> {
    offset.checked_add(span).filter(|&end| end <= REGION_END)
}

pub fn alloc(pages: u64) -> Option<JitBlock> {
    let span = span(pages)?;
    let offset = {
        let mut n = NEXT.lock();
        if *n == 0 {
            *n = PAGE_SIZE + super::random_pages(1 << 24) * PAGE_SIZE;
        }
        let o = *n;
        *n = reserve(o, span)?;
        o
    };
    let give_back = || {
        let mut n = NEXT.lock();
        if *n == offset + span {
            *n = offset;
        }
    };
    let rw = slot_base(SLOT_JIT_RW) + offset;
    let rx = slot_base(SLOT_JIT_RX) + offset;
    let block = JitBlock { rw: rw as *mut u8, rx: rx as *const u8, len: (pages * PAGE_SIZE) as usize };
    for i in 0..pages {
        let Some(page) = frame::alloc() else {
            // Rulla tillbaka det som redan mappats.
            free(JitBlock { len: (i * PAGE_SIZE) as usize, ..block });
            give_back();
            return None;
        };
        if arch::paging::map(rw + i * PAGE_SIZE, page.phys(), PAGE_SIZE, MapFlags::RW).is_err() {
            frame::free_block(page);
            free(JitBlock { len: (i * PAGE_SIZE) as usize, ..block });
            give_back();
            return None;
        }
        // Vyerna äger sidan nu (tillbaka i `free`, som också tar bort en
        // halvfärdig sida med bara den skrivbara vyn).
        let phys = page.into_raw();
        if arch::paging::map(rx + i * PAGE_SIZE, phys, PAGE_SIZE, MapFlags::RX).is_err() {
            free(JitBlock { len: ((i + 1) * PAGE_SIZE) as usize, ..block });
            give_back();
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
    /// `Err(())` om koden inte ryms helt i blocket från `offset` (kontrollerad
    /// addition: ingen överströmning, ingen panik).
    pub fn write(&self, offset: usize, code: &[u8]) -> Result<(), ()> {
        let end = offset.checked_add(code.len()).ok_or(())?;
        if end > self.len {
            return Err(());
        }
        // SAFETY: [offset, end) ligger inom blockets skrivbara vy (ovan).
        unsafe { core::ptr::copy_nonoverlapping(code.as_ptr(), self.rw.add(offset), code.len()) };
        arch::sync_icache(self.rx as u64 + offset as u64, code.len());
        Ok(())
    }
}
