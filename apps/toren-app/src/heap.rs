// SPDX-License-Identifier: MIT OR Apache-2.0
//! The app's heap: private pages from a fixed range, handed to
//! `linked_list_allocator` (the toolkit, Cosmic Text and the app's state
//! live here). The first 16 MiB are mapped on the first allocation, so an
//! app may build its state (`Vec`, `String`, `Box`) before it calls
//! [`run`](crate::run). When an allocation does not fit, the heap maps more
//! pages right after its top and grows, up to [`RESERVE`]: a window frame
//! is width x height x 4 bytes (7.6 MiB maximized at 1920x1080, up to the
//! compositor's 16 MiB window cap on a 4K screen), and a canvas paints into
//! one more buffer of its own size, so a big window needs more than 16 MiB
//! (GUI-122). The kernel's per-process page budget is the real limit; a
//! failed growth is a failed allocation.

use core::alloc::{GlobalAlloc, Layout};
use core::cell::UnsafeCell;
use core::ptr::NonNull;
use core::sync::atomic::{AtomicBool, Ordering};
use linked_list_allocator::Heap;

/// `mem_map` flag: writable (docs/ABI.md).
pub const MAP_WRITE: u64 = 1;
/// Reserved for the heap in an app's address space, clear of the pixel
/// arenas (`gui-control-pixels.rs`, 0x1000_0000..0x1200_0000), the UI
/// thread's and the settings watcher's stacks (0x2200_0000..) and the
/// powerbox's exit stack (0x2401_0000).
const BASE: u64 = 0x4000_0000;
/// Mapped on first use: the font (0.6 MiB), the shaping and glyph caches
/// and the frames of a window of ordinary size. Also the most one
/// `mem_map` takes.
const INITIAL: u64 = 16 * 1024 * 1024;
/// The most the heap grows to: the kernel's whole per-process budget
/// (`MAX_PAGES_PER_PROCESS`, 64 MiB with code and stacks), so the budget,
/// not this range, decides.
pub const RESERVE: u64 = 64 * 1024 * 1024;
/// Growth steps are whole MiB, at least [`MIN_GROWTH`], so a frame that
/// grows by a row does not map pages one call at a time.
const STEP: u64 = 1024 * 1024;
const MIN_GROWTH: u64 = 4 * STEP;

struct Locked {
    busy: AtomicBool,
    heap: UnsafeCell<Heap>,
}

// SAFETY: `heap` is only touched while `busy` is held.
unsafe impl Sync for Locked {}

impl Locked {
    /// Run `f` on the heap, mapping it first if this is the first use.
    /// `f` gets `None` if the pages cannot be mapped.
    fn with<R>(&self, f: impl FnOnce(Option<&mut Heap>) -> R) -> R {
        while self.busy.swap(true, Ordering::Acquire) {
            core::hint::spin_loop();
        }
        // SAFETY: `busy` gives this thread exclusive access.
        let heap = unsafe { &mut *self.heap.get() };
        let ready = heap.size() > 0 || map(heap).is_ok();
        let r = f(ready.then_some(heap));
        self.busy.store(false, Ordering::Release);
        r
    }
}

#[global_allocator]
static HEAP: Locked = Locked {
    busy: AtomicBool::new(false),
    heap: UnsafeCell::new(Heap::empty()),
};

// SAFETY: `Heap` hands out disjoint, aligned blocks of the range mapped in
// `map` (if mapping fails it stays empty and every allocation fails).
unsafe impl GlobalAlloc for Locked {
    unsafe fn alloc(&self, layout: Layout) -> *mut u8 {
        self.with(|h| {
            let Some(h) = h else {
                return core::ptr::null_mut();
            };
            loop {
                if let Ok(block) = h.allocate_first_fit(layout) {
                    return block.as_ptr();
                }
                // Grown memory joins the free block at the top, so each
                // round gets closer; `grow` fails once the range or the
                // kernel's budget is used up.
                if grow(h, layout).is_err() {
                    return core::ptr::null_mut();
                }
            }
        })
    }

    unsafe fn dealloc(&self, ptr: *mut u8, layout: Layout) {
        if let Some(p) = NonNull::new(ptr) {
            // A pointer from `alloc` means the heap is mapped.
            self.with(|h| {
                if let Some(h) = h {
                    // SAFETY: `ptr` came from `alloc` with this `layout` (GlobalAlloc contract).
                    unsafe { h.deallocate(p, layout) }
                }
            })
        }
    }
}

/// Map the heap's pages and give them to the allocator (first use only;
/// the caller holds the lock).
fn map(heap: &mut Heap) -> Result<(), libtoren::Error> {
    // SAFETY: nothing else in an app uses `BASE..BASE + SIZE`, and an
    // empty heap means it has not been mapped yet.
    unsafe { libtoren::mem_map(BASE, INITIAL, MAP_WRITE)? };
    // SAFETY: the range was just mapped writable, zeroed and is used by nothing else.
    unsafe { heap.init(BASE as *mut u8, INITIAL as usize) };
    Ok(())
}

/// Map pages right after the heap's top, enough for `layout` (in whole
/// [`STEP`]s, at least [`MIN_GROWTH`]), and add them to the heap (the
/// caller holds the lock). Pages mapped before a failure are kept.
fn grow(heap: &mut Heap, layout: Layout) -> Result<(), libtoren::Error> {
    let top = heap.top() as u64;
    let end = BASE + RESERVE;
    let room = end.saturating_sub(top);
    // The block, its alignment and the allocator's bookkeeping.
    let want = (layout.size() as u64)
        .saturating_add(layout.align() as u64)
        .saturating_add(64)
        .div_ceil(STEP)
        .saturating_mul(STEP)
        .max(MIN_GROWTH)
        .min(room);
    if want == 0 || !top.is_multiple_of(4096) {
        return Err(libtoren::Error::NoMemory);
    }
    let mut mapped = 0;
    let mut result = Ok(());
    while mapped < want {
        let piece = (want - mapped).min(INITIAL);
        // SAFETY: `top..end` belongs to the heap's reserved range and is
        // not mapped yet: the heap only ever grows from its top.
        if let Err(error) = unsafe { libtoren::mem_map(top + mapped, piece, MAP_WRITE) } {
            result = Err(error);
            break;
        }
        mapped += piece;
    }
    if mapped > 0 {
        // SAFETY: `mapped` bytes right after the heap's top were just
        // mapped writable and are used by nothing else.
        unsafe { heap.extend(mapped as usize) };
    }
    result
}

/// Make sure the heap is mapped (it maps itself on the first allocation;
/// this turns a failure into an error message instead of a failed
/// allocation later).
pub fn init() -> Result<(), libtoren::Error> {
    HEAP.with(|h| h.map(|_| ()).ok_or(libtoren::Error::NoMemory))
}
