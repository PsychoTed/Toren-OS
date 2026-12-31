// SPDX-License-Identifier: MIT OR Apache-2.0
//! The server's heap: one range of private pages, mapped at start and handed to
//! `linked_list_allocator`. TFS needs `alloc`; libtoren stays heap-free. Freed small blocks are kept
//! by size (`blocks.rs`): each request makes and drops many, and a search for each took a third of
//! this program's time while Steam started.
//!
//! The range grows when it is full. What TFS remembers about the space on the disk needs up to
//! about 100 MiB for each TiB while the disk is unlocked, if it is full of small files, and much
//! less otherwise (docs/TFS.md, "Memory"). It does not shrink again.
//!
//! Allocations of [`LARGE`] bytes or more do not come from that range: each gets its own
//! range, mapped when it is allocated and unmapped when it is freed. Only Argon2id's working
//! memory is that large (64 MiB to 1 GiB while a password slot is opened, then nothing), so
//! the memory is the system's again as soon as the unlock is done.

use crate::blocks::Blocks;
use core::alloc::{GlobalAlloc, Layout};
use core::cell::UnsafeCell;
use core::ptr::NonNull;
use core::sync::atomic::{AtomicBool, AtomicU8, Ordering};

/// `mem_map` flag: writable (docs/ABI.md).
pub const MAP_WRITE: u64 = 1;
/// Where the heap begins, above everything else but the large ranges.
const BASE: u64 = 0x8_0000_0000;
/// Its size from the start, 16 MiB: the 8 MiB RAM device plus TFS's caches, with room to spare
/// (the host test `peak::peak_heap` measures the peak).
pub const SIZE: u64 = 16 * 1024 * 1024;
/// It grows by at least this much at a time.
const STEP: u64 = 1024 * 1024;

/// Allocations at least this large get their own mapped range.
const LARGE: usize = 32 * 1024 * 1024;
/// Where the large ranges lie: far above everything else in this program.
const LARGE_BASE: u64 = 0x10_0000_0000;
/// Address space per large range: room for the largest Argon2id memory (4 GiB, TFS's on-disk
/// ceiling); the kernel's page limit decides what can actually be mapped.
const LARGE_STRIDE: u64 = 4 << 30;
/// Large ranges that can exist at once.
const LARGE_SLOTS: usize = 4;
const PAGE: u64 = 4096;

/// Which large ranges are in use, one bit each.
static LARGE_USED: AtomicU8 = AtomicU8::new(0);

/// Map `len` bytes (rounded up to whole pages) at `base`: all or nothing.
fn map_large(base: u64, len: u64) -> bool {
    // SAFETY: `base..base + LARGE_STRIDE` belongs to the large slot this caller holds.
    unsafe { libtoren::mem_map(base, len.next_multiple_of(PAGE), MAP_WRITE) }.is_ok()
}

fn unmap_large(base: u64, len: u64) {
    // SAFETY: the range was mapped by `map_large` and nothing refers to it any more.
    let _ = unsafe { libtoren::mem_unmap(base, len.next_multiple_of(PAGE)) };
}

fn alloc_large(layout: Layout) -> *mut u8 {
    let size = layout.size() as u64;
    if size > LARGE_STRIDE || layout.align() as u64 > PAGE {
        return core::ptr::null_mut();
    }
    for slot in 0..LARGE_SLOTS {
        let bit = 1u8 << slot;
        if LARGE_USED.fetch_or(bit, Ordering::AcqRel) & bit != 0 {
            continue;
        }
        let base = libtoren::window(LARGE_BASE) + slot as u64 * LARGE_STRIDE;
        if map_large(base, size) {
            return base as *mut u8;
        }
        LARGE_USED.fetch_and(!bit, Ordering::AcqRel);
        return core::ptr::null_mut();
    }
    core::ptr::null_mut()
}

fn dealloc_large(ptr: *mut u8, layout: Layout) {
    let offset = (ptr as u64).wrapping_sub(libtoren::window(LARGE_BASE));
    let slot = (offset / LARGE_STRIDE) as usize;
    if !offset.is_multiple_of(LARGE_STRIDE) || slot >= LARGE_SLOTS {
        return;
    }
    unmap_large(ptr as u64, layout.size() as u64);
    LARGE_USED.fetch_and(!(1u8 << slot), Ordering::AcqRel);
}

