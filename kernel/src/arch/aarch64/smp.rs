//! The CPU cores. Only the one that booted runs so far; the others wait in the
//! boot loader until the port starts them.

use core::sync::atomic::{AtomicBool, AtomicU64, Ordering};

pub const IRQ_KINDS: [&str; 4] = ["timer", "serial", "spurious", "resched_ipi"];
pub const IRQ_TIMER: usize = 0;
pub const IRQ_SERIAL: usize = 1;
pub const IRQ_SPURIOUS: usize = 2;
pub const IRQ_RESCHED: usize = 3;

static IRQS: [AtomicU64; IRQ_KINDS.len()] = [const { AtomicU64::new(0) }; IRQ_KINDS.len()];
/// The boot loader reported this core and no other.
static ALONE: AtomicBool = AtomicBool::new(false);
static SHOOTDOWNS: AtomicU64 = AtomicU64::new(0);

pub fn count_irq(kind: usize) {
    IRQS[kind].fetch_add(1, Ordering::Relaxed);
}

pub fn cpu_index() -> usize {
    0
}

pub fn online_count() -> usize {
    1
}

pub fn start_aps(_single_cpu: bool) -> usize {
    ALONE.store(crate::limine::MP.request.response().is_some_and(|mp| mp.cpus().count() == 1), Ordering::Relaxed);
    // The affinity fields Aff3..Aff0 of MPIDR_EL1 (bits 39:32 and 23:0).
    let mpidr: u64;
    // SAFETY: reads an identification register.
    unsafe { core::arch::asm!("mrs {}, mpidr_el1", out(reg) mpidr, options(nomem, nostack, preserves_flags)) };
    let _ = crate::cpu::register(crate::cpu::CpuInfo::new(0, mpidr & 0xFF_00FF_FFFF));
    1
}

pub fn ap_in_scheduler() {}

/// One core: nothing to wake.
pub fn kick(_cpu: usize) {}

/// One core: nothing to stop.
pub fn stop_other_cpus() -> (u32, u32) {
    (0, 0)
}

pub fn stop_this_cpu() -> ! {
    super::halt()
}

pub fn delay_ms(ms: u64) {
    let end = super::monotonic_ns().saturating_add(ms * 1_000_000);
    while super::monotonic_ns() < end {
        core::hint::spin_loop();
    }
}

/// As below. The instruction reaches all CPUs anyway.
pub fn tlb_shootdown_on(_cpus: u64, start: u64, pages: u64) {
    tlb_shootdown(start, pages);
}

pub fn tlb_shootdown(start: u64, pages: u64) {
    SHOOTDOWNS.fetch_add(1, Ordering::Relaxed);
    super::paging::flush(start, pages);
}

pub fn shootdowns() -> u64 {
    SHOOTDOWNS.load(Ordering::Relaxed)
}

pub fn shootdown_timeout_mask() -> u64 {
    0
}

/// Not tested: needs a second core.
pub fn stall_check() -> bool {
    false
}

pub fn parked_count() -> usize {
    0
}

/// Cores that were never started wait in code and on stacks in the boot
/// loader's memory, so it can only be reclaimed when it reported that there
/// are none. No answer counts as "there may be some".
pub fn bootloader_memory_unused() -> bool {
    ALONE.load(Ordering::Relaxed)
}

pub fn cpus() -> impl Iterator<Item = (usize, [u64; IRQ_KINDS.len()])> {
    core::iter::once((0, core::array::from_fn(|i| IRQS[i].load(Ordering::Relaxed))))
}
