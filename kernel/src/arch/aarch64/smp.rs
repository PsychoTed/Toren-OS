//! Several CPU cores.
//!
//! - **Per-core data** (`PerCpu`): TPIDR_EL1 points to the core's own entry in a static table.
//! - **Start** through Limine, which holds the other cores in its own memory, with its tables and
//!   stacks. The first thing a core does is to leave them; the memory is only reclaimed when all
//!   have.
//! - **TLB maintenance** is broadcast by the hardware (`paging::flush`), so unlike on x86-64 no
//!   core waits for another. Interrupts between cores (SGIs) only wake one that is idle, and stop
//!   the others in a panic.

use super::{exceptions, gic, paging};
use crate::sync::MAX_CPUS;
use core::arch::asm;
use core::sync::atomic::{AtomicBool, AtomicU32, AtomicU64, Ordering};

pub const IRQ_KINDS: [&str; 4] = ["timer", "serial", "spurious", "resched_ipi"];
pub const IRQ_TIMER: usize = 0;
pub const IRQ_SERIAL: usize = 1;
pub const IRQ_SPURIOUS: usize = 2;
pub const IRQ_RESCHED: usize = 3;

/// The interrupts one core sends another (SGI numbers).
pub const SGI_RESCHED: u32 = 0;
pub const SGI_STOP: u32 = 1;

#[repr(C)]
struct PerCpu {
    index: u32,
    online: AtomicBool,
    /// The top of the stack for a fault without a usable stack (`exceptions`).
    fault_stack: AtomicU64,
    /// The core's bit in the interrupt controller.
    gic_mask: AtomicU32,
    irqs: [AtomicU64; IRQ_KINDS.len()],
}

/// Where the fault entry finds `fault_stack`.
pub(super) const PERCPU_FAULT_STACK: usize = core::mem::offset_of!(PerCpu, fault_stack);

static PERCPU: [PerCpu; MAX_CPUS] = {
    let mut a = [const {
        PerCpu {
            index: 0,
            online: AtomicBool::new(false),
            fault_stack: AtomicU64::new(0),
            gic_mask: AtomicU32::new(0),
            irqs: [const { AtomicU64::new(0) }; IRQ_KINDS.len()],
        }
    }; MAX_CPUS];
    let mut i = 0;
    while i < MAX_CPUS {
        a[i].index = i as u32;
        i += 1;
    }
    a
};

/// TPIDR_EL1 is set on the first core. The locks ask for the index before that.
static READY: AtomicBool = AtomicBool::new(false);
static ONLINE: AtomicU32 = AtomicU32::new(1);
/// Cores that have left the boot loader's memory, and that have come to the scheduler.
static LEFT_BOOTLOADER: AtomicU32 = AtomicU32::new(0);
static IN_SCHEDULER: AtomicU32 = AtomicU32::new(0);
/// The cores that the boot loader found.
static PRESENT: AtomicU32 = AtomicU32::new(1);
static PARKED: AtomicU32 = AtomicU32::new(0);
static BOOTLOADER_UNUSED: AtomicBool = AtomicBool::new(false);
/// The core with a panic, which wants every other one to stop.
static STOP: AtomicU32 = AtomicU32::new(NOBODY);
const NOBODY: u32 = u32::MAX;
static STOPPED: AtomicU32 = AtomicU32::new(0);
static SHOOTDOWNS: AtomicU64 = AtomicU64::new(0);
/// The top of each core's first stack, which becomes its idle thread's.
static STACKS: [AtomicU64; MAX_CPUS] = [const { AtomicU64::new(0) }; MAX_CPUS];

fn set_this_cpu(index: usize) {
    // SAFETY: a register that only the kernel uses, for this.
    unsafe { asm!("msr tpidr_el1, {}", in(reg) &raw const PERCPU[index], options(nomem, nostack, preserves_flags)) };
}

/// The first core's own data, before the vectors are set.
pub fn init_first(fault_stack: u64) {
    PERCPU[0].fault_stack.store(fault_stack, Ordering::Relaxed);
    PERCPU[0].online.store(true, Ordering::Relaxed);
    set_this_cpu(0);
    READY.store(true, Ordering::Release);
}

