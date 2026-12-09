//! Minneshantering (arkitekturoberoende del).
//!
//! Ordning vid start (se `init`):
//! 1. `frame`  – buddy-allokator för fysiska sidor, byggd från Limines minneskarta.
//! 2. `arch::paging` – egna sidtabeller med W^X, kärnan mappas sektion för sektion.
//! 3. `stack`  – egna stackar med skyddssidor (guard pages).
//! 4. `heap`   – kärnans heap (`alloc`), växer vid behov, nollställer vid free.
//!    Små allokeringar (≤ 1 KiB) går till slab-cachar (`slab`) ovanpå heapen.
//! 5. `jit`    – minne för JIT-kompilerad kod via dubbelmappning (W^X utan undantag).
//! 6. `pool`   – beskrivning av minnespooler (systemminne, bildbuffert, senare VRAM).
//!
//! Virtuella adressrymdens övre halva (kärnan):
//!
//! | PML4-plats | Innehåll                                     |
//! |------------|----------------------------------------------|
//! | 256–399    | HHDM: hela fysiska minnet (läs/skriv, aldrig kör) |
//! | 400        | heap (slumpad start, skyddssida före)         |
//! | 401        | stackar (skyddssida under varje stack)        |
//! | 402        | JIT, skrivbar vy (aldrig kör)                 |
//! | 403        | JIT, körbar vy (aldrig skriv)                 |
//! | 511        | kärnans kod och data (slumpad av Limine, KASLR) |

pub mod frame;
pub mod heap;
pub mod jit;
pub mod pool;
pub mod slab;
pub mod stack;

use crate::arch;
use core::sync::atomic::{AtomicU64, Ordering};

pub const PAGE_SIZE: u64 = 4096;

/// Startadress för en plats i PML4 (varje plats = 512 GiB).
pub const fn slot_base(slot: u64) -> u64 {
    0xffff_0000_0000_0000 | (slot << 39)
}

pub const SLOT_HEAP: u64 = 400;
pub const SLOT_STACKS: u64 = 401;
pub const SLOT_JIT_RW: u64 = 402;
pub const SLOT_JIT_RX: u64 = 403;

static HHDM_OFFSET: AtomicU64 = AtomicU64::new(0);

pub fn hhdm_offset() -> u64 {
    HHDM_OFFSET.load(Ordering::Relaxed)
}

/// Fysisk adress -> pekare via HHDM (direktmappningen av allt fysiskt minne).
pub fn phys_to_virt(phys: u64) -> *mut u8 {
    (phys + hhdm_offset()) as *mut u8
}

pub fn align_up(v: u64, a: u64) -> u64 {
    (v + a - 1) & !(a - 1)
}

pub fn align_down(v: u64, a: u64) -> u64 {
    v & !(a - 1)
}

/// Hur en sida får användas. W^X upprätthålls av `arch::paging::map`:
/// en sida som är både skrivbar och körbar vägras alltid.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub struct MapFlags {
    pub write: bool,
    pub exec: bool,
    pub user: bool,
    pub cache: CacheMode,
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum CacheMode {
    /// Vanligt RAM.
    WriteBack,
    /// Bildbuffertar: skrivningar samlas ihop, mycket snabbare än okachat.
    WriteCombining,
    /// Enhetsregister (MMIO): ingen cache alls.
    Uncached,
}

impl MapFlags {
    pub const READ: MapFlags = MapFlags { write: false, exec: false, user: false, cache: CacheMode::WriteBack };
    pub const RW: MapFlags = MapFlags { write: true, ..Self::READ };
    pub const RX: MapFlags = MapFlags { exec: true, ..Self::READ };
    pub const MMIO: MapFlags = MapFlags { write: true, cache: CacheMode::Uncached, ..Self::READ };
}

#[derive(Debug)]
pub enum MapError {
    /// Försök att skapa en sida som är både skrivbar och körbar.
    WriteAndExecute,
    OutOfMemory,
    AlreadyMapped,
    HugePageInTheWay,
}

