//! The PL011 serial port (ARM DDI 0183): QEMU `virt` and the Raspberry Pi 5's
//! debug connector. The firmware has set the speed; it is left as it is.

use super::super::ring::Ring;
use super::super::serial_line::{Line, Port};
use core::sync::atomic::{AtomicBool, AtomicU64, Ordering};

const DR: u64 = 0x00;
const FR: u64 = 0x18;
const IMSC: u64 = 0x38;
const ICR: u64 = 0x44;
const FR_RXFE: u32 = 1 << 4;
const FR_TXFF: u32 = 1 << 5;
/// Receive, and receive timeout (a few bytes that do not fill the FIFO).
const RX_INTERRUPTS: u32 = 1 << 4 | 1 << 6;

/// The registers' virtual address, 0 while there is no port to write to.
static BASE: AtomicU64 = AtomicU64::new(0);
static QUEUE: Ring = Ring::new();
static IRQ_MODE: AtomicBool = AtomicBool::new(false);
static LINE: Line = Line::new();

/// # Safety
/// `base` is 0 or the virtual address of a PL011's registers, mapped as device
/// memory for as long as it is set.
pub unsafe fn set_base(base: u64) {
    BASE.store(base, Ordering::Release);
}

fn base() -> Option<u64> {
    Some(BASE.load(Ordering::Acquire)).filter(|&b| b != 0)
}

/// The registers' address.
struct Pl011(u64);

impl Port for Pl011 {
    const PATIENCE: u32 = 1_000_000;
    const KEEPS_LAST: bool = false;
    fn has_room(&self) -> bool {
        // SAFETY: see `set_base`.
        unsafe { super::read32(self.0 + FR) & FR_TXFF == 0 }
    }
    fn put(&self, byte: u8) {
        // SAFETY: see `set_base`.
        unsafe { super::write32(self.0 + DR, u32::from(byte)) }
    }
}

pub fn write(byte: u8) {
    let Some(base) = base() else { return };
    LINE.write(&Pl011(base), byte);
}

fn read_hw() -> Option<u8> {
    let base = base()?;
    // SAFETY: see `set_base`.
    unsafe { (super::read32(base + FR) & FR_RXFE == 0).then(|| super::read32(base + DR) as u8) }
}

pub fn enable_irq() {
    let Some(base) = base() else { return };
    // SAFETY: see `set_base`.
    unsafe { super::write32(base + IMSC, RX_INTERRUPTS) };
    IRQ_MODE.store(true, Ordering::Relaxed);
}

pub fn irq() {
    let Some(base) = base() else { return };
    while let Some(b) = read_hw() {
        QUEUE.push(b);
    }
    // SAFETY: see `set_base`.
    unsafe { super::write32(base + ICR, RX_INTERRUPTS) };
}

pub fn read() -> Option<u8> {
    if IRQ_MODE.load(Ordering::Relaxed) { QUEUE.pop() } else { read_hw() }
}
