//! Fysisk sidallokator: en buddy-allokator.
//!
//! Minnet delas i block om 2^k sidor (k = 0..=MAX_ORDER, dvs 4 KiB till 4 MiB).
//! Ett block som frigörs slås ihop med sin "kompis" (buddy) om den också är
//! ledig, så stora sammanhängande områden finns kvar (behövs för DMA och
//! stora sidor). Lediga block bildar dubbellänkade listor som lagras i själva
//! de lediga sidorna, så allokatorn kostar bara en byte metadata per sida.
//!
//! **Ägarskap (DOS-008).** `alloc_block` ger ett `PhysicalBlock` som inte går
//! att kopiera, och `free_block` tar det som värde, med rätt storlek. Där
//! blocket i stället ägs av en mappning (sidtabeller, heap, stackar) görs
//! övergången uttrycklig: `into_raw` lämnar ifrån sig ägarskapet och
//! `free_raw` (unsafe) tar tillbaka det.
//!
//! **Kontroll vid frigöring.** Metadatabyten säger för varje sida om den är
//! början på ett allokerat block (och dess storlek), inne i ett allokerat
//! block, ledig eller inte hanterad alls. `free` kräver att adressen är början
//! på ett allokerat block med exakt den storleken. Dubbel frigöring, fel
//! storlek, en adress mitt i ett block eller utanför hanterat minne stoppar
//! kärnan (`panic::bug`) innan något ändras, i stället för att förstöra de
//! fria listorna. Det kostar ingen extra metadata, bara att varje sida i ett
//! block märks när det delas ut och frigörs.
//!
//! Säkerhet: varje block nollställs innan det lämnas ut. Ingen får se data
//! som någon annan lämnat kvar.
//!
//! Bootladdarens återvinningsbara minne (Limines sidtabeller, minneskarta och
//! startstack) läggs till när kärnan inte behöver det längre, se
//! `mm::reclaim_bootloader`. Metadatan dimensioneras för det från början.
//!
//! **Vilket minne som får återtas (DOS-022).** Det finns ingen funktion som
//! lägger till ett godtyckligt område. Vid start märks varje sida som enligt
//! minneskartan är bootladdarens återvinningsbara minne `RECLAIMABLE`, och
//! `reclaim_bootloader` lägger till exakt de sidorna, en gång. Kärnans avbild,
//! allokatorns metadata, reserverat minne och allt annat som är `UNMANAGED`
//! kan aldrig hamna i de fria listorna. `reclaim_bootloader` är `unsafe`:
//! den som anropar lovar att ingen (bootladdaren, en annan kärna) längre
//! använder det minnet.

use super::{PAGE_SIZE, phys_to_virt};
use crate::limine::{self, MEMMAP_BOOTLOADER_RECLAIMABLE, MEMMAP_USABLE};
use crate::sync::Mutex;

pub const MAX_ORDER: usize = 10;
const NONE: u64 = u64::MAX;
// Metadata per sida:
// 0..=MAX_ORDER        början på ett ledigt block av den storleken
const ALLOC_HEAD: u8 = 0x40; // | order: början på ett allokerat block
const ALLOC_TAIL: u8 = 0x80; // inne i ett allokerat block
const RECLAIMABLE: u8 = 0xFD; // bootladdarens återvinningsbara minne, inte återtaget än
const FREE_TAIL: u8 = 0xFE; // inne i ett ledigt block
const UNMANAGED: u8 = 0xFF; // inte i allokatorn (kärnan, metadatan, ...)

#[repr(C)]
struct Node {
    next: u64,
    prev: u64,
}

struct Buddy {
    meta: *mut u8,
    frames: u64,
    heads: [u64; MAX_ORDER + 1],
    total: u64,
    free: u64,
}

unsafe impl Send for Buddy {}

static BUDDY: Mutex<Buddy> =
    Mutex::new(Buddy { meta: core::ptr::null_mut(), frames: 0, heads: [NONE; MAX_ORDER + 1], total: 0, free: 0 });

