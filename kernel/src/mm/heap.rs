//! Kärnans heap: gör att `Box`, `Vec` och `String` fungerar i kärnan.
//!
//! - Ligger i en egen del av adressrymden med slumpad start (en form av ASLR).
//! - Sidan före heapen är aldrig mappad (skyddssida), och sidan efter slutet är
//!   omappad tills heapen växer.
//! - Växer automatiskt i steg om minst 256 KiB, upp till `MAX_SIZE`.
//! - Allt som frigörs skrivs över med nollor, så gammal data (lösenord,
//!   nycklar) inte ligger kvar och kan läcka via en bugg.
//!
//! Små allokeringar (upp till 1 KiB) går till slab-cacharna (`slab.rs`), som
//! lånar sina sidor härifrån. Resten använder `linked_list_allocator` (enkel,
//! beprövad). Valet görs från storlek och justering, så samma `Layout` går
//! alltid samma väg vid både allokering och frigöring.

use super::{MapFlags, PAGE_SIZE, SLOT_HEAP, align_up, frame, slot_base};
use crate::arch;
use crate::sync::Mutex;
use core::alloc::{GlobalAlloc, Layout};
use core::ptr::NonNull;
use linked_list_allocator::Heap;

const INITIAL_SIZE: u64 = 1024 * 1024;
const GROW_STEP: u64 = 256 * 1024;
const MAX_SIZE: u64 = 1 << 30;

struct State {
    heap: Heap,
    slab: super::slab::Cache,
    base: u64,
    end: u64,
}

pub struct KernelHeap(Mutex<Option<State>>);

#[global_allocator]
static HEAP: KernelHeap = KernelHeap(Mutex::new(None));

fn map_range(start: u64, end: u64) -> bool {
    let mut v = start;
    while v < end {
        let Some(block) = frame::alloc() else { return false };
        if arch::paging::map(v, block.phys(), PAGE_SIZE, MapFlags::RW).is_err() {
            frame::free_block(block);
            return false;
        }
        // Mappningen äger sidan nu (heapen lämnar aldrig tillbaka sidor).
        let _ = block.into_raw();
        v += PAGE_SIZE;
    }
    true
}

pub fn init() {
    // Hoppa över första sidan i platsen (skyddssida) och slumpa startpunkten.
    let base = slot_base(SLOT_HEAP) + PAGE_SIZE + super::random_pages(1 << 24) * PAGE_SIZE;
    let end = base + INITIAL_SIZE;
    assert!(map_range(base, end), "kunde inte skapa heap");
    let mut heap = Heap::empty();
    unsafe { heap.init(base as *mut u8, INITIAL_SIZE as usize) };
    *HEAP.0.lock() = Some(State { heap, slab: super::slab::Cache::new(), base, end });
    BASE.store(base, core::sync::atomic::Ordering::Relaxed);
}

const SLAB_PAGE: Layout = match Layout::from_size_align(PAGE_SIZE as usize, PAGE_SIZE as usize) {
    Ok(l) => l,
    Err(_) => panic!(),
};

impl State {
    fn alloc_big(&mut self, layout: Layout) -> *mut u8 {
        if let Ok(p) = self.heap.allocate_first_fit(layout) {
            return p.as_ptr();
        }
        // Växa: mappa fler sidor direkt efter nuvarande slut.
        let need = align_up((layout.size() + layout.align()) as u64, PAGE_SIZE).max(GROW_STEP);
        if self.end - self.base + need > MAX_SIZE || !map_range(self.end, self.end + need) {
            return core::ptr::null_mut();
        }
        unsafe { self.heap.extend(need as usize) };
        self.end += need;
        self.heap.allocate_first_fit(layout).map(|p| p.as_ptr()).unwrap_or(core::ptr::null_mut())
    }
}

unsafe impl GlobalAlloc for KernelHeap {
    unsafe fn alloc(&self, layout: Layout) -> *mut u8 {
        unsafe { self.alloc_inner(layout) }
    }

    unsafe fn dealloc(&self, ptr: *mut u8, layout: Layout) {
        unsafe { self.dealloc_inner(ptr, layout) }
    }
}

impl KernelHeap {
    unsafe fn alloc_inner(&self, layout: Layout) -> *mut u8 {
        let mut guard = self.0.lock();
        let Some(st) = guard.as_mut() else { return core::ptr::null_mut() };
        match super::slab::class_for(layout.size(), layout.align()) {
            Some(class) => {
                if let Some(p) = st.slab.alloc(class) {
                    return p;
                }
                // Klassen behöver en ny slab: en sida från heapen.
                let page = st.alloc_big(SLAB_PAGE);
                if page.is_null() {
                    return page;
                }
                // SAFETY: sidan är nyss allokerad med SLAB_PAGE (4 KiB, sidjusterad).
                unsafe { st.slab.add_slab(class, page) };
                st.slab.alloc(class).unwrap_or(core::ptr::null_mut())
            }
            None => st.alloc_big(layout),
        }
    }

    unsafe fn dealloc_inner(&self, ptr: *mut u8, layout: Layout) {
        let mut guard = self.0.lock();
        let Some(st) = guard.as_mut() else { return };
        match super::slab::class_for(layout.size(), layout.align()) {
            Some(class) => {
                // SAFETY: samma layout gav samma klass vid allokeringen.
                if let Some(page) = unsafe { st.slab.free(class, ptr) } {
                    unsafe { st.heap.deallocate(NonNull::new_unchecked(page), SLAB_PAGE) };
                }
            }
            None => unsafe {
                core::ptr::write_bytes(ptr, 0, layout.size());
                st.heap.deallocate(NonNull::new_unchecked(ptr), layout);
            },
        }
    }
}

/// (storlek, använt) i byte
pub fn stats() -> (u64, u64) {
    match HEAP.0.lock().as_ref() {
        Some(st) => (st.heap.size() as u64, st.heap.used() as u64),
        None => (0, 0),
    }
}

/// Heapens början, för felhanteraren som inte får ta heapens lås (det kan
/// hållas av koden som kraschade). Sätts en gång.
static BASE: core::sync::atomic::AtomicU64 = core::sync::atomic::AtomicU64::new(0);

pub fn base() -> u64 {
    BASE.load(core::sync::atomic::Ordering::Relaxed)
}

/// Sidan precis före heapen (alltid omappad).
pub fn is_guard(addr: u64) -> bool {
    let b = base();
    b != 0 && addr >= b - PAGE_SIZE && addr < b
}

/// Statistik per storleksklass i slab-cacharna.
pub fn slab_stats() -> [super::slab::ClassStats; super::slab::CLASSES.len()] {
    match HEAP.0.lock().as_ref() {
        Some(st) => st.slab.stats(),
        None => super::slab::Cache::new().stats(),
    }
}
