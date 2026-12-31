// SPDX-License-Identifier: MIT OR Apache-2.0
//! The heap: private pages in the mapping window, given to `blocks.rs`. It grows when it is full, and does not shrink again. The files that the program makes are here too.

use crate::blocks::Blocks;
use core::alloc::{GlobalAlloc, Layout};
use core::cell::UnsafeCell;
use core::ptr::NonNull;
use core::sync::atomic::{AtomicBool, Ordering};
use linux_image::PAGE;

/// `mem_map` flags (docs/ABI.md): writable, and zeroed and mapped page by page at the first touch. Most of
/// a heap or a stack is never touched.
pub const MAP_WRITE: u64 = 1;
pub const MAP_ON_DEMAND: u64 = 4;
/// Reserved for the heap in this program's address space.
const BASE: u64 = super::HEAP.start;
const END: u64 = super::HEAP.end;
/// From the start, and it grows by at least this much at a time. Pages on demand count as the program's memory at once.
const STEP: u64 = 4 << 20;

/// So often a thread looks whether the heap is free before it lets others work.
const ROUNDS: u32 = 200;

struct Locked {
    busy: AtomicBool,
    heap: UnsafeCell<Blocks>,
}

// SAFETY: `heap` is only touched while `busy` is held.
unsafe impl Sync for Locked {}

impl Locked {
    fn with<R>(&self, f: impl FnOnce(&mut Blocks) -> R) -> R {
        self.take();
        // SAFETY: `busy` gives this thread exclusive access.
        let r = f(unsafe { &mut *self.heap.get() });
        self.busy.store(false, Ordering::Release);
        r
    }

    fn take(&self) {
        let mut rounds = 0;
        while self.busy.swap(true, Ordering::Acquire) {
            if rounds < ROUNDS {
                rounds += 1;
                core::hint::spin_loop();
            } else {
                // Whoever has it makes the heap larger, and the kernel may wait for memory meanwhile. The one that gives that back
                // needs a processor (DOS-350).
                let _ = libtoren::yield_now();
            }
        }
    }
}

#[global_allocator]
static HEAP: Locked = Locked {
    busy: AtomicBool::new(false),
    heap: UnsafeCell::new(Blocks::empty()),
};

// SAFETY: `Blocks` hands out disjoint, aligned blocks of the range mapped in `init` (before
// `init` it is empty and every allocation fails).
unsafe impl GlobalAlloc for Locked {
    unsafe fn alloc(&self, layout: Layout) -> *mut u8 {
        self.with(|h| {
            h.allocate(layout)
                .or_else(|| {
                    grow(h, layout)?;
                    h.allocate(layout)
                })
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

    unsafe fn realloc(&self, ptr: *mut u8, layout: Layout, new_size: usize) -> *mut u8 {
        if Blocks::fits(layout, new_size) {
            // `dealloc` will not clear what is behind the new end.
            if let Some(rest @ 1..) = layout.size().checked_sub(new_size) {
                // SAFETY: the block has `layout.size()` bytes, and the caller gives up those from `new_size` on.
                unsafe { ptr.add(new_size).write_bytes(0, rest) };
            }
            return ptr;
        }
        let Ok(new) = Layout::from_size_align(new_size, layout.align()) else {
            return core::ptr::null_mut();
        };
        // SAFETY: the caller promises that `new_size` is not 0.
        let to = unsafe { self.alloc(new) };
        if !to.is_null() {
            // SAFETY: both blocks have at least this many bytes and are different, and nobody uses the old one after
            // this (GlobalAlloc contract).
            unsafe {
                to.copy_from_nonoverlapping(ptr, layout.size().min(new_size));
                self.dealloc(ptr, layout);
            }
        }
        to
    }
}

/// Map more pages at the end of the heap, at least enough for `layout`. `None`: there is no memory, or the range is full.
#[cold]
fn grow(heap: &mut Blocks, layout: Layout) -> Option<()> {
    let end = heap.end()? as u64;
    let least = (layout.size() as u64).checked_add(layout.align() as u64 + PAGE)?;
    let left = libtoren::window(END - 1) + 1 - end;
    let more = least.checked_next_multiple_of(PAGE)?.max(STEP);
    if more > left {
        return None;
    }
    // SAFETY: nothing else in this program uses `HEAP`, and the heap ends here.
    unsafe { libtoren::mem_map(end, more, MAP_WRITE | MAP_ON_DEMAND) }.ok()?;
    // SAFETY: just mapped writable, directly after the heap's last page.
    unsafe { heap.extend(more as usize) };
    Some(())
}

/// `copy` makes a copy of the process, in which nobody was at work in the heap. Nothing in `copy` may allocate, and the copy calls
/// [`free_in_copy`] first.
pub fn while_still<R>(copy: impl FnOnce() -> R) -> R {
    HEAP.with(|_| copy())
}

/// In a copy of the process, which has one thread: the heap was taken when the copy was made.
///
/// # Safety
/// Only there, once, before anything is allocated.
pub unsafe fn free_in_copy() {
    HEAP.busy.store(false, Ordering::Release);
}

/// Map the heap's pages and give them to the allocator. Called once, before any allocation.
pub fn init() -> Result<(), libtoren::Error> {
    // SAFETY: nothing else in this program uses `HEAP`.
    unsafe { libtoren::mem_map(libtoren::window(BASE), STEP, MAP_WRITE | MAP_ON_DEMAND)? };
    // SAFETY: the range was just mapped writable, zeroed and is used by nothing else.
    HEAP.with(|h| unsafe { h.init(libtoren::window(BASE) as *mut u8, STEP as usize) });
    Ok(())
}
