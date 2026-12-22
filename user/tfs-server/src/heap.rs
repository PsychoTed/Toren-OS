// SPDX-License-Identifier: MIT OR Apache-2.0
//! The server's heap: one fixed range of private pages, mapped at start and handed to
//! `linked_list_allocator`. TFS needs `alloc`; libtoren stays heap-free.
//!
//! Allocations of [`LARGE`] bytes or more do not come from that range: each gets its own
//! range, mapped when it is allocated and unmapped when it is freed. Only Argon2id's working
//! memory is that large (64 MiB to 1 GiB while a password slot is opened, then nothing), so
//! the memory is the system's again as soon as the unlock is done.

use core::alloc::{GlobalAlloc, Layout};
use core::cell::UnsafeCell;
use core::ptr::NonNull;
use core::sync::atomic::{AtomicBool, AtomicU8, Ordering};
use linked_list_allocator::Heap;

/// `mem_map` flag: writable (docs/ABI.md).
pub const MAP_WRITE: u64 = 1;
/// Reserved for the heap in this program's address space; the stack lies above it.
const BASE: u64 = 0x2000_0000;
/// 16 MiB: the 8 MiB RAM device plus TFS's caches, with room to spare (the host test
/// `peak::peak_heap` measures the peak). `MAX_MAP_PAGES` allows at most 16 MiB per map.
pub const SIZE: u64 = 16 * 1024 * 1024;

/// Allocations at least this large get their own mapped range.
const LARGE: usize = 32 * 1024 * 1024;
/// Where the large ranges lie: far above everything else in this program.
const LARGE_BASE: u64 = 0x10_0000_0000;
/// Address space per large range: room for the largest Argon2id memory (4 GiB, TFS's on-disk
/// ceiling); the kernel's page limit decides what can actually be mapped.
const LARGE_STRIDE: u64 = 4 << 30;
/// Large ranges that can exist at once.
const LARGE_SLOTS: usize = 4;
/// Pages per `mem_map` call (`MAX_MAP_PAGES` in the kernel: 16 MiB).
const MAP_CHUNK: u64 = 16 * 1024 * 1024;

/// Which large ranges are in use, one bit each.
static LARGE_USED: AtomicU8 = AtomicU8::new(0);

/// Map `len` bytes (rounded up to whole chunks) at `base`, chunk by chunk; on failure unmap
/// what was mapped. Returns the mapped length.
fn map_large(base: u64, len: u64) -> Option<u64> {
    let len = len.div_ceil(MAP_CHUNK) * MAP_CHUNK;
    let mut done = 0;
    while done < len {
        // SAFETY: `base..base + LARGE_STRIDE` belongs to the large slot this caller holds.
        if unsafe { libtoren::mem_map(base + done, MAP_CHUNK, MAP_WRITE) }.is_err() {
            unmap_large(base, done);
            return None;
        }
        done += MAP_CHUNK;
    }
    Some(len)
}

fn unmap_large(base: u64, len: u64) {
    let mut done = 0;
    while done < len {
        // SAFETY: the range was mapped by `map_large` and nothing refers to it any more.
        let _ = unsafe { libtoren::mem_unmap(base + done, MAP_CHUNK) };
        done += MAP_CHUNK;
    }
}

fn alloc_large(layout: Layout) -> *mut u8 {
    let size = layout.size() as u64;
    if size > LARGE_STRIDE || layout.align() as u64 > MAP_CHUNK {
        return core::ptr::null_mut();
    }
    for slot in 0..LARGE_SLOTS {
        let bit = 1u8 << slot;
        if LARGE_USED.fetch_or(bit, Ordering::AcqRel) & bit != 0 {
            continue;
        }
        let base = libtoren::window(LARGE_BASE) + slot as u64 * LARGE_STRIDE;
        return match map_large(base, size) {
            Some(_) => base as *mut u8,
            None => {
                LARGE_USED.fetch_and(!bit, Ordering::AcqRel);
                core::ptr::null_mut()
            }
        };
    }
    core::ptr::null_mut()
}

fn dealloc_large(ptr: *mut u8, layout: Layout) {
    let offset = (ptr as u64).wrapping_sub(libtoren::window(LARGE_BASE));
    let slot = (offset / LARGE_STRIDE) as usize;
    if !offset.is_multiple_of(LARGE_STRIDE) || slot >= LARGE_SLOTS {
        return;
    }
    unmap_large(
        ptr as u64,
        (layout.size() as u64).div_ceil(MAP_CHUNK) * MAP_CHUNK,
    );
    LARGE_USED.fetch_and(!(1u8 << slot), Ordering::AcqRel);
}

struct Locked {
    busy: AtomicBool,
    heap: UnsafeCell<Heap>,
}

// SAFETY: `heap` is only touched while `busy` is held.
unsafe impl Sync for Locked {}

impl Locked {
    fn with<R>(&self, f: impl FnOnce(&mut Heap) -> R) -> R {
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
    heap: UnsafeCell::new(Heap::empty()),
};

// SAFETY: small allocations come from `Heap`, which hands out disjoint, aligned blocks of the
// range mapped in `init` (before `init` it is empty and every allocation fails). Large ones each
// own a whole slot of address space, mapped page-aligned (so aligned to anything up to
// `MAP_CHUNK`) and claimed atomically in `LARGE_USED`.
unsafe impl GlobalAlloc for Locked {
    unsafe fn alloc(&self, layout: Layout) -> *mut u8 {
        if layout.size() >= LARGE {
            return alloc_large(layout);
        }
        self.with(|h| {
            h.allocate_first_fit(layout)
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
}

/// Map the heap's pages and give them to the allocator. Called once, before any allocation.
pub fn init() -> Result<(), libtoren::Error> {
    // SAFETY: nothing else in this program uses `BASE..BASE + SIZE`.
    unsafe { libtoren::mem_map(libtoren::window(BASE), SIZE, MAP_WRITE)? };
    // SAFETY: the range was just mapped writable, zeroed and is used by nothing else.
    HEAP.with(|h| unsafe { h.init(libtoren::window(BASE) as *mut u8, SIZE as usize) });
    Ok(())
}