fn this_cpu() -> &'static PerCpu {
    if !READY.load(Ordering::Relaxed) {
        return &PERCPU[0];
    }
    let p: *const PerCpu;
    // SAFETY: `set_this_cpu` pointed the register to an entry of the static table before
    // anything on this core asked.
    unsafe {
        asm!("mrs {}, tpidr_el1", out(reg) p, options(nomem, nostack, preserves_flags));
        &*p
    }
}

#[inline]
pub fn cpu_index() -> usize {
    this_cpu().index as usize
}

pub fn count_irq(kind: usize) {
    this_cpu().irqs[kind].fetch_add(1, Ordering::Relaxed);
}

pub fn online_count() -> usize {
    ONLINE.load(Ordering::Acquire) as usize
}

/// The affinity fields Aff3..Aff0 (bits 39:32 and 23:0).
fn mpidr() -> u64 {
    let v: u64;
    // SAFETY: reads an identification register.
    unsafe { asm!("mrs {}, mpidr_el1", out(reg) v, options(nomem, nostack, preserves_flags)) };
    v & 0xff_00ff_ffff
}

/// This core's part of the interrupt controller and its timer.
pub fn init_interrupts() {
    this_cpu().gic_mask.store(gic::init_cpu(), Ordering::Release);
    gic::enable(SGI_RESCHED);
    gic::enable(SGI_STOP);
}

/// Start the other cores and wait at most a second until they have left the boot loader's
/// memory. Returns how many run.
///
/// No core of ours has several threads (a Raspberry Pi 5 has none), and nothing here reads whether one does.
pub fn start_aps(single_cpu: bool) -> usize {
    let _ = crate::cpu::register(crate::cpu::CpuInfo::new(0, mpidr()));
    // No answer: there may be cores in the boot loader's memory, so it is kept.
    let Some(mp) = crate::limine::MP.request.response() else { return 1 };
    PRESENT.store(mp.cpus().count() as u32, Ordering::Relaxed);
    let mut started = 0;
    for info in mp.cpus().filter(|i| i.mpidr != mp.bsp_mpidr) {
        let next = started as usize + 1;
        if single_cpu || next >= MAX_CPUS || !prepare(next, info.mpidr) {
            PARKED.fetch_add(1, Ordering::Release);
            info.goto_address.store(ap_park as *const () as u64, Ordering::Release);
            continue;
        }
        info.extra_argument.store(next as u64, Ordering::Relaxed);
        info.goto_address.store(ap_entry as *const () as u64, Ordering::Release);
        started += 1;
    }
    // SAFETY: wakes cores that wait for an event.
    unsafe { asm!("dsb ish", "sev", options(nostack, preserves_flags)) };
    let deadline = super::monotonic_ns().saturating_add(1_000_000_000);
    let wait = |counter: &AtomicU32, what: &str| {
        while counter.load(Ordering::Acquire) < started && super::monotonic_ns() < deadline {
            core::hint::spin_loop();
        }
        let came = counter.load(Ordering::Acquire);
        if came < started {
            crate::println!("Boot: AP {what} timed out: {came}/{started}");
        }
        came >= started
    };
    let left = wait(&LEFT_BOOTLOADER, "bootloader exit");
    BOOTLOADER_UNUSED.store(left && parked_count() == 0, Ordering::Release);
    wait(&IN_SCHEDULER, "scheduler entry");
    online_count()
}

/// Everything core `index` needs, or nothing: its stacks and its number.
fn prepare(index: usize, mpidr: u64) -> bool {
    use crate::mm::stack;
    let Ok(first) = stack::alloc(crate::sched::STACK_PAGES) else { return false };
    // Fault injection for the case `ap-alloc-fail`: the first core's second stack.
    let inject = crate::test::ap_alloc_fault() && index == 1 && parked_count() == 0;
    let fault = if inject { None } else { stack::alloc(exceptions::FAULT_STACK_PAGES).ok() };
    let Some(fault) = fault else {
        stack::free(first);
        return false;
    };
    if crate::cpu::register(crate::cpu::CpuInfo::new(index as u32, mpidr)).is_err() {
        stack::free(first);
        stack::free(fault);
        return false;
    }
    STACKS[index].store(first.leak(), Ordering::Relaxed);
    PERCPU[index].fault_stack.store(fault.leak(), Ordering::Relaxed);
    true
}

/// A core that is not used. It keeps the boot loader's tables, so that memory is not reclaimed.
extern "C" fn ap_park(_info: &'static crate::limine::MpInfo) -> ! {
    super::halt()
}