/// Mappa ett fysiskt område (t.ex. ACPI-tabeller eller enhetsregister) i
/// HHDM om det inte redan är mappat, och returnera den virtuella adressen.
pub fn map_phys(phys: u64, len: u64, flags: MapFlags) -> *mut u8 {
    let start = align_down(phys, PAGE_SIZE);
    let end = align_up(phys + len.max(1), PAGE_SIZE);
    let mut p = start;
    while p < end {
        let v = p + hhdm_offset();
        if arch::paging::translate(v).is_none() {
            let _ = arch::paging::map(v, p, PAGE_SIZE, flags);
        }
        p += PAGE_SIZE;
    }
    phys_to_virt(phys)
}

/// Slumptal för adressrymdens layout. Använder RDRAND om CPU:n har det.
pub fn random_pages(max_pages: u64) -> u64 {
    arch::random_u64() % max_pages.max(1)
}

/// Hela uppstarten av minneshanteringen. Körs en gång, tidigt.
pub fn init() {
    let hhdm = crate::limine::HHDM.response().expect("HHDM saknas").offset;
    HHDM_OFFSET.store(hhdm, Ordering::Relaxed);

    frame::init();
    arch::paging::init();
    pool::init();
    heap::init();
}

/// Återta bootladdarens minne (Limines sidtabeller, minneskarta, startstack).
/// Får anropas först när inget längre läser Limines svar: det som behövs
/// kopieras först (`limine::keep_and_release`), och efteråt stoppar
/// `Request::response` alla läsningar. Kärnan kör sedan länge på egna
/// sidtabeller och egen stack. Måste ske efter att andra kärnor startats
/// (SMP via Limine väntar i bootladdarens minne). Med `free == false` (en AP
/// hann inte lämna bootladdarens minne) kopieras svaren ändå, men minnet
/// behålls och händelsen blir en varning. Returnerar återtagna byte.
pub fn reclaim_bootloader(free: bool) -> u64 {
    let mut pages = 0;
    for e in crate::limine::keep_and_release() {
        if free && e.kind == crate::limine::MEMMAP_BOOTLOADER_RECLAIMABLE {
            pages += frame::add_free(e.base, e.base + e.length);
        }
    }
    use crate::event::{Event, EventId, Key, Severity};
    let severity = if free { Severity::Info } else { Severity::Warning };
    Event::new(EventId::MemoryReclaimed, severity).with(Key::ReclaimedKib, pages * PAGE_SIZE / 1024).emit();
    RECLAIMED_BYTES.store(pages * PAGE_SIZE, Ordering::Relaxed);
    pages * PAGE_SIZE
}

static RECLAIMED_BYTES: AtomicU64 = AtomicU64::new(0);

/// Byte som återtogs från bootladdaren.
pub fn reclaimed_bytes() -> u64 {
    RECLAIMED_BYTES.load(Ordering::Relaxed)
}

/// Resultat av W^X-granskningen (se `arch::paging::audit`).
#[derive(Default, Clone, Copy, PartialEq, Eq, Debug)]
pub struct WxAudit {
    /// Antal mappningar som granskades.
    pub mappings: u64,
    /// Fysiska sidor (4 KiB) som är körbara någonstans.
    pub exec_pages: u64,
    /// Mappningar som själva är både skrivbara och körbara. Ska vara 0.
    pub virtual_wx: u64,
    /// Körbara fysiska sidor som också är skrivbara via en annan adress. Ska vara 0.
    pub physical_wx: u64,
    /// Avsiktliga JIT-dubbelmappningar (kontrollerat undantag). 0 utanför självtestet.
    pub jit_aliases: u64,
}

impl WxAudit {
    pub fn ok(&self) -> bool {
        self.virtual_wx == 0 && self.physical_wx == 0
    }
}

#[derive(Default)]
pub struct Stats {
    pub phys_total: u64,
    pub phys_free: u64,
    pub heap_size: u64,
    pub heap_used: u64,
    pub page_tables: u64,
    pub huge_pages: u64,
}

pub fn stats() -> Stats {
    let (total, free) = frame::stats();
    let (heap_size, heap_used) = heap::stats();
    let (page_tables, huge_pages) = arch::paging::stats();
    Stats { phys_total: total * PAGE_SIZE, phys_free: free * PAGE_SIZE, heap_size, heap_used, page_tables, huge_pages }
}
