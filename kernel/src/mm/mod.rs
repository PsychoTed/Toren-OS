//! Minneshantering (arkitekturoberoende del).
//!
//! Ordning vid start (se `init`):
//! 1. `frame`  – buddy-allokator för fysiska sidor, byggd från Limines minneskarta.
//! 2. `arch::paging` – egna sidtabeller med W^X, kärnan mappas sektion för sektion.
//! 3. `stack`  – egna stackar med skyddssidor (guard pages).
//! 4. `heap`   – kärnans heap (`alloc`), växer vid behov, nollställer vid free.
//!    Små allokeringar (≤ 1 KiB) går till slab-cachar (`slab`) ovanpå heapen.
//! 6. `pool`   – beskrivning av minnespooler (systemminne, bildbuffert, senare VRAM).
//!
//! Undre halvan (PML4 0–255) är användarläge, egen per process
//! (`addrspace`, 0.4). Övre halvan (kärnan) är gemensam, och dess PML4-poster
//! skapas vid start och fryses (`arch::paging::freeze_kernel_half`):
//!
//! | PML4-plats | Innehåll                                     |
//! |------------|----------------------------------------------|
//! | 256–399    | HHDM: hela fysiska minnet (läs/skriv, aldrig kör) |
//! | 400        | heap (slumpad start, skyddssida före)         |
//! | 401        | stackar (skyddssida under varje stack)        |
//! | 511        | kärnans kod och data (slumpad av Limine, KASLR) |

pub mod addrspace;
pub mod given_back;
#[cfg(feature = "selftest")]
pub mod account_test;
#[cfg(feature = "selftest")]
pub mod copy_test;
pub mod frame;
pub mod heap;
#[cfg(feature = "selftest")]
pub mod lend_test;
pub mod memobj;
#[cfg(feature = "selftest")]
pub mod on_demand_test;
pub mod pool;
pub mod slab;
pub mod stack;
#[cfg_attr(not(target_arch = "x86_64"), allow(dead_code))]
pub mod stow;
#[cfg(all(feature = "selftest", target_arch = "x86_64"))]
pub mod stow_test;
pub mod tryarc;

use crate::arch;
use frame::Reserve;
use core::sync::atomic::{AtomicU64, Ordering};

pub const PAGE_SIZE: u64 = 4096;

pub(crate) fn allocator_boot_map(
    map: &crate::limine::MemmapResponse,
) -> impl Iterator<Item = crate::limine::MemmapEntry> + Clone + '_ {
    let entries = map.entries().copied();
    #[cfg(all(feature = "selftest", target_arch = "x86_64"))]
    let entries = {
        const BANK_HOLE: u64 = 2 << 20;
        let sparse = crate::test::sparse_memory_case();
        let split = move |entry: crate::limine::MemmapEntry, start: u64| {
            let end = entry.base.saturating_add(entry.length);
            let hole_start = start.max(entry.base);
            let hole_end = (start + BANK_HOLE).min(end);
            if !sparse || entry.kind != crate::limine::MEMMAP_USABLE || hole_start >= hole_end {
                return [Some(entry), None, None].into_iter().flatten();
            }
            [
                Some(crate::limine::MemmapEntry { length: hole_start - entry.base, ..entry }),
                Some(crate::limine::MemmapEntry {
                    base: hole_start, length: hole_end - hole_start, kind: crate::limine::MEMMAP_RESERVED,
                }),
                Some(crate::limine::MemmapEntry { base: hole_end, length: end - hole_end, ..entry }),
            ].into_iter().flatten()
        };
        entries
            .flat_map(move |entry| split(entry, 4 << 30))
            .flat_map(move |entry| split(entry, 8 << 30))
    };
    entries.filter(|entry| entry.length != 0)
}

/// Startadress för en plats i PML4 (varje plats = 512 GiB).
pub const fn slot_base(slot: u64) -> u64 {
    0xffff_0000_0000_0000 | (slot << 39)
}

