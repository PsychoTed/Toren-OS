//! Programs (EL0): the first jump. System calls and faults come back through `exceptions`.

use super::exceptions::toren_enter_user;
use crate::sync::MAX_CPUS;
use core::sync::atomic::{AtomicU64, Ordering};

/// Each core's kernel stack for the program it runs (`set_kernel_stack`).
pub(super) static KERNEL_STACK: [AtomicU64; MAX_CPUS] = [const { AtomicU64::new(0) }; MAX_CPUS];
/// Interrupts that came while a program ran.
static USER_IRQS: AtomicU64 = AtomicU64::new(0);

/// Jump to a program in the current thread's address space. Never returns.
///
/// # Safety
/// The same contract as on x86_64: the thread runs in a user address space, `entry` and `stack`
/// lie in the user half, and the scheduler has set the thread's kernel stack.
pub unsafe fn enter(entry: u64, stack: u64, arg: u64) -> ! {
    // Masked, so that the thread stays on this core until it has left the kernel.
    super::interrupts_disable();
    let top = KERNEL_STACK[super::cpu_index()].load(Ordering::Relaxed);
    // SAFETY: the caller's promise. Nothing on the kernel stack is used again.
    unsafe { toren_enter_user(entry, stack, arg, top) }
}

pub(super) fn count_user_irq() {
    USER_IRQS.fetch_add(1, Ordering::Relaxed);
}

#[cfg(feature = "selftest")]
pub fn user_irqs() -> u64 {
    USER_IRQS.load(Ordering::Relaxed)
}
