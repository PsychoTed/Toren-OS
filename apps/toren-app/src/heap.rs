// SPDX-License-Identifier: MIT OR Apache-2.0
//! The app's heap: one fixed range of private pages, mapped at start and
//! handed to `linked_list_allocator` (the toolkit, Cosmic Text and the
//! app's state live here).

use core::alloc::{GlobalAlloc, Layout};
use core::cell::UnsafeCell;
use core::ptr::NonNull;
use core::sync::atomic::{AtomicBool, Ordering};
use linked_list_allocator::Heap;

/// `mem_map` flag: writable (docs/ABI.md).
pub const MAP_WRITE: u64 = 1;
/// Reserved for the heap in an app's address space, clear of the pixel
/// arenas (`gui-control-pixels.rs`) and the settings watcher's stack.
const BASE: u64 = 0x2000_0000;
/// 16 MiB, the most one `mem_map` takes. The font (0.6 MiB), the shaping
/// and glyph caches and two window-sized frames (2.4 MiB each at most) fit.
const SIZE: u64 = 16 * 1024 * 1024;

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

// SAFETY: `Heap` hands out disjoint, aligned blocks of the range mapped in
// `init` (before `init` it is empty and every allocation fails).
unsafe impl GlobalAlloc for Locked {
    unsafe fn alloc(&self, layout: Layout) -> *mut u8 {
        self.with(|h| {
            h.allocate_first_fit(layout)
                .map_or(core::ptr::null_mut(), NonNull::as_ptr)
        })
    }

    unsafe fn dealloc(&self, ptr: *mut u8, layout: Layout) {
        if let Some(p) = NonNull::new(ptr) {
            // SAFETY: `ptr` came from `alloc` with this `layout` (GlobalAlloc contract).
            self.with(|h| unsafe { h.deallocate(p, layout) })
        }
    }
}

/// Map the heap's pages and give them to the allocator. Called once,
/// before any allocation.
pub fn init() -> Result<(), libtoren::Error> {
    // SAFETY: nothing else in an app uses `BASE..BASE + SIZE`.
    unsafe { libtoren::mem_map(BASE, SIZE, MAP_WRITE)? };
    // SAFETY: the range was just mapped writable, zeroed and is used by nothing else.
    HEAP.with(|h| unsafe { h.init(BASE as *mut u8, SIZE as usize) });
    Ok(())
}