pub const SLOT_HEAP: u64 = 400;
pub const SLOT_STACKS: u64 = 401;

// Well above the randomized heap and its growth limit, in an existing slot.
pub const TEST_MAPPING_BASE: u64 = slot_base(SLOT_HEAP) + (256 << 30);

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
    /// Adressen är redan mappad till en annan fysisk adress, med ett annat
    /// cacheläge, körbar, eller med färre rättigheter än begärt (DOS-017).
    Conflict,
    /// Tomt område, överströmning, eller utanför HHDM-fönstret (DOS-017).
    InvalidRange,
    /// Flaggor som inte får användas här (t.ex. körbart eller användarläge i HHDM).
    InvalidFlags,
    /// Mappningen skulle kräva en ny PML4-post i kärnhalvan efter att den
    /// frysts (0.4, se `arch::paging::freeze_kernel_half`).
    KernelSlotMissing,
}

/// Mappa ett fysiskt område (t.ex. ACPI-tabeller eller enhetsregister) i
/// HHDM och returnera den virtuella adressen (DOS-017).
///
/// - **Befintliga mappningar kontrolleras.** En sida som redan är mappad
///   (t.ex. RAM i HHDM, eller en tidigare `map_phys`) godtas bara om den pekar
///   på samma fysiska sida, har **exakt** det begärda cacheläget, inte är
///   körbar och har minst de begärda rättigheterna. Ett okachat
///   enhetsregister får alltså aldrig en cachebar mappning, och tvärtom.
///   Annars `Err(Conflict)`. En skrivbar mappning godtas när bara läsning
///   begärts (RAM i HHDM är alltid läs + skriv).
/// - **Allt eller inget.** Först kontrolleras hela området, sedan mappas de
///   sidor som saknas. Misslyckas en mappning tas sidorna som det här anropet
///   mappat bort igen (med TLB-shootdown), och befintliga sidor rörs inte.
/// - Körbart och användarläge vägras (`InvalidFlags`), liksom tomma områden,
///   överströmning och områden utanför HHDM-fönstret (`InvalidRange`).
///
/// Låsordning: `MAP_PHYS` → sidtabellerna → `mm::frame`. Bitkartan över egna
/// sidor allokeras innan låset tas.
pub fn map_phys(phys: u64, len: u64, flags: MapFlags) -> Result<*mut u8, MapError> {
    use alloc::vec::Vec;
    if flags.exec || flags.user {
        return Err(MapError::InvalidFlags);
    }
    if len == 0 {
        return Err(MapError::InvalidRange);
    }
    let start = align_down(phys, PAGE_SIZE);
    let end = phys
        .checked_add(len)
        .and_then(|e| e.checked_add(PAGE_SIZE - 1))
        .map(|e| align_down(e, PAGE_SIZE))
        .ok_or(MapError::InvalidRange)?;
    // HHDM-fönstret slutar där heapens plats börjar.
    if hhdm_offset().checked_add(end).is_none_or(|v| v > slot_base(SLOT_HEAP)) {
        return Err(MapError::InvalidRange);
    }
    if flags.write && arch::pci::ecam_overlaps(start, end) {
        return Err(MapError::Conflict);
    }
    let pages = (end - start) / PAGE_SIZE;
    // Vilka sidor det här anropet mappat (för återställning vid fel).
    let mut ours: Vec<u64> = Vec::new();
    ours.try_reserve_exact(pages.div_ceil(64) as usize).map_err(|_| MapError::OutOfMemory)?;
    ours.resize(pages.div_ceil(64) as usize, 0);

    let _g = MAP_PHYS.lock();
    // 1. Kontrollera allt innan något ändras.
    for i in 0..pages {
        let p = start + i * PAGE_SIZE;
        if let Some(existing) = arch::paging::mapping(p + hhdm_offset()) {
            check_existing(existing, p, flags)?;
        }
    }
    // 2. Mappa det som saknas. Inget annat mappar i HHDM-fönstret efter
    //    uppstarten (`MAP_PHYS` hålls), så det som saknades saknas fortfarande.
    let mut new_pages = 0u64;
    for i in 0..pages {
        let p = start + i * PAGE_SIZE;
        let v = p + hhdm_offset();
        if arch::paging::mapping(v).is_some() {
            continue;
        }
        // Felinjektion för självtestet (`MAP_PHYS_FAIL_AT`).
        let injected = MAP_PHYS_FAIL_AT.load(Ordering::Relaxed) == new_pages;
        new_pages += 1;
        let r = if injected { Err(MapError::OutOfMemory) } else { arch::paging::map(v, p, PAGE_SIZE, flags) };
        match r {
            Ok(()) => ours[(i / 64) as usize] |= 1 << (i % 64),
            Err(e) => {
                for j in 0..i {
                    if ours[(j / 64) as usize] & (1 << (j % 64)) != 0 {
                        arch::paging::unmap(start + j * PAGE_SIZE + hhdm_offset());
                    }
                }
                return Err(e);
            }
        }
    }
    Ok(phys_to_virt(phys))
}

