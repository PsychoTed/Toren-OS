// SPDX-License-Identifier: MIT OR Apache-2.0
//! A lock whose waiters sleep.

use core::cell::UnsafeCell;
use core::ops::{Deref, DerefMut};
use core::sync::atomic::{AtomicU32, Ordering};
use libtoren::{Deadline, Error, Handle, Notification, OwnedHandle};

/// A value for one thread of this process at a time.
pub struct Lock<T> {
    /// 0: free, 1: taken, 2: taken, and somebody may wait for it.
    busy: AtomicU32,
    /// The notification that they wait for.
    waiters: AtomicU32,
    value: UnsafeCell<Option<T>>,
}

// SAFETY: `value`, and what only it leads to, is only touched by the thread that has the lock. Values that belong to
// one thread for another reason (such as a thread's own memory) are not put in one.
unsafe impl<T> Sync for Lock<T> {}

/// One that stays as long as the process.
pub fn new_notification() -> Result<Notification, Error> {
    let new: OwnedHandle = Notification::create()?;
    let notification = Notification(new.handle());
    core::mem::forget(new);
    Ok(notification)
}

impl<T> Lock<T> {
    pub const fn empty() -> Lock<T> {
        Lock {
            busy: AtomicU32::new(0),
            waiters: AtomicU32::new(0),
            value: UnsafeCell::new(None),
        }
    }

    /// Before this [`Guard`]s have no value.
    ///
    /// # Safety
    /// No other thread knows the lock yet.
    pub unsafe fn fill(&self, value: T) -> Result<(), Error> {
        self.renew()?;
        // SAFETY: from the contract.
        unsafe { *self.value.get() = Some(value) };
        Ok(())
    }

    /// In a copy of the process, which has no notification yet, and in a new one.
    pub fn renew(&self) -> Result<(), Error> {
        let waiters = new_notification()?;
        self.waiters.store(waiters.0.raw(), Ordering::Relaxed);
        Ok(())
    }

    fn waiters(&self) -> Option<Notification> {
        let handle = Handle::from_raw(self.waiters.load(Ordering::Relaxed));
        handle.ok().map(Notification)
    }

    pub fn take(&self) -> Guard<'_, T> {
        let free = self
            .busy
            .compare_exchange(0, 1, Ordering::Acquire, Ordering::Relaxed);
        if free.is_err() {
            // Whoever gives the lock back after this wakes one, which does the same for the next.
            while self.busy.swap(2, Ordering::Acquire) != 0 {
                if let Some(waiters) = self.waiters() {
                    let _ = waiters.wait(Deadline::Never);
                }
            }
        }
        Guard(self)
    }

    /// The lock that this thread has already.
    ///
    /// # Safety
    /// It has it, and no other [`Guard`] of it.
    pub unsafe fn taken(&self) -> Guard<'_, T> {
        Guard(self)
    }
}

/// The lock is taken, and given back when this is dropped.
pub struct Guard<'a, T>(&'a Lock<T>);

impl<T> Drop for Guard<'_, T> {
    fn drop(&mut self) {
        if self.0.busy.swap(0, Ordering::Release) == 2
            && let Some(waiters) = self.0.waiters()
        {
            let _ = waiters.signal(1);
        }
    }
}

impl<T> Deref for Guard<'_, T> {
    type Target = T;

    fn deref(&self) -> &T {
        // SAFETY: this thread has the lock.
        match unsafe { &*self.0.value.get() } {
            Some(value) => value,
            None => super::fail("a lock without a value"),
        }
    }
}

impl<T> DerefMut for Guard<'_, T> {
    fn deref_mut(&mut self) -> &mut T {
        // SAFETY: this thread has the lock.
        match unsafe { &mut *self.0.value.get() } {
            Some(value) => value,
            None => super::fail("a lock without a value"),
        }
    }
}
