//! The GICv2 interrupt controller (ARM IHI 0048B): GIC-400 in the Raspberry
//! Pi 5, and QEMU `virt` with `gic-version=2`.

use core::sync::atomic::{AtomicU64, Ordering};

const GICD_CTLR: u64 = 0x000;
const GICD_TYPER: u64 = 0x004;
const GICD_ISENABLER: u64 = 0x100;
const GICD_ICENABLER: u64 = 0x180;
const GICD_ISPENDR: u64 = 0x200;
const GICD_ICPENDR: u64 = 0x280;
const GICD_IPRIORITYR: u64 = 0x400;
const GICD_ITARGETSR: u64 = 0x800;
const GICD_ICFGR: u64 = 0xc00;
const GICD_SGIR: u64 = 0xf00;
const GICC_CTLR: u64 = 0x00;
const GICC_PMR: u64 = 0x04;
const GICC_IAR: u64 = 0x0c;
const GICC_EOIR: u64 = 0x10;
/// Register windows to map.
pub const DISTRIBUTOR_SIZE: u64 = 0x1000;
pub const CPU_INTERFACE_SIZE: u64 = 0x2000;

static DISTRIBUTOR: AtomicU64 = AtomicU64::new(0);
static CPU_INTERFACE: AtomicU64 = AtomicU64::new(0);

/// Everything masked, one priority, delivery on. Each core then does `init_cpu`.
///
/// # Safety
/// The addresses are a GICv2's register windows, mapped as device memory for good.
pub unsafe fn init(distributor: u64, cpu_interface: u64) {
    // SAFETY: the caller's promise; offsets lie inside the two windows.
    unsafe {
        super::write32(distributor + GICD_CTLR, 0);
        let banks = u64::from(super::read32(distributor + GICD_TYPER) & 0x1f) + 1;
        for bank in 0..banks {
            super::write32(distributor + GICD_ICENABLER + bank * 4, u32::MAX);
        }
        for group in 0..banks * 8 {
            super::write32(distributor + GICD_IPRIORITYR + group * 4, 0xa0a0_a0a0);
        }
        super::write32(distributor + GICD_CTLR, 1);
    }
    DISTRIBUTOR.store(distributor, Ordering::Release);
    CPU_INTERFACE.store(cpu_interface, Ordering::Release);
}

/// This core's own part: interrupts 0-31, which every core has a copy of, and its interface.
/// Returns the bit that means this core in the distributor.
pub fn init_cpu() -> u32 {
    let (d, c) = (DISTRIBUTOR.load(Ordering::Acquire), CPU_INTERFACE.load(Ordering::Acquire));
    assert!(d != 0 && c != 0, "no interrupt controller yet");
    // SAFETY: `init` stored both windows, mapped for good.
    unsafe {
        super::write32(d + GICD_ICENABLER, u32::MAX);
        for group in 0..8 {
            super::write32(d + GICD_IPRIORITYR + group * 4, 0xa0a0_a0a0);
        }
        super::write32(c + GICC_PMR, 0xf0);
        super::write32(c + GICC_CTLR, 1);
        // The targets of the core's own interrupts read as the core itself, or as 0 in a
        // controller for a single core.
        (super::read32(d + GICD_ITARGETSR) & 0xff).max(1)
    }
}

/// Interrupt the cores in `mask` with the software interrupt `irq` (0-15).
pub fn send(irq: u32, mask: u32) {
    let d = DISTRIBUTOR.load(Ordering::Acquire);
    if d == 0 {
        return;
    }
    // SAFETY: as in `enable`. The barrier: what this core wrote before is seen by the one that
    // is interrupted.
    unsafe {
        core::arch::asm!("dsb ishst", options(nostack, preserves_flags));
        super::write32(d + GICD_SGIR, (mask & 0xff) << 16 | irq & 0xf);
    }
}

/// Has shared interrupt `irq`, which is off, arrived? Forgets it.
pub fn take_pending(irq: u32) -> bool {
    let d = DISTRIBUTOR.load(Ordering::Acquire);
    if d == 0 || !(32..1020).contains(&irq) {
        return false;
    }
    let (at, bit) = (u64::from(irq / 32) * 4, 1 << (irq % 32));
    // SAFETY: as in `enable`.
    unsafe {
        let pending = super::read32(d + GICD_ISPENDR + at) & bit != 0;
        super::write32(d + GICD_ICPENDR + at, bit);
        pending
    }
}

/// Shared interrupt `irq` is a pulse, as a message is, not a level. Changed while it is masked.
pub fn set_edge(irq: u32) {
    let d = DISTRIBUTOR.load(Ordering::Acquire);
    if d == 0 || !(32..1020).contains(&irq) {
        return;
    }
    let (register, bit) = (d + GICD_ICFGR + u64::from(irq / 16) * 4, 2 << (irq % 16 * 2));
    // The register holds sixteen interrupts, which other cores may be setting up.
    static CHANGE: crate::sync::Mutex<()> = crate::sync::Mutex::new(());
    let _change = CHANGE.lock();
    // SAFETY: as in `enable`.
    unsafe {
        super::write32(d + GICD_ICENABLER + u64::from(irq / 32) * 4, 1 << (irq % 32));
        super::write32(register, super::read32(register) | bit);
    }
}

/// Let interrupt `irq` through: a shared one to the calling core.
pub fn enable(irq: u32) {
    let d = DISTRIBUTOR.load(Ordering::Acquire);
    if d == 0 || irq >= 1020 {
        return;
    }
    // SAFETY: `init` stored a mapped distributor; `irq` is below 1020, so inside it.
    unsafe {
        if irq >= 32 {
            let me = (super::read32(d + GICD_ITARGETSR) & 0xff).max(1) as u8;
            ((d + GICD_ITARGETSR + u64::from(irq)) as *mut u8).write_volatile(me);
        }
        super::write32(d + GICD_ISENABLER + u64::from(irq / 32) * 4, 1 << (irq % 32));
    }
}

/// Take the pending interrupt: the raw value for `end`, and its number.
pub fn acknowledge() -> Option<(u32, u32)> {
    let c = CPU_INTERFACE.load(Ordering::Acquire);
    if c == 0 {
        return None;
    }
    // SAFETY: `init` stored a mapped CPU interface.
    let raw = unsafe { super::read32(c + GICC_IAR) };
    // 1020-1023: nothing pending any more.
    (raw & 0x3ff < 1020).then_some((raw, raw & 0x3ff))
}

pub fn end(raw: u32) {
    // SAFETY: only called with a value from `acknowledge`, so the interface is mapped.
    unsafe { super::write32(CPU_INTERFACE.load(Ordering::Acquire) + GICC_EOIR, raw) };
}