static MAP_PHYS: crate::sync::Mutex<()> = crate::sync::Mutex::new(());

/// Felinjektion (bara självtestet): nästa `map_phys` misslyckas när den ska
/// mappa sin n:te nya sida (räknat från 0). `u64::MAX` = av.
static MAP_PHYS_FAIL_AT: AtomicU64 = AtomicU64::new(u64::MAX);

/// Kör `f` med felinjektion i `map_phys` (se `MAP_PHYS_FAIL_AT`).
#[cfg(feature = "selftest")]
pub fn with_map_phys_failure<R>(at: u64, f: impl FnOnce() -> R) -> R {
    MAP_PHYS_FAIL_AT.store(at, Ordering::Relaxed);
    let r = f();
    MAP_PHYS_FAIL_AT.store(u64::MAX, Ordering::Relaxed);
    r
}

/// Godtas en befintlig mappning för `map_phys`? (Se regeln där.)
fn check_existing(existing: (u64, MapFlags), phys: u64, want: MapFlags) -> Result<(), MapError> {
    let (at, have) = existing;
    let ok = at == phys && have.cache == want.cache && !have.exec && !have.user && (have.write || !want.write);
    if ok { Ok(()) } else { Err(MapError::Conflict) }
}

/// Slumptal för adressrymdens layout. Använder RDRAND om CPU:n har det.
/// `Box::new` som kan misslyckas: `Err(value)` tillbaka om heapen inte
/// räcker, i stället för att kärnan stannar (DOS-033). `Box::try_new` är
/// fortfarande instabil.
pub fn try_box<T>(value: T) -> Result<alloc::boxed::Box<T>, T> {
    let layout = core::alloc::Layout::new::<T>();
    if layout.size() == 0 {
        // Ingen allokering för typer utan storlek.
        return Ok(alloc::boxed::Box::new(value));
    }
    // SAFETY: storleken är inte 0.
    let p = unsafe { alloc::alloc::alloc(layout) }.cast::<T>();
    if p.is_null() {
        return Err(value);
    }
    // SAFETY: `p` är allokerad med den globala allokatorn och `Layout::new::<T>()`,
    // precis som `Box` själv gör, och skrivs innan den används.
    unsafe {
        p.write(value);
        Ok(alloc::boxed::Box::from_raw(p))
    }
}

/// `Arc::new` that can fail, as `try_box`: `Err(value)` if the heap is out of memory. For what a program can make the kernel
/// allocate and that needs `Weak` too; without it `tryarc::TryArc` is simpler.
pub fn try_arc<T>(value: T) -> Result<alloc::sync::Arc<T>, T> {
    use core::alloc::Layout;
    // An `Arc` holds two counters and then the value. Should the standard library change that, it gets its memory as before.
    let Ok((layout, _)) = Layout::new::<[usize; 2]>().extend(Layout::new::<T>()) else { return Err(value) };
    let layout = layout.pad_to_align();
    // SAFETY: its size is not 0, with two counters in it.
    let Some(block) = core::ptr::NonNull::new(unsafe { alloc::alloc::alloc(layout) }) else { return Err(value) };
    // SAFETY: allocated with this layout just now.
    Ok(unsafe { heap::for_next_alloc(block, layout, || alloc::sync::Arc::new(value)) })
}

