// SPDX-License-Identifier: MIT OR Apache-2.0
//! The heap: one fixed range of private pages in the mapping window, given to
//! `linked_list_allocator`. The files that the program makes are here too.

use core::alloc::{GlobalAlloc, Layout};
use core::cell::UnsafeCell;
use core::ptr::NonNull;
use core::sync::atomic::{AtomicBool, Ordering};
use linked_list_allocator::Heap;

/// `mem_map` flags (docs/ABI.md): writable, and zeroed and mapped page by page at the first touch. Most of
/// a heap or a stack is never touched.
pub const MAP_WRITE: u64 = 1;
pub const MAP_ON_DEMAND: u64 = 4;
/// Reserved for the heap in this program's address space.
const BASE: u64 = super::HEAP;
const SIZE: u64 = 4 << 20;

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

// SAFETY: `Heap` hands out disjoint, aligned blocks of the range mapped in `init` (before
// `init` it is empty and every allocation fails).
unsafe impl GlobalAlloc for Locked {
    unsafe fn alloc(&self, layout: Layout) -> *mut u8 {
        self.with(|h| {
            h.allocate_first_fit(layout)
                .map_or(core::ptr::null_mut(), NonNull::as_ptr)
        })
    }

    unsafe fn dealloc(&self, ptr: *mut u8, layout: Layout) {
        if let Some(p) = NonNull::new(ptr) {
            // What was read or sent must not stay for a program that takes over a process that is locked in, nor go
            // along into a copy of this one (DOS-284).
            // SAFETY: `ptr` came from `alloc` with this size, and nobody uses it any more.
            unsafe { ptr.write_bytes(0, layout.size()) };
            // SAFETY: `ptr` came from `alloc` with this `layout` (GlobalAlloc contract).
            self.with(|h| unsafe { h.deallocate(p, layout) })
        }
    }
}

/// Map the heap's pages and give them to the allocator. Called once, before any allocation.
pub fn init() -> Result<(), libtoren::Error> {
    // SAFETY: nothing else in this program uses `BASE..BASE + SIZE`.
    unsafe { libtoren::mem_map(libtoren::window(BASE), SIZE, MAP_WRITE | MAP_ON_DEMAND)? };
    // SAFETY: the range was just mapped writable, zeroed and is used by nothing else.
    HEAP.with(|h| unsafe { h.init(libtoren::window(BASE) as *mut u8, SIZE as usize) });
    Ok(())
}
