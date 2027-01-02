// SPDX-License-Identifier: MIT OR Apache-2.0
//! The heap: one fixed range of private pages, mapped at start and handed to
//! `linked_list_allocator` (smoltcp's sockets and the frame buffers).

use core::alloc::{GlobalAlloc, Layout};
use core::cell::UnsafeCell;
use core::ptr::NonNull;
use core::sync::atomic::{AtomicBool, Ordering};
use linked_list_allocator::Heap;

/// `mem_map` flag: writable (docs/ABI.md).
pub const MAP_WRITE: u64 = 1;
/// Reserved for the heap in this program's address space.
const BASE: u64 = 0x2000_0000;
/// Enough for everything but the TCP connections.
const SIZE: u64 = 256 * 1024;
/// More is mapped when it is needed, that much at a time, and kept.
const STEP: u64 = 1024 * 1024;
/// 256 TCP connections with 160 KiB each are 40 MiB, and more room for eight of them 3 MiB (`crate::tcp`). 256 ends of those
/// of programs to themselves with 32 KiB each are 8 MiB (`crate::loopback`), and eight UDP sockets with more room 4 MiB
/// (`crate::udp`). All of it is less than the 64 MiB that this program may have.
const MAX: u64 = SIZE + 60 * STEP;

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
            loop {
                if let Ok(block) = h.allocate_first_fit(layout) {
                    return block.as_ptr();
                }
                if !grow(h) {
                    return core::ptr::null_mut();
                }
            }
        })
    }

    unsafe fn dealloc(&self, ptr: *mut u8, layout: Layout) {
        if let Some(p) = NonNull::new(ptr) {
            // SAFETY: `ptr` came from `alloc` with this `layout` (GlobalAlloc contract).
            self.with(|h| unsafe { h.deallocate(p, layout) })
        }
    }
}

/// `false`: the heap is not there yet or as large as it gets, or the machine has no memory left.
fn grow(heap: &mut Heap) -> bool {
    let size = heap.size() as u64;
    if size == 0 || size + STEP > MAX {
        return false;
    }
    let end = libtoren::window(BASE) + size;
    // SAFETY: nothing else in this program uses `BASE..BASE + MAX`, and the heap ends at `end`.
    let mapped = unsafe { libtoren::mem_map(end, STEP, MAP_WRITE) }.is_ok();
    if mapped {
        // SAFETY: the pages right behind the heap were just mapped writable, for it alone.
        unsafe { heap.extend(STEP as usize) };
    }
    mapped
}

/// Map the heap's pages and give them to the allocator. Called once, before any allocation.
pub fn init() -> Result<(), libtoren::Error> {
    // SAFETY: nothing else in this program uses `BASE..BASE + MAX`.
    unsafe { libtoren::mem_map(libtoren::window(BASE), SIZE, MAP_WRITE)? };
    // SAFETY: the range was just mapped writable, zeroed and is used by nothing else.
    HEAP.with(|h| unsafe { h.init(libtoren::window(BASE) as *mut u8, SIZE as usize) });
    Ok(())
}