fn node(pfn: u64) -> *mut Node {
    phys_to_virt(pfn * PAGE_SIZE) as *mut Node
}

impl Buddy {
    fn meta(&self, pfn: u64) -> u8 {
        unsafe { *self.meta.add(pfn as usize) }
    }

    fn set_meta(&mut self, pfn: u64, v: u8) {
        unsafe { *self.meta.add(pfn as usize) = v };
    }

    fn push(&mut self, order: usize, pfn: u64) {
        let head = self.heads[order];
        unsafe {
            *node(pfn) = Node { next: head, prev: NONE };
            if head != NONE {
                (*node(head)).prev = pfn;
            }
        }
        self.heads[order] = pfn;
        self.set_meta(pfn, order as u8);
    }

    fn remove(&mut self, order: usize, pfn: u64) {
        let Node { next, prev } = unsafe { core::ptr::read(node(pfn)) };
        if prev != NONE {
            unsafe { (*node(prev)).next = next };
        } else {
            self.heads[order] = next;
        }
        if next != NONE {
            unsafe { (*node(next)).prev = prev };
        }
        self.set_meta(pfn, FREE_TAIL);
    }

    fn mark(&mut self, pfn: u64, order: usize, head: u8, tail: u8) {
        self.set_meta(pfn, head);
        for p in pfn + 1..pfn + (1 << order) {
            self.set_meta(p, tail);
        }
    }

    fn alloc(&mut self, order: usize) -> Option<u64> {
        let mut k = (order..=MAX_ORDER).find(|&k| self.heads[k] != NONE)?;
        let pfn = self.heads[k];
        self.remove(k, pfn);
        while k > order {
            k -= 1;
            self.push(k, pfn + (1 << k));
        }
        self.free -= 1 << order;
        self.mark(pfn, order, ALLOC_HEAD | order as u8, ALLOC_TAIL);
        Some(pfn)
    }

    /// Kontrollera att `pfn` är början på ett allokerat block om 2^order sidor.
    fn check_free(&self, pfn: u64, order: usize) -> Result<(), crate::panic::Bug> {
        use crate::panic::Bug;
        if order > MAX_ORDER || pfn >= self.frames || pfn & ((1 << order) - 1) != 0 {
            return Err(Bug::FrameInvalid);
        }
        match self.meta(pfn) {
            m if m == ALLOC_HEAD | order as u8 => Ok(()),
            m if m <= MAX_ORDER as u8 || m == FREE_TAIL => Err(Bug::FrameDoubleFree),
            _ => Err(Bug::FrameInvalid),
        }
    }

    /// Lägg tillbaka ett block (kontrollerat av anroparen) och slå ihop.
    fn free(&mut self, mut pfn: u64, mut order: usize) {
        self.free += 1 << order;
        self.mark(pfn, order, FREE_TAIL, FREE_TAIL);
        while order < MAX_ORDER {
            let buddy = pfn ^ (1 << order);
            if buddy >= self.frames || self.meta(buddy) != order as u8 {
                break;
            }
            self.remove(order, buddy);
            pfn = pfn.min(buddy);
            order += 1;
        }
        self.push(order, pfn);
    }

    fn add_range(&mut self, start: u64, end: u64) {
        let mut p = start;
        while p < end {
            let mut k = MAX_ORDER;
            while k > 0 && (p & ((1 << k) - 1) != 0 || p + (1 << k) > end) {
                k -= 1;
            }
            self.total += 1 << k;
            self.mark(p, k, ALLOC_HEAD | k as u8, ALLOC_TAIL);
            self.free(p, k);
            p += 1 << k;
        }
    }
}

