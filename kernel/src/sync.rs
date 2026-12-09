//! Ett spinnlås som stänger av avbrott medan det hålls.
//!
//! Avbrotten är avstängda från att låset tas tills det släpps, och återställs
//! sedan till det läge de hade. Det gör två saker:
//! - En tråd som håller ett lås kan inte avbrytas av schemaläggaren. Annars
//!   kunde en annan tråd snurra på låset med avbrott avstängda för evigt
//!   (dödläge), eftersom ägaren aldrig fick köra igen.
//! - En avbrottshanterare kan aldrig komma in mitt i kod som håller ett lås
//!   som hanteraren också behöver.
//!
//! Priset: avbrott väntar medan låset hålls, så lås ska hållas kort.
//! Med SMP snurrar andra kärnor på låset precis som förut.

use core::cell::UnsafeCell;
use core::ops::{Deref, DerefMut};
use core::sync::atomic::{AtomicBool, Ordering};

pub struct Mutex<T> {
    locked: AtomicBool,
    /// Avbrottsläget innan låset togs (återställs när det släpps).
    irq_was_on: AtomicBool,
    value: UnsafeCell<T>,
}

unsafe impl<T: Send> Sync for Mutex<T> {}

impl<T> Mutex<T> {
    pub const fn new(value: T) -> Self {
        Self { locked: AtomicBool::new(false), irq_was_on: AtomicBool::new(false), value: UnsafeCell::new(value) }
    }

    pub fn lock(&self) -> Guard<'_, T> {
        let was_on = crate::arch::interrupts_disable();
        while self
            .locked
            .compare_exchange_weak(false, true, Ordering::Acquire, Ordering::Relaxed)
            .is_err()
        {
            core::hint::spin_loop();
        }
        self.irq_was_on.store(was_on, Ordering::Relaxed);
        Guard { mutex: self }
    }

    /// Ta låset om det är ledigt, annars `None`. För kod som inte får vänta,
    /// t.ex. avbrott och undantag (som kan ha avbrutit den som håller låset).
    pub fn try_lock(&self) -> Option<Guard<'_, T>> {
        let was_on = crate::arch::interrupts_disable();
        if self.locked.compare_exchange(false, true, Ordering::Acquire, Ordering::Relaxed).is_err() {
            crate::arch::interrupts_restore(was_on);
            return None;
        }
        self.irq_was_on.store(was_on, Ordering::Relaxed);
        Some(Guard { mutex: self })
    }

    /// Läs utan att ta låset. Bara för felhanteraren, som kan köras medan
    /// låset redan hålls (vi stoppar ändå systemet efteråt).
    pub fn peek(&self) -> &T {
        unsafe { &*self.value.get() }
    }

    /// Bara för felhanteraren: släpp låset om vi kraschade medan det hölls.
    pub unsafe fn force_unlock(&self) {
        self.locked.store(false, Ordering::Release);
    }
}

pub struct Guard<'a, T> {
    mutex: &'a Mutex<T>,
}

impl<T> Deref for Guard<'_, T> {
    type Target = T;
    fn deref(&self) -> &T {
        unsafe { &*self.mutex.value.get() }
    }
}

impl<T> DerefMut for Guard<'_, T> {
    fn deref_mut(&mut self) -> &mut T {
        unsafe { &mut *self.mutex.value.get() }
    }
}

impl<T> Drop for Guard<'_, T> {
    fn drop(&mut self) {
        let was_on = self.mutex.irq_was_on.load(Ordering::Relaxed);
        self.mutex.locked.store(false, Ordering::Release);
        crate::arch::interrupts_restore(was_on);
    }
}
