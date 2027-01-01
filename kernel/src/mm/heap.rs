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
use crate::sync::{MAX_CPUS, Mutex};
use core::alloc::{GlobalAlloc, Layout};
use core::ptr::NonNull;
use core::sync::atomic::{AtomicPtr, AtomicUsize, Ordering::Relaxed};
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

/// Mappa `[start, end)` med nya sidor, allt eller inget (DOS-032). Går det
/// inte hela vägen tas sidorna som hann mappas bort igen och lämnas
/// tillbaka, så att heapens slut och de mappade sidorna alltid stämmer
/// överens: nästa försök att växa börjar på en omappad sida och kan lyckas
/// när minnet räcker igen.
fn map_range(start: u64, end: u64) -> bool {
    let mut v = start;
    while v < end {
        let ok = !inject_grow_fault() && match frame::alloc() {
            None => false,
            Some(block) => match arch::paging::map(v, block.phys(), PAGE_SIZE, MapFlags::RW) {
                Ok(()) => {
                    // Mappningen äger sidan nu.
                    let _ = block.into_raw();
                    true
                }
                Err(_) => {
                    frame::free_block(block);
                    false
                }
            },
        };
        if !ok {
            let mut u = start;
            while u < v {
                if let Some(phys) = arch::paging::unmap(u) {
                    // SAFETY: sidan mappades ovan (into_raw) och är nu borta
                    // ur alla kärnors TLB:er (`unmap` gör shootdown).
                    unsafe { frame::free_raw(phys, 0) };
                }
                u += PAGE_SIZE;
            }
            return false;
        }
        v += PAGE_SIZE;
    }
    true
}

/// Felinjektion för självtestet `heap_grow_fault`: så många sidor till
/// mappas, sedan misslyckas nästa (en gång). `u64::MAX` = av.
static GROW_FAULT_AFTER: core::sync::atomic::AtomicU64 = core::sync::atomic::AtomicU64::new(u64::MAX);

fn inject_grow_fault() -> bool {
    use core::sync::atomic::Ordering;
    let n = GROW_FAULT_AFTER.load(Ordering::Relaxed);
    if n == u64::MAX {
        return false;
    }
    if n == 0 {
        GROW_FAULT_AFTER.store(u64::MAX, Ordering::Relaxed);
        return true;
    }
    GROW_FAULT_AFTER.store(n - 1, Ordering::Relaxed);
    false
}

/// Låt nästa tillväxt misslyckas efter `pages` mappade sidor (självtest).
#[cfg(feature = "selftest")]
pub fn fail_next_grow_after(pages: u64) {
    GROW_FAULT_AFTER.store(pages, core::sync::atomic::Ordering::Relaxed);
}

/// Felinjektion för självtester (DOS-033): nästa allokering av exakt
/// `FAIL_SIZE` byte (på kärnan `FAIL_CPU`, eller vilken som helst om den är
/// `u64::MAX`) misslyckas, en gång. 0 = av. Kostar en atomisk läsning per
/// allokering när den är av.
static FAIL_SIZE: core::sync::atomic::AtomicU64 = core::sync::atomic::AtomicU64::new(0);
static FAIL_CPU: core::sync::atomic::AtomicU64 = core::sync::atomic::AtomicU64::new(u64::MAX);

/// Låt nästa allokering av `size` byte misslyckas, en gång (självtest).
/// `cpu`: bara på den kärnan (för storlekar som annan kod också använder;
/// testet måste då köra bundet till kärnan). 0 = stäng av.
#[cfg(feature = "selftest")]
pub fn fail_next_alloc(size: usize, cpu: Option<usize>) {
    use core::sync::atomic::Ordering;
    FAIL_CPU.store(cpu.map_or(u64::MAX, |c| c as u64), Ordering::SeqCst);
    FAIL_SIZE.store(size as u64, Ordering::SeqCst);
}

/// Out of memory at each step of a call (self-tests): the allocations and pages that one thread takes, counted, of which one fails.
/// Whose they are is told by the stack, which needs no lock.
#[cfg(feature = "selftest")]
pub mod step_fault {
    use core::sync::atomic::{AtomicU64, Ordering::SeqCst};

    static STACK: AtomicU64 = AtomicU64::new(u64::MAX);
    static LEFT: AtomicU64 = AtomicU64::new(0);

    fn stack() -> u64 {
        let here = 0u8;
        super::super::stack::slot_of(core::ptr::from_ref(&here) as u64)
    }