/// Here a core comes from Limine, on its stack and tables, with interrupts masked.
extern "C" fn ap_entry(info: &'static crate::limine::MpInfo) -> ! {
    // After the boot loader's own read of `goto_address`, which may be a plain one.
    core::sync::atomic::fence(Ordering::Acquire);
    let index = info.extra_argument.load(Ordering::Relaxed) as usize;
    super::init_cpu();
    set_this_cpu(index);
    exceptions::init();
    paging::init_ap();
    super::switch_stack(STACKS[index].load(Ordering::Relaxed), ap_main)
}

extern "C" fn ap_main() -> ! {
    LEFT_BOOTLOADER.fetch_add(1, Ordering::Release);
    init_interrupts();
    super::start_timer();
    this_cpu().online.store(true, Ordering::Release);
    ONLINE.fetch_add(1, Ordering::AcqRel);
    crate::sched::ap_idle()
}

pub fn ap_in_scheduler() {
    IN_SCHEDULER.fetch_add(1, Ordering::Release);
}

fn others() -> impl Iterator<Item = &'static PerCpu> {
    let me = cpu_index();
    PERCPU.iter().enumerate().filter(move |(i, p)| *i != me && p.online.load(Ordering::Acquire)).map(|(_, p)| p)
}

/// Make core `cpu` reschedule now instead of at its next timer tick (this core: when it takes interrupts
/// again). Takes no lock.
pub fn kick(cpu: usize) {
    if let Some(p) = PERCPU.get(cpu).filter(|p| p.online.load(Ordering::Acquire)) {
        gic::send(SGI_RESCHED, p.gic_mask.load(Ordering::Acquire));
    }
}

/// For a panic: ask every other core to stop, and wait at most 100 ms. Returns how many did and
/// how many should. One that runs with interrupts masked stops when it waits for a lock (`poll`):
/// there is no interrupt that cannot be masked. Takes no lock.
pub fn stop_other_cpus() -> (u32, u32) {
    // Before STOP: a core that sees it takes itself off the list at once.
    let expected = others().count() as u32;
    let targets = others().fold(0, |mask, p| mask | p.gic_mask.load(Ordering::Acquire));
    STOP.store(this_cpu().index, Ordering::SeqCst);
    gic::send(SGI_STOP, targets);
    let deadline = super::monotonic_ns().saturating_add(100_000_000);
    while STOPPED.load(Ordering::Acquire) < expected && super::monotonic_ns() < deadline {
        core::hint::spin_loop();
    }
    (STOPPED.load(Ordering::Acquire).min(expected), expected)
}

/// In every loop that waits with interrupts masked.
pub fn poll() {
    let by = STOP.load(Ordering::Relaxed);
    if by != NOBODY && by != this_cpu().index {
        stop_this_cpu();
    }
}

/// Another core has a panic.
pub fn stop_this_cpu() -> ! {
    super::interrupts_disable();
    this_cpu().online.store(false, Ordering::Release);
    STOPPED.fetch_add(1, Ordering::AcqRel);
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

/// How many cores the machine has, also those that do not run.
pub fn present_count() -> usize {
    PRESENT.load(Ordering::Relaxed) as usize
}

/// There is none.
pub fn want_barrier(_on: bool) {}

/// Nothing to choose yet.
pub fn branches() -> crate::cpu::Branches {
    crate::cpu::Branches::Off
}

pub fn set_branches(_who: crate::cpu::Branches) -> bool {
    false
}

pub fn barrier_unwanted() -> bool {
    false
}

/// Nobody shares a core, as far as is known.
pub fn siblings(_cpu: usize) -> u16 {
    0
}

pub fn parked_count() -> usize {
    PARKED.load(Ordering::Acquire) as usize
}

/// Every core has left the boot loader's code, stacks and tables, so that memory can be used.
pub fn bootloader_memory_unused() -> bool {
    BOOTLOADER_UNUSED.load(Ordering::Acquire)
}

pub fn cpus() -> impl Iterator<Item = (usize, [u64; IRQ_KINDS.len()])> {
    PERCPU
        .iter()
        .enumerate()
        .filter(|(_, p)| p.online.load(Ordering::Acquire))
        .map(|(i, p)| (i, core::array::from_fn(|k| p.irqs[k].load(Ordering::Relaxed))))
}
