// SPDX-License-Identifier: MIT OR Apache-2.0
//! The heap's blocks. The library makes and drops hundreds of small ones for each system call, so those that were
//! freed are kept by size, and the next one of that size is taken from there without a search.

use core::alloc::Layout;
use core::ptr::NonNull;
use linked_list_allocator::Heap;

/// The sizes that are kept apart are multiples of this.
const STEP: usize = 32;
const ALIGN: usize = 16;
/// Up to `SIZES * STEP` bytes.
const SIZES: usize = 32;

/// What a kept block starts with.
struct Free {
    next: Option<NonNull<Free>>,
}

pub struct Blocks {
    heap: Heap,
    /// The kept blocks of each size.
    free: [Option<NonNull<Free>>; SIZES],
}

/// Which of the sizes such a block has, if it is a small one.
fn size(layout: Layout) -> Option<usize> {
    let at = layout.size().saturating_sub(1) / STEP;
    (at < SIZES && layout.align() <= ALIGN).then_some(at)
}

/// The block that the heap gives for this size.
fn whole(size: usize) -> Layout {
    Layout::from_size_align((size + 1) * STEP, ALIGN).expect("a small block")
}

impl Blocks {
    pub const fn empty() -> Blocks {
        Blocks {
            heap: Heap::empty(),
            free: [None; SIZES],
        }
    }

    /// # Safety
    /// As for [`Heap::init`]: the range is mapped, writable and used by nothing else, and this is called once.
    pub unsafe fn init(&mut self, start: *mut u8, len: usize) {
        // SAFETY: the caller's promise.
        unsafe { self.heap.init(start, len) }
    }

    /// Where more pages would have to be. `None` before [`Blocks::init`].
    pub fn end(&self) -> Option<usize> {
        (self.heap.size() > 0).then(|| self.heap.bottom() as usize + self.heap.size())
    }

    /// # Safety
    /// The `more` bytes at [`Blocks::end`], a multiple of the page size, are mapped, writable and used by nothing else.
    pub unsafe fn extend(&mut self, more: usize) {
        // SAFETY: the caller's promise.
        unsafe { self.heap.extend(more) }
    }

    pub fn allocate(&mut self, layout: Layout) -> Option<NonNull<u8>> {
        let Some(size) = size(layout) else {
            return self.take_from_heap(layout);
        };
        let Some(block) = self.free[size] else {
            return self.take_from_heap(whole(size));
        };
        // SAFETY: a kept block is large enough for `Free`, aligned, and `deallocate` wrote one there.
        self.free[size] = unsafe { block.read() }.next;
        Some(block.cast())
    }

    fn take_from_heap(&mut self, layout: Layout) -> Option<NonNull<u8>> {
        if let Ok(block) = self.heap.allocate_first_fit(layout) {
            return Some(block);
        }
        // The kept blocks may be what is missing, once they are joined.
        for size in 0..SIZES {
            while let Some(block) = self.free[size] {
                // SAFETY: as in `allocate`.
                self.free[size] = unsafe { block.read() }.next;
                // SAFETY: the heap gave it with this layout, and nobody uses it.
                unsafe { self.heap.deallocate(block.cast(), whole(size)) };
            }
        }
        self.heap.allocate_first_fit(layout).ok()
    }

    /// # Safety
    /// `block` came from [`Blocks::allocate`] with this `layout`, and nobody uses it any more.
    pub unsafe fn deallocate(&mut self, block: NonNull<u8>, layout: Layout) {
        let Some(size) = size(layout) else {
            // SAFETY: the heap gave it with this layout.
            return unsafe { self.heap.deallocate(block, layout) };
        };
        let block = block.cast::<Free>();
        let next = self.free[size];
        // SAFETY: the block is ours now, at least `STEP` bytes long and aligned to `ALIGN`.
        unsafe { block.write(Free { next }) };
        self.free[size] = Some(block);
    }

    /// Whether a block for `layout` is also one for `new_size` bytes.
    pub fn fits(layout: Layout, new_size: usize) -> bool {
        let new = Layout::from_size_align(new_size, layout.align());
        size(layout).is_some() && new.is_ok_and(|new| size(new) == size(layout))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use alloc::vec;
    use alloc::vec::Vec;

    const LEN: usize = 64 << 10;

    fn layout(size: usize) -> Layout {
        Layout::from_size_align(size, 8).unwrap()
    }

    fn with_blocks(test: impl FnOnce(&mut Blocks)) {
        let mut memory = vec![0u128; LEN / 16];
        let mut blocks = Blocks::empty();
        // SAFETY: `memory` is used by nothing else, and outlives `blocks`' use of it.
        unsafe { blocks.init(memory.as_mut_ptr().cast(), LEN) };
        test(&mut blocks);
    }

    #[test]
    fn keeps_what_is_freed() {
        with_blocks(|blocks| {
            let first = blocks.allocate(layout(40)).unwrap();
            // SAFETY: it came from there with this layout.
            unsafe { blocks.deallocate(first, layout(40)) };
            assert_ne!(blocks.allocate(layout(65)), Some(first));
            assert_eq!(blocks.allocate(layout(64)), Some(first));
            assert_ne!(blocks.allocate(layout(64)), Some(first));
        });
    }

    #[test]
    fn small_blocks_become_a_large_one() {
        with_blocks(|blocks| {
            let mut small = Vec::new();
            for size in [24, 100, 1000].into_iter().cycle() {
                let Some(block) = blocks.allocate(layout(size)) else {
                    break;
                };
                // SAFETY: the block has this many bytes.
                unsafe { block.write_bytes(0xff, size) };
                small.push((block, layout(size)));
            }
            assert!(small.len() > 100);
            let mut places: Vec<_> = small
                .iter()
                .map(|(block, layout)| (block.addr().get(), layout.size()))
                .collect();
            places.sort();
            assert!(places.windows(2).all(|two| two[0].0 + two[0].1 <= two[1].0));
            assert_eq!(blocks.allocate(layout(LEN / 2)), None);
            for (block, layout) in small {
                // SAFETY: it came from there with this layout.
                unsafe { blocks.deallocate(block, layout) };
            }
            assert!(blocks.allocate(layout(LEN / 2)).is_some());
        });
    }

    #[test]
    fn a_full_heap_goes_on_in_what_it_gets() {
        let mut memory = vec![0u128; LEN / 16];
        let mut blocks = Blocks::empty();
        assert_eq!(blocks.end(), None);
        let start = memory.as_mut_ptr().cast::<u8>();
        // SAFETY: `memory` is used by nothing else, and outlives `blocks`' use of it.
        unsafe { blocks.init(start, LEN / 2) };
        assert_eq!(blocks.end(), Some(start as usize + LEN / 2));
        while blocks.allocate(layout(1000)).is_some() {}
        assert_eq!(blocks.allocate(layout(LEN / 4)), None);
        // SAFETY: the second half of `memory`.
        unsafe { blocks.extend(LEN / 2) };
        assert_eq!(blocks.end(), Some(start as usize + LEN));
        assert!(blocks.allocate(layout(LEN / 4)).is_some());
        assert!(blocks.allocate(layout(1000)).is_some());
    }

    #[test]
    fn a_block_grows_in_its_place_up_to_its_size() {
        assert!(Blocks::fits(layout(33), 64));
        assert!(!Blocks::fits(layout(33), 65));
        assert!(!Blocks::fits(layout(33), 32));
        assert!(!Blocks::fits(layout(2000), 2001));
        assert!(!Blocks::fits(Layout::from_size_align(64, 64).unwrap(), 60));
    }
}
