//! `TryArc`: a reference-counted pointer whose allocation can fail.
//!
//! `Arc::try_new` is still unstable, and a kernel object that a program asks
//! for (a capability's budget, an endpoint) must answer `NO_MEMORY` instead
//! of stopping the kernel (DOS-033). This is the plain `Arc` scheme: a
//! counter next to the value, `Release` on decrement and an `Acquire` fence
//! before the last owner frees it. No weak references.

use core::ops::Deref;
use core::ptr::NonNull;
use core::sync::atomic::{AtomicUsize, Ordering, fence};

struct Inner<T> {
    count: AtomicUsize,
    value: T,
}

pub struct TryArc<T> {
    ptr: NonNull<Inner<T>>,
}

// SAFETY: as for `Arc`: the value is shared between threads (needs `Sync`)
// and dropped by whichever thread holds the last reference (needs `Send`).
unsafe impl<T: Send + Sync> Send for TryArc<T> {}
// SAFETY: see `Send`.
unsafe impl<T: Send + Sync> Sync for TryArc<T> {}

impl<T> TryArc<T> {
    /// `Err(value)` back if the heap is out of memory.
    pub fn new(value: T) -> Result<TryArc<T>, T> {
        match super::try_box(Inner { count: AtomicUsize::new(1), value }) {
            Ok(b) => Ok(TryArc { ptr: NonNull::from(alloc::boxed::Box::leak(b)) }),
            Err(inner) => Err(inner.value),
        }
    }

    /// Like `new`, but the value is built in place (see
    /// `mm::try_box_init`). `None` if the heap is out of memory.
    ///
    /// # Safety
    /// `init` must initialise every field of the `T` behind the pointer.
    pub unsafe fn new_init(init: impl FnOnce(*mut T)) -> Option<TryArc<T>> {
        // SAFETY: the count is written here and the value by `init` (the
        // caller's promise), so the whole `Inner` is initialised.
        let b = unsafe {
            super::try_box_init(|p: *mut Inner<T>| {
                core::ptr::addr_of_mut!((*p).count).write(AtomicUsize::new(1));
                init(core::ptr::addr_of_mut!((*p).value));
            })
        }?;
        Some(TryArc { ptr: NonNull::from(alloc::boxed::Box::leak(b)) })
    }

    /// Do `a` and `b` point to the same value?
    pub fn ptr_eq(a: &TryArc<T>, b: &TryArc<T>) -> bool {
        a.ptr == b.ptr
    }

    fn inner(&self) -> &Inner<T> {
        // SAFETY: the allocation lives as long as any `TryArc` to it, and
        // `self` is one.
        unsafe { self.ptr.as_ref() }
    }
}

impl<T> Clone for TryArc<T> {
    fn clone(&self) -> TryArc<T> {
        // Relaxed is enough for an increment by someone who already holds a
        // reference (as in `Arc`). Overflow would need more references than
        // memory can hold; stop rather than wrap, like `Arc`.
        let old = self.inner().count.fetch_add(1, Ordering::Relaxed);
        assert!(old <= isize::MAX as usize, "TryArc: reference count overflow");
        TryArc { ptr: self.ptr }
    }
}

impl<T> Drop for TryArc<T> {
    fn drop(&mut self) {
        if self.inner().count.fetch_sub(1, Ordering::Release) != 1 {
            return;
        }
        // Every other owner's use happens before the free.
        fence(Ordering::Acquire);
        // SAFETY: this was the last reference; the pointer came from
        // `Box::leak` in `new`.
        drop(unsafe { alloc::boxed::Box::from_raw(self.ptr.as_ptr()) });
    }
}

impl<T> Deref for TryArc<T> {
    type Target = T;
    fn deref(&self) -> &T {
        &self.inner().value
    }
}
