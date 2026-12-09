//! Fysisk sidallokator: en buddy-allokator.
//!
//! Minnet delas i block om 2^k sidor (k = 0..=MAX_ORDER, dvs 4 KiB till 4 MiB).
//! Ett block som frigörs slås ihop med sin "kompis" (buddy) om den också är
//! ledig, så stora sammanhängande områden finns kvar (behövs för DMA och
//! stora sidor). Lediga block bildar dubbellänkade listor som lagras i själva
//! de lediga sidorna, så allokatorn kostar bara en byte metadata per sida.
//!
//! Säkerhet: varje block nollställs innan det lämnas ut. Ingen får se data
//! som någon annan lämnat kvar.
//!
//! Bootladdarens återvinningsbara minne (Limines sidtabeller, minneskarta och
//! startstack) läggs till när kärnan inte behöver det längre, se
//! `mm::reclaim_bootloader`. Metadatan dimensioneras för det från början.

use super::{PAGE_SIZE, phys_to_virt};
use crate::limine::{self, MEMMAP_BOOTLOADER_RECLAIMABLE, MEMMAP_USABLE};
use crate::sync::Mutex;

pub const MAX_ORDER: usize = 10;
const NONE: u64 = u64::MAX;
const NOT_FREE: u8 = 0xFF;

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
        self.set_meta(pfn, NOT_FREE);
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
        Some(pfn)
    }

    fn free(&mut self, mut pfn: u64, mut order: usize) {
        self.free += 1 << order;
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
            self.free(p, k);
            p += 1 << k;
        }
    }
}

pub fn init() {
    let map = limine::MEMMAP.response().expect("minneskarta saknas");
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
    let meta_entry = usable().find(|e| e.length / PAGE_SIZE >= meta_pages + 1).expect("för lite minne");
    let meta_phys = super::align_up(meta_entry.base, PAGE_SIZE);
    let meta_end = meta_phys + meta_pages * PAGE_SIZE;

    let mut b = BUDDY.lock();
    b.meta = phys_to_virt(meta_phys);
    b.frames = frames;
    unsafe { core::ptr::write_bytes(b.meta, NOT_FREE, frames as usize) };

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

/// Lägg till ett fysiskt område som ledigt (bootladdarens minne när det
/// återtas). Returnerar antal sidor.
pub fn add_free(start: u64, end: u64) -> u64 {
    let (s, e) = (super::align_up(start, PAGE_SIZE) / PAGE_SIZE, super::align_down(end, PAGE_SIZE) / PAGE_SIZE);
    let mut b = BUDDY.lock();
    if s >= e || e > b.frames {
        return 0;
    }
    b.add_range(s, e);
    e - s
}

/// Allokera 2^order sammanhängande, nollställda sidor. Returnerar fysisk adress.
pub fn alloc_order(order: usize) -> Option<u64> {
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
    Some(phys)
}

/// En nollställd sida.
pub fn alloc() -> Option<u64> {
    alloc_order(0)
}

pub fn free_order(phys: u64, order: usize) {
    BUDDY.lock().free(phys / PAGE_SIZE, order);
}

pub fn free(phys: u64) {
    free_order(phys, 0)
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
