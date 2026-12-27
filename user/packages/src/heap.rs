// SPDX-License-Identifier: MIT OR Apache-2.0
//! The heap: a range that grows in steps, given to `linked_list_allocator`. The kernel only lets a program have what fits
//! in memory, touched or not, so the service must not ask for more than it needs: it lives as long as the desktop, and
//! needs much memory only while something is installed.
//!
//! Allocations of [`LARGE`] bytes or more get a range each, which is the system's again when they are freed. Those are the
//! packed files, what unpacking them needs, and the lists.

use crate::lock::Lock;
use core::alloc::{GlobalAlloc, Layout};
use core::ptr::{NonNull, null_mut};
use core::sync::atomic::{AtomicU32, Ordering};
use linked_list_allocator::Heap;

/// `mem_map` flags (docs/ABI.md): writable, and zeroed and mapped page by page at the first touch.
pub const MAP_WRITE: u64 = 1;
pub const MAP_ON_DEMAND: u64 = 4;
const PAGE: u64 = 4096;
/// Reserved for the heap in this program's address space.
const BASE: u64 = 0x2000_0000;
/// The heap at the start, and at least so much more each time that it is full.
const STEP: u64 = 2 << 20;
const SIZE_MAX: u64 = 256 << 20;

const LARGE: usize = 1 << 20;
/// Where the large ranges are: far above everything else in this program.
const LARGE_BASE: u64 = 0x10_0000_0000;
/// Address space for each, and the longest: what Argon2id can want in the installer, which has this heap too. The kernel's
/// page limit decides what can be mapped.
const LARGE_STRIDE: u64 = 4 << 30;
/// Large ranges that there can be at once. After that they come from the heap.
const LARGE_SLOTS: u32 = u32::BITS;
/// Which of them are in use, one bit each.
static LARGE_USED: AtomicU32 = AtomicU32::new(0);

#[global_allocator]
static HEAP: Memory = Memory(Lock::new(Growing {
    heap: Heap::empty(),
    size: 0,
}));

struct Memory(Lock<Growing>);

struct Growing {
    heap: Heap,
    /// How much is mapped, from [`BASE`].
    size: u64,
}

impl Growing {
    /// Map room for `need` more bytes. The heap has to be there.
    fn grow(&mut self, need: u64) -> Option<()> {
        let more = need.max(STEP).checked_next_multiple_of(PAGE)?;
        let size = self
            .size
            .checked_add(more)
            .filter(|size| *size <= SIZE_MAX)?;
        map(BASE + self.size, more).ok()?;
        self.size = size;
        // SAFETY: the pages after the heap's last were just mapped, and nothing else uses them.
        unsafe { self.heap.extend(more as usize) };
        Some(())
    }

    fn alloc(&mut self, layout: Layout) -> Option<NonNull<u8>> {
        if let Ok(p) = self.heap.allocate_first_fit(layout) {
            return Some(p);
        }
        // With room for where it has to begin, and for what the heap writes in a hole.
        let need = (layout.size() as u64).checked_add(layout.align() as u64)?;
        self.grow(need.checked_add(PAGE)?)?;
        self.heap.allocate_first_fit(layout).ok()
    }
}

fn map(at: u64, len: u64) -> Result<(), libtoren::Error> {
    // SAFETY: the callers only name ranges that belong to the heap or to a large slot that they hold, not mapped yet.
    unsafe { libtoren::mem_map(libtoren::window(at), len, MAP_WRITE | MAP_ON_DEMAND)? };
    Ok(())
}

/// `None`: there is no memory for it. `Some(None)`: no slot for it.
fn alloc_large(size: u64) -> Option<Option<NonNull<u8>>> {
    for slot in 0..LARGE_SLOTS {
        let bit = 1 << slot;
        if LARGE_USED.fetch_or(bit, Ordering::AcqRel) & bit != 0 {
            continue;
        }
        let at = LARGE_BASE + u64::from(slot) * LARGE_STRIDE;
        if map(at, size.next_multiple_of(PAGE)).is_err() {
            LARGE_USED.fetch_and(!bit, Ordering::AcqRel);
            return None;
        }
        return Some(NonNull::new(libtoren::window(at) as *mut u8));
    }
    Some(None)
}

/// The slot that `ptr` has, if it has one.
fn slot_of(ptr: *mut u8) -> Option<u32> {
    let offset = (ptr as u64).checked_sub(libtoren::window(LARGE_BASE))?;
    let slot = u32::try_from(offset / LARGE_STRIDE).ok()?;
    (slot < LARGE_SLOTS).then_some(slot)
}

// SAFETY: small allocations come from `Heap`, which hands out disjoint, aligned blocks of the range mapped in `init` and
// `grow` (before `init` it is empty, and nothing is allocated). Large ones each have a whole slot of address space, which
// begins at a page and is taken in `LARGE_USED`.
unsafe impl GlobalAlloc for Memory {
    unsafe fn alloc(&self, layout: Layout) -> *mut u8 {
        let size = layout.size();
        if size >= LARGE && size as u64 <= LARGE_STRIDE && layout.align() as u64 <= PAGE {
            match alloc_large(size as u64) {
                Some(Some(ptr)) => return ptr.as_ptr(),
                Some(None) => {}
                None => return null_mut(),
            }
        }
        self.0
            .with(|h| h.alloc(layout).map_or(null_mut(), NonNull::as_ptr))
    }

    unsafe fn dealloc(&self, ptr: *mut u8, layout: Layout) {
        if let Some(slot) = slot_of(ptr) {
            let len = (layout.size() as u64).next_multiple_of(PAGE);
            // SAFETY: `alloc_large` mapped the range for this `layout`, and nothing refers to it any more.
            if unsafe { libtoren::mem_unmap(ptr as u64, len) }.is_ok() {
                LARGE_USED.fetch_and(!(1 << slot), Ordering::AcqRel);
            }
        } else if let Some(p) = NonNull::new(ptr) {
            // SAFETY: `ptr` came from the heap with this `layout` (GlobalAlloc contract).
            self.0.with(|h| unsafe { h.heap.deallocate(p, layout) })
        }
    }
}

/// Map the heap's first pages and give them to the allocator. Called once, before any allocation.
pub fn init() -> Result<(), libtoren::Error> {
    map(BASE, STEP)?;
    HEAP.0.with(|h| {
        // SAFETY: the range was just mapped writable, zeroed and is used by nothing else.
        unsafe {
            h.heap
                .init(libtoren::window(BASE) as *mut u8, STEP as usize)
        };
        h.size = STEP;
    });
    Ok(())
}
