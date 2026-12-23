//! SD host controllers: the reset that the kernel performs before a grant and when it retires one
//! (SD Host Controller Simplified Specification 3.00, section 2.2). The register accesses go
//! through a callback, so this module is pure.
#![forbid(unsafe_code)]

/// PCI class 08 (system peripheral), subclass 05 (SD host controller). The programming interface
/// says whether the controller has DMA; the driver asks its capabilities instead.
pub(super) fn is_controller(class: u32) -> bool {
    class >> 8 == 0x08_05
}
/// The first slot's registers.
pub(super) const BAR: usize = 0;

/// Clock control (16 bits), timeout control and software reset (8 bits each).
const CLOCK: u64 = 0x2c;
const RESET_ALL: u32 = 1 << 24;
const MIN_SIZE: u64 = 0x100;
const RESET_NS: u64 = 1_000_000_000;

#[derive(Debug, PartialEq, Eq)]
pub(super) enum Error {
    /// BAR0 is too small for the registers.
    Aperture,
    /// A register could not be accessed or read all-ones.
    Access,
    Timeout,
}

/// Software reset for all: ends the command under way with its DMA, turns the interrupts, the
/// card's clock and its power control off.
pub(super) fn reset(
    size: u64,
    access: &mut dyn FnMut(u64, Option<u32>) -> Option<u32>,
    now: &mut dyn FnMut() -> u64,
    wait: &mut dyn FnMut(),
) -> Result<(), Error> {
    if size < MIN_SIZE {
        return Err(Error::Aperture);
    }
    let clock = access(CLOCK, None).ok_or(Error::Access)?;
    access(CLOCK, Some(clock | RESET_ALL)).ok_or(Error::Access)?;
    let deadline = now().saturating_add(RESET_NS);
    while access(CLOCK, None).ok_or(Error::Access)? & RESET_ALL != 0 {
        if now() >= deadline {
            return Err(Error::Timeout);
        }
        wait();
    }
    // The write that asked for the reset held the old clock too, and may have put it back.
    access(CLOCK, Some(0)).ok_or(Error::Access)?;
    Ok(())
}

/// After retirement: no clock to the card, and no reset under way.
#[cfg(feature = "selftest")]
pub(super) fn test_idle(access: &mut dyn FnMut(u64, Option<u32>) -> Option<u32>) -> bool {
    access(CLOCK, None).is_some_and(|clock| clock & (RESET_ALL | 7) == 0)
}

#[cfg(feature = "selftest")]
pub(super) fn test() -> bool {
    use core::cell::Cell;
    let run = |size: u64, polls: u32, gone: bool| {
        let clock = Cell::new(0x0e_fa07);
        let left = Cell::new(polls);
        let time = Cell::new(0u64);
        let result = reset(
            size,
            &mut |offset, write| {
                if gone || offset != CLOCK {
                    return None;
                }
                if let Some(value) = write {
                    clock.set(value);
                } else if clock.get() & RESET_ALL != 0 {
                    if left.get() == 0 {
                        clock.set(0);
                    }
                    left.set(left.get().saturating_sub(1));
                }
                Some(clock.get())
            },
            &mut || time.get(),
            &mut || time.set(time.get() + 1_000_000),
        );
        (result, clock.get())
    };
    is_controller(0x08_05_01)
        && is_controller(0x08_05_00)
        && !is_controller(0x08_06_01)
        && run(0x100, 3, false) == (Ok(()), 0)
        && run(0x80, 0, false).0 == Err(Error::Aperture)
        && run(0x100, 0, true).0 == Err(Error::Access)
        && run(0x100, u32::MAX, false).0 == Err(Error::Timeout)
}