pub fn init() {
    let map = limine::MEMMAP.response().expect("memory map missing");
    let usable = || map.entries().filter(|e| e.kind == MEMMAP_USABLE);

    // Högsta sidnumret vi hanterar avgör hur stor metadatan blir. Räkna med
    // bootladdarens minne också, det läggs till senare.
    let frames = map
        .entries()
        .filter(|e| e.kind == MEMMAP_USABLE || e.kind == MEMMAP_BOOTLOADER_RECLAIMABLE)
        .map(|e| (e.base + e.length) / PAGE_SIZE)
        .max()
        .unwrap_or(0);
    let meta_pages = super::align_up(frames, PAGE_SIZE) / PAGE_SIZE;

    // Ta metadatan från första lediga område som är stort nog.
    let meta_entry = usable().find(|e| e.length / PAGE_SIZE >= meta_pages + 1).expect("too little memory");
    let meta_phys = super::align_up(meta_entry.base, PAGE_SIZE);
    let meta_end = meta_phys + meta_pages * PAGE_SIZE;

    let mut b = BUDDY.lock();
    b.meta = phys_to_virt(meta_phys);
    b.frames = frames;
    unsafe { core::ptr::write_bytes(b.meta, UNMANAGED, frames as usize) };

    // Bootladdarens minne: märks nu, återtas senare (DOS-022).
    for e in map.entries().filter(|e| e.kind == MEMMAP_BOOTLOADER_RECLAIMABLE) {
        let start = super::align_up(e.base, PAGE_SIZE) / PAGE_SIZE;
        let end = super::align_down(e.base + e.length, PAGE_SIZE) / PAGE_SIZE;
        for p in start..end.min(frames) {
            b.set_meta(p, RECLAIMABLE);
        }
    }

    for e in usable() {
        let mut start = super::align_up(e.base, PAGE_SIZE);
        let end = super::align_down(e.base + e.length, PAGE_SIZE);
        if start == meta_phys {
            start = meta_end;
        }
        if start < end {
            b.add_range(start / PAGE_SIZE, end / PAGE_SIZE);
        }
    }
}

/// Lämna bootladdarens återvinningsbara minne till allokatorn: exakt de sidor
/// som märktes `RECLAIMABLE` vid start, och bara en gång (märkningen tas bort
/// när en sida läggs till). Returnerar antal sidor (0 vid ett andra anrop).
///
/// # Safety
/// Ingen får längre använda bootladdarens minne: kärnan kör på egna
/// sidtabeller och egen stack, Limines svar har kopierats
/// (`limine::keep_and_release`) och ingen annan kärna står kvar på Limines
/// stack, GDT, IDT eller sidtabeller (`arch::smp::bootloader_memory_unused`).
pub unsafe fn reclaim_bootloader() -> u64 {
    let mut b = BUDDY.lock();
    let mut pages = 0;
    let mut p = 0;
    while p < b.frames {
        if b.meta(p) != RECLAIMABLE {
            p += 1;
            continue;
        }
        let start = p;
        while p < b.frames && b.meta(p) == RECLAIMABLE {
            p += 1;
        }
        // Svep över tusentals sidor med låset taget: svara på TLB-shootdowns.
        crate::arch::smp_poll();
        b.add_range(start, p);
        pages += p - start;
    }
    pages
}

/// Första fysiska adressen ovanför allt minne som allokatorn hanterar.
pub fn max_phys() -> u64 {
    BUDDY.lock().frames * PAGE_SIZE
}

/// Vad allokatorn vet om en fysisk sida (för självtest och felsökning).
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
#[cfg_attr(not(feature = "selftest"), allow(dead_code))]
pub enum PageState {
    Free,
    Allocated,
    /// Bootladdarens minne som ännu inte återtagits.
    Reclaimable,
    /// Inte i allokatorn (kärnan, metadatan, reserverat, utanför RAM).
    Unmanaged,
}

#[cfg_attr(not(feature = "selftest"), allow(dead_code))]
pub fn page_state(phys: u64) -> PageState {
    let b = BUDDY.lock();
    let pfn = phys / PAGE_SIZE;
    if pfn >= b.frames {
        return PageState::Unmanaged;
    }
    match b.meta(pfn) {
        UNMANAGED => PageState::Unmanaged,
        RECLAIMABLE => PageState::Reclaimable,
        m if m <= MAX_ORDER as u8 || m == FREE_TAIL => PageState::Free,
        _ => PageState::Allocated,
    }
}

