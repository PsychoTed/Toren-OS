// SPDX-License-Identifier: MIT OR Apache-2.0
//! The heap: one fixed range of pages, which exist once they are touched, given to
//! `linked_list_allocator`.

use crate::lock::Lock;
use core::alloc::{GlobalAlloc, Layout};
use core::ptr::NonNull;
use linked_list_allocator::Heap;

/// `mem_map` flags (docs/ABI.md): writable, and zeroed and mapped page by page at the first touch.
pub const MAP_WRITE: u64 = 1;
pub const MAP_ON_DEMAND: u64 = 4;
/// Reserved for the heap in this program's address space.
const BASE: u64 = 0x2000_0000;
/// Unpacking takes the most: a part of 32 MiB, with its packed form and what the packing needs.
const SIZE: u64 = 256 << 20;

#[global_allocator]
static HEAP: Memory = Memory(Lock::new(Heap::empty()));

struct Memory(Lock<Heap>);

// SAFETY: `Heap` hands out disjoint, aligned blocks of the range mapped in `init` (before
// `init` it is empty and every allocation fails).
unsafe impl GlobalAlloc for Memory {
    unsafe fn alloc(&self, layout: Layout) -> *mut u8 {
        self.0.with(|h| {
            h.allocate_first_fit(layout)
                .map_or(core::ptr::null_mut(), NonNull::as_ptr)
        })
    }

    unsafe fn dealloc(&self, ptr: *mut u8, layout: Layout) {
        if let Some(p) = NonNull::new(ptr) {
            // SAFETY: `ptr` came from `alloc` with this `layout` (GlobalAlloc contract).
            self.0.with(|h| unsafe { h.deallocate(p, layout) })
        }
    }
}

/// Map the heap's pages and give them to the allocator. Called once, before any allocation.
pub fn init() -> Result<(), libtoren::Error> {
    // SAFETY: nothing else in this program uses `BASE..BASE + SIZE`.
    unsafe { libtoren::mem_map(libtoren::window(BASE), SIZE, MAP_WRITE | MAP_ON_DEMAND)? };
    // SAFETY: the range was just mapped writable, zeroed and is used by nothing else.
    HEAP.0
        .with(|h| unsafe { h.init(libtoren::window(BASE) as *mut u8, SIZE as usize) });
    Ok(())
}
