//! The memory card slot of the Raspberry Pi 5: a standard SD host controller, but at a fixed
//! address and without a PCI function. As with RP1's USB controllers (see `rp1`), the kernel
//! gives it one, so that `sdhci-driver` gets it like any card reader.
//!
//! Its interrupt is a line to the interrupt controller. That is set to count the line's rises,
//! which makes it like a message: the driver runs one command at a time and clears its status
//! before the next, so every end of a command is a rise.

use super::platform;
use crate::arch::pci::{self, Fixed};

const PRESENT: u64 = 0x24;
const CAPABILITIES: u64 = 0x40;
const VERSION: u64 = 0xfc;
/// Broadcom's own registers, after the standard ones: how the card is detected, and which pins
/// do it.
const CARD_DETECT: u64 = 0x400;
const PINS: u64 = 0x444;

/// After the USB controllers, 0 and 1.
const DEVICE: u8 = 2;

/// Give the slot to `arch::pci`. `None` if there is none.
pub fn init() -> Option<()> {
    let (base, irq) = platform::get().sd?;
    let [present, capabilities, version, detect, pins] = pci::peek(base, [PRESENT, CAPABILITIES, VERSION, CARD_DETECT, PINS])?;
    crate::println!("SD: slot at {base:#x}, interrupt {irq}, version {:#x}, capabilities {capabilities:#010x}, state {present:#010x}, detection {detect:#x} {pins:#x}", version >> 16);
    if capabilities == u32::MAX || capabilities == 0 {
        return None;
    }
    pci::add_fixed(Fixed {
        device: DEVICE,
        vendor: 0x14e4, // Broadcom
        product: 0x2712,
        class: 0x08_0501,
        base,
        size: crate::mm::PAGE_SIZE,
        dma_offset: 0,
        irq,
    })
}