/// Ett ägt block om 2^order sammanhängande fysiska sidor. Går inte att
/// kopiera. Lämnas tillbaka med `free_block`, eller lämnar ifrån sig
/// ägarskapet med `into_raw`.
#[must_use = "a block dropped without free_block leaks"]
pub struct PhysicalBlock {
    phys: u64,
    order: u8,
}

impl PhysicalBlock {
    pub fn phys(&self) -> u64 {
        self.phys
    }

    pub fn order(&self) -> usize {
        self.order as usize
    }

    /// Lämna ifrån sig ägarskapet, t.ex. till en mappning eller sidtabell.
    /// Tillbaka med `free_raw` med samma storlek.
    pub fn into_raw(self) -> u64 {
        // Ingen Drop att hoppa över: värdet förbrukas, adressen lämnas ut.
        let PhysicalBlock { phys, .. } = self;
        phys
    }
}

/// Allokera 2^order sammanhängande, nollställda sidor.
pub fn alloc_block(order: usize) -> Option<PhysicalBlock> {
    if order > MAX_ORDER {
        return None;
    }
    let pfn = BUDDY.lock().alloc(order);
    let Some(pfn) = pfn else {
        let (_, free) = stats();
        use crate::event::{Event, EventId, Key, Severity};
        Event::new(EventId::MemoryAllocationFailed, Severity::Error)
            .with(Key::Requested, PAGE_SIZE << order)
            .with(Key::Available, free * PAGE_SIZE)
            .emit();
        return None;
    };
    let phys = pfn * PAGE_SIZE;
    unsafe { core::ptr::write_bytes(phys_to_virt(phys), 0, (PAGE_SIZE << order) as usize) };
    Some(PhysicalBlock { phys, order: order as u8 })
}

/// En nollställd sida.
pub fn alloc() -> Option<PhysicalBlock> {
    alloc_block(0)
}

/// Lämna tillbaka ett block.
pub fn free_block(block: PhysicalBlock) {
    let order = block.order();
    // SAFETY: blocket ägdes av `block`, som tas här.
    unsafe { free_raw(block.into_raw(), order) }
}

/// Lämna tillbaka ett block som lämnats ut med `into_raw`.
///
/// # Safety
/// `phys` och `order` ska komma från ett `PhysicalBlock` som lämnats ut med
/// `into_raw`, och ingen får använda sidorna efteråt. Dubbel frigöring, fel
/// storlek och adresser som inte är början på ett allokerat block upptäcks
/// och stoppar kärnan, men att sidorna fortfarande används av någon annan
/// kan allokatorn inte se.
pub unsafe fn free_raw(phys: u64, order: usize) {
    let mut b = BUDDY.lock();
    let pfn = phys / PAGE_SIZE;
    if !phys.is_multiple_of(PAGE_SIZE) {
        drop(b);
        crate::panic::bug(crate::panic::Bug::FrameInvalid);
    }
    if let Err(bug) = b.check_free(pfn, order) {
        drop(b);
        crate::panic::bug(bug);
    }
    b.free(pfn, order);
}

/// (totalt antal sidor, lediga sidor)
pub fn stats() -> (u64, u64) {
    let b = BUDDY.lock();
    (b.total, b.free)
}

/// Antal lediga block per storlek, för `mem -v`.
pub fn free_blocks() -> [u64; MAX_ORDER + 1] {
    let b = BUDDY.lock();
    let mut out = [0; MAX_ORDER + 1];
    for (k, slot) in out.iter_mut().enumerate() {
        let mut p = b.heads[k];
        while p != NONE {
            *slot += 1;
            p = unsafe { (*node(p)).next };
        }
    }
    out
}
