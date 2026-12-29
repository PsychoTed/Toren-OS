// SPDX-License-Identifier: MIT OR Apache-2.0
//! Memory for the tables that get longer with the number of windows (`slots`, ADR-0074), and for nothing else. They are few,
//! grow seldom and to twice their length, so each has whole pages of its own: there is no heap to manage, and a table that is
//! left is the system's again at once.
//!
//! Addresses are used once. The tables that ever were take less than twice what the last ones do, so they do not run out.

use super::window_store;
use core::alloc::{GlobalAlloc, Layout};
use core::ptr::null_mut;
use core::sync::atomic::{AtomicU64, Ordering};

const PAGE: u64 = 4096;
/// Where the tables are: far above everything with a fixed place in this program, and below the windows' pixels.
const BASE: u64 = 0x10_0000_0000;
pub const END: u64 = 0x1f_0000_0000;
const _: () = assert!(END <= window_store::BASE);
/// The most that one `mem_map` takes.
const STEP: u64 = 16 << 20;

#[global_allocator]
static TABLES: Tables = Tables {
    next: AtomicU64::new(BASE),
};

struct Tables {
    next: AtomicU64,
}

fn length(layout: Layout) -> Option<u64> {
    (layout.size() as u64).checked_next_multiple_of(PAGE)
}

// SAFETY: every allocation has a range of its own, which `next` never gives out again, and its pages are mapped until
// `dealloc`. It begins at a page.
unsafe impl GlobalAlloc for Tables {
    unsafe fn alloc(&self, layout: Layout) -> *mut u8 {
        let Some(length) = length(layout) else {
            return null_mut();
        };
        // With a page between them that nothing is in.
        let place = |next: u64| next.checked_add(length + PAGE).filter(|end| *end <= END);
        if layout.align() as u64 > PAGE {
            return null_mut();
        }
        let Ok(at) = self
            .next
            .try_update(Ordering::Relaxed, Ordering::Relaxed, place)
        else {
            return null_mut();
        };
        let at = libtoren::window(at);
        let mut done = 0;
        while done < length {
            let step = STEP.min(length - done);
            // SAFETY: the range was just taken, and nothing is mapped there.
            if unsafe { libtoren::mem_map(at + done, step, 1) }.is_err() {
                if done != 0 {
                    // SAFETY: only the steps mapped just above.
                    let _ = unsafe { libtoren::mem_unmap(at, done) };
                }
                return null_mut();
            }
            done += step;
        }
        at as *mut u8
    }

    unsafe fn dealloc(&self, at: *mut u8, layout: Layout) {
        if let Some(length) = length(layout) {
            // SAFETY: `alloc` mapped the range for this `layout`, and nothing refers to it any more.
            let _ = unsafe { libtoren::mem_unmap(at as u64, length) };
        }
    }
}
