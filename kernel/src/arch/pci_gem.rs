//! Cadence's Ethernet controller (GEM), the network port in the Raspberry Pi 5's RP1 chip: the stop
//! that the kernel performs before a grant and when it retires one. The register accesses go
//! through a callback, so this module is pure.
#![forbid(unsafe_code)]

/// The kernel makes up a PCI function for the port (`arch::pci::Fixed`): an Ethernet controller
/// with RP1's vendor number. No PCI card has this combination and these registers.
pub(super) const VENDOR: u16 = 0x1de4;
#[cfg(target_arch = "aarch64")]
pub(super) const PRODUCT: u16 = 0x0006;
pub(super) const CLASS: u32 = 0x02_0000;
pub(super) fn is_controller(vendor: u16, class: u32) -> bool {
    vendor == VENDOR && class == CLASS
}
pub(super) const BAR: usize = 0;

const CONTROL: u64 = 0x000;
const TRANSMIT_HALT: u32 = 1 << 10;
const BOTH_ON: u32 = 1 << 2 | 1 << 3;
const TRANSMIT_STATUS: u64 = 0x014;
const TRANSMIT_GOING: u32 = 1 << 3;
/// Switches interrupts off: of queue 0, and of queues 1 to 7.
const INTERRUPTS_OFF: u64 = 0x02c;
const QUEUES_OFF: u64 = 0x620;
const MIN_SIZE: u64 = 0x1000;
const HALT_NS: u64 = 100_000_000;

#[derive(Debug, PartialEq, Eq)]
pub(super) enum Error {
    /// BAR0 is too small for the registers.
    Aperture,
    /// A register could not be accessed or read all-ones.
    Access,
    Timeout,
}

/// End the frame that is being sent, then turn both directions off, with their DMA. The port's
/// address and the setup of its pins stay.
pub(super) fn stop(
    size: u64,
    access: &mut dyn FnMut(u64, Option<u32>) -> Option<u32>,
    now: &mut dyn FnMut() -> u64,
    wait: &mut dyn FnMut(),
) -> Result<(), Error> {
    if size < MIN_SIZE {
        return Err(Error::Aperture);
    }
    for at in core::iter::once(INTERRUPTS_OFF).chain((0..7).map(|queue| QUEUES_OFF + 4 * queue)) {
        access(at, Some(u32::MAX)).ok_or(Error::Access)?;
    }
    let control = access(CONTROL, None).ok_or(Error::Access)?;
    if control & BOTH_ON != 0 {
        access(CONTROL, Some(control | TRANSMIT_HALT)).ok_or(Error::Access)?;
        let deadline = now().saturating_add(HALT_NS);
        while access(TRANSMIT_STATUS, None).ok_or(Error::Access)? & TRANSMIT_GOING != 0 {
            if now() >= deadline {
                return Err(Error::Timeout);
            }
            wait();
        }
        access(CONTROL, Some(control & !BOTH_ON)).ok_or(Error::Access)?;
        // What had arrived goes to memory before this read is answered.
        access(CONTROL, None).ok_or(Error::Access)?;
        // One frame at 10 Mbit/s takes 1.3 ms; at the speeds in use the buffer empties at once.
        let deadline = now().saturating_add(2_000_000);
        while now() < deadline {
            wait();
        }
    }
    access(CONTROL, Some(0)).ok_or(Error::Access)?;
    Ok(())
}

#[cfg(feature = "selftest")]
pub(super) fn test() -> bool {
    use core::cell::Cell;
    let run = |size: u64, polls: u32, gone: bool| {
        let control = Cell::new(0x1c);
        let left = Cell::new(polls);
        let time = Cell::new(0u64);
        let result = stop(
            size,
            &mut |offset, write| {
                if gone {
                    return None;
                }
                match (offset, write) {
                    (CONTROL, Some(value)) => control.set(value),
                    (CONTROL, None) => return Some(control.get()),
                    (TRANSMIT_STATUS, None) => {
                        let going = left.get() != 0;
                        left.set(left.get().saturating_sub(1));
                        return Some(if going { TRANSMIT_GOING } else { 0 });
                    }
                    (INTERRUPTS_OFF | QUEUES_OFF..=0x638, Some(_)) => {}
                    _ => return None,
                }
                Some(0)
            },
            &mut || time.get(),
            &mut || time.set(time.get() + 1_000_000),
        );
        (result, control.get())
    };
    is_controller(VENDOR, CLASS)
        && !is_controller(0x8086, CLASS)
        && run(0x8000, 3, false) == (Ok(()), 0)
        && run(0x800, 0, false).0 == Err(Error::Aperture)
        && run(0x8000, 0, true).0 == Err(Error::Access)
        && run(0x8000, u32::MAX, false).0 == Err(Error::Timeout)
}