    /// The calling thread's allocation number `step` from now, counted from 0, fails.
    pub fn arm(step: u64) {
        LEFT.store(step + 1, SeqCst);
        STACK.store(stack(), SeqCst);
    }

    /// Off again. Whether one failed.
    pub fn disarm() -> bool {
        STACK.store(u64::MAX, SeqCst);
        LEFT.swap(0, SeqCst) == 0
    }

    pub fn fails() -> bool {
        STACK.load(SeqCst) != u64::MAX
            && STACK.load(SeqCst) == stack()
            && LEFT.try_update(SeqCst, SeqCst, |left| left.checked_sub(1)) == Ok(1)
    }
}

fn inject_alloc_fault(size: usize) -> bool {
    use core::sync::atomic::Ordering;
    #[cfg(feature = "selftest")]
    if step_fault::fails() {
        return true;
    }
    let want = FAIL_SIZE.load(Ordering::Relaxed);
    if want == 0 || want != size as u64 {
        return false;
    }
    let cpu = FAIL_CPU.load(Ordering::SeqCst);
    if cpu != u64::MAX && cpu != arch::cpu_index() as u64 {
        return false;
    }
    // Bara en gång, även om två kärnor kommer hit samtidigt.
    FAIL_SIZE.compare_exchange(want, 0, Ordering::SeqCst, Ordering::Relaxed).is_ok()
}

/// Heapens slut (första omappade sidan efter heapen), för självtestet.
#[cfg(feature = "selftest")]
pub fn end() -> u64 {
    HEAP.0.lock().as_ref().map_or(0, |st| st.end)
}

pub fn init() {
    // Hoppa över första sidan i platsen (skyddssida) och slumpa startpunkten.
    let base = slot_base(SLOT_HEAP) + PAGE_SIZE + super::random_pages(1 << 24) * PAGE_SIZE;
    let end = base + INITIAL_SIZE;
    assert!(map_range(base, end), "could not create heap");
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

/// Memory for one allocation that must not fail, already taken: see `for_next_alloc`. One place for each CPU, with the block's layout.
struct Ready {
    block: AtomicPtr<u8>,
    size: AtomicUsize,
    align: AtomicUsize,
}
static READY: [Ready; MAX_CPUS] = [const { Ready { block: AtomicPtr::new(core::ptr::null_mut()), size: AtomicUsize::new(0), align: AtomicUsize::new(0) } }; MAX_CPUS];
/// How many of them hold a block. Nearly always 0, which is all that an ordinary allocation looks at.
static READY_COUNT: AtomicUsize = AtomicUsize::new(0);

/// Run `f`, whose first allocation with `layout` gets `block`. For what the standard library allocates without a way to say
/// that it failed (`try_arc`).
///
/// # Safety
/// `block` was allocated with `layout`, and nothing else has it.
pub unsafe fn for_next_alloc<R>(block: NonNull<u8>, layout: Layout, f: impl FnOnce() -> R) -> R {
    // Nothing else runs on this CPU meanwhile, so nobody else can take the block.
    crate::sync::without_interrupts(|| {
        let ready = &READY[arch::cpu_index()];
        ready.size.store(layout.size(), Relaxed);
        ready.align.store(layout.align(), Relaxed);
        ready.block.store(block.as_ptr(), Relaxed);
        READY_COUNT.fetch_add(1, Relaxed);
        let result = f();
        let left = ready.block.swap(core::ptr::null_mut(), Relaxed);
        if !left.is_null() {
            READY_COUNT.fetch_sub(1, Relaxed);
            // SAFETY: it is the caller's block, which `f` did not take.
            unsafe { HEAP.dealloc_inner(left, layout) };
        }
        result
    })
}

fn take_ready(layout: Layout) -> Option<*mut u8> {
    // The count is this CPU's own when it matters: `for_next_alloc` raised it here, with interrupts off.
    if READY_COUNT.load(Relaxed) == 0 || arch::interrupts_enabled() {
        return None;
    }
    let ready = &READY[arch::cpu_index()];
    if ready.size.load(Relaxed) != layout.size() || ready.align.load(Relaxed) != layout.align() {
        return None;
    }
    let block = ready.block.swap(core::ptr::null_mut(), Relaxed);
    if block.is_null() {
        return None;
    }
    READY_COUNT.fetch_sub(1, Relaxed);
    Some(block)
}

impl KernelHeap {
    unsafe fn alloc_inner(&self, layout: Layout) -> *mut u8 {
        if let Some(block) = take_ready(layout) {
            return block;
        }
        if inject_alloc_fault(layout.size()) {
            return core::ptr::null_mut();
        }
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