/// Like `try_box`, but the value is built where it will live: `init` gets
/// the uninitialised allocation. For large values (kilobytes), which would
/// otherwise be built on the small kernel stack and copied. `None` if the
/// heap is out of memory.
///
/// # Safety
/// `init` must initialise every field of the `T` behind the pointer (and
/// read nothing from it first).
pub unsafe fn try_box_init<T>(init: impl FnOnce(*mut T)) -> Option<alloc::boxed::Box<T>> {
    let layout = core::alloc::Layout::new::<T>();
    assert!(layout.size() != 0, "try_box_init: zero-sized type");
    // SAFETY: the size is not 0.
    let p = unsafe { alloc::alloc::alloc(layout) }.cast::<T>();
    if p.is_null() {
        return None;
    }
    init(p);
    // SAFETY: allocated with the global allocator and `Layout::new::<T>()`
    // as `Box` does, and fully initialised by `init` (the caller's promise).
    Some(unsafe { alloc::boxed::Box::from_raw(p) })
}

pub fn random_pages(max_pages: u64) -> u64 {
    arch::random_u64() % max_pages.max(1)
}

/// Hela uppstarten av minneshanteringen. Körs en gång, tidigt.
pub fn init() {
    let hhdm = crate::limine::HHDM.response().expect("HHDM missing").offset;
    #[cfg(target_arch = "x86_64")]
    arch::paging::validate_direct_map(hhdm);
    HHDM_OFFSET.store(hhdm, Ordering::Relaxed);

    frame::init();
    #[cfg(all(feature = "selftest", target_arch = "x86_64"))]
    if crate::test::high_memory_case() {
        frame::check_bootstrap_zone();
    }
    arch::paging::init();
    #[cfg(target_arch = "x86_64")]
    frame::admit_high_memory();
    pool::init();
    heap::init();
    memobj::init();
    arch::paging::freeze_kernel_half();
}

/// Release ACPI reclaimable memory. ACPI NVS and reserved pages are excluded.
///
/// # Safety
/// All consumers must have copied the ACPI data they need into kernel memory.
pub unsafe fn reclaim_acpi() -> u64 {
    (unsafe { frame::reclaim_acpi() }) * PAGE_SIZE
}

/// Återta bootladdarens minne (Limines sidtabeller, minneskarta, startstack).
/// Det som behövs kopieras först (`limine::keep_and_release`), och efteråt
/// stoppar `Request::response` alla läsningar. Med `free == false` (en AP
/// hann inte lämna bootladdarens minne, eller parkerades) kopieras svaren
/// ändå, men minnet behålls och händelsen blir en varning. Bara sidor som
/// minneskartan kallade återvinningsbara kan återtas (DOS-022). Returnerar
/// återtagna byte.
///
/// # Safety
/// Kärnan kör sedan länge på egna sidtabeller och egen stack, och med
/// `free == true` står ingen annan kärna kvar i bootladdarens minne
/// (`arch::smp::bootloader_memory_unused`). Övriga kärnor måste alltså ha
/// startats först (SMP via Limine väntar i bootladdarens minne).
pub unsafe fn reclaim_bootloader(free: bool, retain_for_diagnostics: bool) -> u64 {
    crate::limine::keep_and_release();
    // SAFETY: enligt villkoren ovan, och svaren är kopierade.
    let pages = if free { unsafe { frame::reclaim_bootloader() } } else { 0 };
    use crate::event::{Event, EventId, Key, Severity};
    let severity = if free || retain_for_diagnostics { Severity::Info } else { Severity::Warning };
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
}

