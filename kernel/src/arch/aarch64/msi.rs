//! Message-signalled interrupts through the GICv2m extension: a device's write to its doorbell
//! raises one of the controller's shared interrupts (Arm SBSA, appendix on GICv2m).

use super::{gic, read32};
use core::sync::atomic::{AtomicBool, AtomicU32, AtomicU64, Ordering};

/// The slots of `crate::arch::pci_irq`.
pub const SLOTS: usize = 8;
const MSI_TYPER: u64 = 0x008;
const MSI_SETSPI: u64 = 0x040;
/// The register frame to map.
pub const FRAME_SIZE: u64 = 0x1000;

/// Where devices write.
static DOORBELL: AtomicU64 = AtomicU64::new(0);
/// The first shared interrupt that belongs to the frame, and how many do.
static FIRST: AtomicU32 = AtomicU32::new(0);
static COUNT: AtomicU32 = AtomicU32::new(0);
#[cfg(feature = "selftest")]
static MAPPED: AtomicU64 = AtomicU64::new(0);

/// No device's interrupt reaches the CPU: `poll` stands in.
static POLLED: AtomicBool = AtomicBool::new(false);

pub fn poll_instead() {
    POLLED.store(true, Ordering::Release);
}

/// At every timer tick of one core: tell every driver to look at its device, as an interrupt
/// would. Drivers must bear that anyway, since interrupts can come late or for nothing.
pub fn poll() {
    if POLLED.load(Ordering::Acquire) {
        for slot in 0..SLOTS {
            crate::arch::pci_irq::dispatch(slot);
        }
    }
}

/// The first interrupt and the count in MSI_TYPER, if the controller can have them.
fn range(typer: u32) -> Option<(u32, u32)> {
    let (first, count) = (typer >> 16 & 0x3ff, typer & 0x3ff);
    (first >= 32 && count > 0 && first + count <= 1020).then_some((first, count))
}

/// # Safety
/// `mapped` is the frame at physical address `phys`, mapped as device memory for good.
pub unsafe fn init(phys: u64, mapped: u64) -> bool {
    // SAFETY: the caller's promise.
    let Some((first, count)) = range(unsafe { read32(mapped + MSI_TYPER) }) else { return false };
    FIRST.store(first, Ordering::Relaxed);
    COUNT.store(count, Ordering::Relaxed);
    #[cfg(feature = "selftest")]
    MAPPED.store(mapped, Ordering::Relaxed);
    DOORBELL.store(phys + MSI_SETSPI, Ordering::Release);
    true
}

fn interrupt(slot: usize) -> Option<u32> {
    (DOORBELL.load(Ordering::Acquire) != 0 && slot < SLOTS && slot < COUNT.load(Ordering::Relaxed) as usize)
        .then(|| FIRST.load(Ordering::Relaxed) + slot as u32)
}

/// Interrupt lines of controllers that send no messages, by slot (0: none).
static LINES: [AtomicU32; SLOTS] = [const { AtomicU32::new(0) }; SLOTS];

/// The controller of `slot` raises the line `irq`. Lets that interrupt through to this core.
pub fn add_line(slot: usize, irq: u32) {
    LINES[slot].store(irq, Ordering::Release);
    gic::set_edge(irq);
    gic::enable(irq);
}

/// The slot of a taken interrupt.
pub fn slot(irq: u32) -> Option<usize> {
    // Below 32 are the cores' own, and 0 is no line.
    if irq >= 32 && let Some(slot) = LINES.iter().position(|line| line.load(Ordering::Acquire) == irq) {
        return Some(slot);
    }
    let slot = irq.checked_sub(FIRST.load(Ordering::Relaxed))? as usize;
    interrupt(slot).map(|_| slot)
}

/// The write (address, data) that interrupts this core for `slot`. Lets that interrupt through.
pub fn message(slot: usize) -> Option<(u64, u16)> {
    if POLLED.load(Ordering::Acquire) {
        // Goes into a configuration page that no device reads.
        return (slot < SLOTS).then_some((0, slot as u16));
    }
    let irq = interrupt(slot)?;
    gic::set_edge(irq);
    gic::enable(irq);
    Some((DOORBELL.load(Ordering::Acquire), irq as u16))
}

/// The controller remembers which core `message` chose.
#[cfg(feature = "selftest")]
pub fn test_target() -> u32 {
    0
}

/// Interrupt for `slot` without a device: the same write from here.
#[cfg(feature = "selftest")]
pub fn test_send(slot: usize, _target: u32) {
    if let Some(irq) = interrupt(slot) {
        // SAFETY: `init` stored the mapped frame before the doorbell.
        unsafe { super::write32(MAPPED.load(Ordering::Relaxed) + MSI_SETSPI, irq) };
    }
}

#[cfg(feature = "selftest")]
pub fn test() -> bool {
    range(80 << 16 | 64) == Some((80, 64))
        && range(0).is_none()
        && range(16 << 16 | 8).is_none()
        && range(1000 << 16 | 21).is_none()
        && interrupt(SLOTS).is_none()
}