/// Maps more pages at the end of the heap, at least enough for `layout`.
fn grow(heap: &mut Blocks, layout: Layout) -> Result<(), ()> {
    // Not before `init`.
    if heap.end() == 0 {
        return Err(());
    }
    let more = (layout.size() as u64 + layout.align() as u64 + PAGE)
        .next_multiple_of(PAGE)
        .max(STEP);
    let end = heap.end();
    if end + more > libtoren::window(LARGE_BASE) {
        return Err(());
    }
    // SAFETY: nothing else in this program uses the addresses between the heap and `LARGE_BASE`.
    unsafe { libtoren::mem_map(end, more, MAP_WRITE) }.map_err(drop)?;
    // SAFETY: the pages were just mapped, directly after the heap's last one.
    unsafe { heap.extend(more as usize) };
    Ok(())
}

struct Locked {
    busy: AtomicBool,
    heap: UnsafeCell<Blocks>,
}

// SAFETY: `heap` is only touched while `busy` is held.
unsafe impl Sync for Locked {}

impl Locked {
    fn with<R>(&self, f: impl FnOnce(&mut Blocks) -> R) -> R {
        while self.busy.swap(true, Ordering::Acquire) {
            core::hint::spin_loop();
        }
        // SAFETY: `busy` gives this thread exclusive access.
        let r = f(unsafe { &mut *self.heap.get() });
        self.busy.store(false, Ordering::Release);
        r
    }
}

#[global_allocator]
static HEAP: Locked = Locked {
    busy: AtomicBool::new(false),
    heap: UnsafeCell::new(Blocks::empty()),
};

// SAFETY: small allocations come from `Blocks`, which hands out disjoint, aligned blocks of the
// range mapped in `init` (before `init` it is empty and every allocation fails). Large ones each
// own a whole slot of address space, mapped page-aligned and claimed atomically in `LARGE_USED`.
unsafe impl GlobalAlloc for Locked {
    unsafe fn alloc(&self, layout: Layout) -> *mut u8 {
        if layout.size() >= LARGE {
            return alloc_large(layout);
        }
        self.with(|h| {
            h.allocate(layout)
                .or_else(|| {
                    grow(h, layout).ok()?;
                    h.allocate(layout)
                })
                .map_or(core::ptr::null_mut(), NonNull::as_ptr)
        })
    }

    unsafe fn dealloc(&self, ptr: *mut u8, layout: Layout) {
        if layout.size() >= LARGE {
            return dealloc_large(ptr, layout);
        }
        if let Some(p) = NonNull::new(ptr) {
            // SAFETY: `ptr` came from `alloc` with this `layout` (GlobalAlloc contract).
            self.with(|h| unsafe { h.deallocate(p, layout) })
        }
    }

    unsafe fn realloc(&self, ptr: *mut u8, layout: Layout, new_size: usize) -> *mut u8 {
        if Blocks::fits(layout, new_size) {
            return ptr;
        }
        let Ok(new_layout) = Layout::from_size_align(new_size, layout.align()) else {
            return core::ptr::null_mut();
        };
        // SAFETY: the caller's promise; both blocks have at least the bytes that are copied.
        unsafe {
            let new = self.alloc(new_layout);
            if !new.is_null() {
                ptr.copy_to_nonoverlapping(new, layout.size().min(new_size));
                self.dealloc(ptr, layout);
            }
            new
        }
    }
}

/// Map the heap's first pages and give them to the allocator. Called once, before any allocation.
pub fn init() -> Result<(), libtoren::Error> {
    // SAFETY: nothing else in this program uses the addresses from `BASE` to `LARGE_BASE`.
    unsafe { libtoren::mem_map(libtoren::window(BASE), SIZE, MAP_WRITE)? };
    // SAFETY: the range was just mapped writable, zeroed and is used by nothing else.
    HEAP.with(|h| unsafe { h.init(libtoren::window(BASE) as *mut u8, SIZE as usize) });
    Ok(())
}