impl WxAudit {
    pub fn ok(&self) -> bool {
        self.virtual_wx == 0 && self.physical_wx == 0
    }
}

#[derive(Default)]
pub struct Stats {
    pub phys_total: u64,
    /// What an allocation can get: free, and not promised to a program.
    pub phys_free: u64,
    /// Promised to programs that have not touched it yet.
    pub phys_promised: u64,
    pub heap_size: u64,
    pub heap_used: u64,
    pub page_tables: u64,
    pub huge_pages: u64,
    /// What each account has, in pages.
    pub charged: frame::Charged,
}

pub fn stats() -> Stats {
    let (total, free) = frame::stats();
    let promised = frame::promised();
    let free = free.min(frame::unpromised());
    let (heap_size, heap_used) = heap::stats();
    let (page_tables, huge_pages) = arch::paging::stats();
    Stats { phys_total: total * PAGE_SIZE, phys_free: free * PAGE_SIZE, phys_promised: promised * PAGE_SIZE, heap_size, heap_used, page_tables, huge_pages, charged: frame::charged() }
}

/// The least that the kernel's own allocations have left of the reserve.
const RESERVE_FOR_KERNEL: u64 = (32 << 20) / PAGE_SIZE;
/// What the programs of `Account::Trusted` need: the compositor all that it may have (64 MiB and the frames below),
/// the others together 48 MiB. Measured in QEMU with four windows that fill a 1920 x 1080 screen: 46 and 47 MiB.
const RESERVE_FOR_PROGRAMS: u64 = ((64 + 48) << 20) / PAGE_SIZE;
/// Whole frames of the screen that the compositor may have besides (GUI-097, GUI-123).
const RESERVE_FRAMES: u64 = 3;

/// What is kept for the kernel and the programs of `Account::Trusted` when there are `total` pages of memory, and a
/// frame of the screen is `frame` pages (ADR-0039, section 1). Together at most a quarter. What the file service holds for
/// ordinary programs is their memory, but the page tables for it are its own (DOS-351).
const fn reserve_of(total: u64, frame: u64) -> Reserve {
    let share = total / 50;
    let kernel = if share > RESERVE_FOR_KERNEL { share } else { RESERVE_FOR_KERNEL };
    let trusted = RESERVE_FOR_PROGRAMS + frame.saturating_mul(RESERVE_FRAMES) + addrspace::tables_to_lend(total);
    let (needed, most) = (trusted.saturating_add(kernel), total / 4);
    if needed <= most {
        return Reserve { kernel, trusted };
    }
    let kernel = most * kernel / needed;
    Reserve { kernel, trusted: most - kernel }
}

const _: () = {
    const MIB: u64 = (1 << 20) / PAGE_SIZE;
    // 4 bytes for each of 1920 x 1080 and 3840 x 2160 pixels.
    const FULL_HD: u64 = 2025;
    const UHD: u64 = 8100;
    let small = reserve_of(256 * MIB, FULL_HD);
    assert!(small.kernel + small.trusted == 64 * MIB && small.kernel > 10 * MIB);
    let laptop = reserve_of(1024 * MIB, FULL_HD);
    assert!(laptop.kernel == 32 * MIB && laptop.trusted == 112 * MIB + 3 * FULL_HD + 3 * MIB);
    let desktop = reserve_of(8192 * MIB, UHD);
    assert!(desktop.kernel == 8192 * MIB / 50 && desktop.trusted == 112 * MIB + 3 * UHD + 24 * MIB);
};

/// The system's reserve on this machine.
pub fn reserve() -> Reserve {
    reserve_of(frame::stats().0, crate::display::frame_pages())
}

/// How far a search went (`UserTables::next_used`).
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Search {
    Found(u64),
    /// Nothing up to the end.
    Nothing,
    /// Nothing before this address, and it has not looked further.
    GoOn(u64),
}
