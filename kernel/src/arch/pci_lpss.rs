//! Intel LPSS I2C host controllers (Synopsys DesignWare core behind an Intel "LPSS"
//! wrapper): which functions a driver may be assigned, and what the kernel does before a
//! grant and when it retires one. Touchpads and touchscreens hang off these (HID over I2C,
//! issue #334). The register accesses go through a callback, so this module is pure.
//!
//! The controller's integrated DMA engine is never used: the class gets no DMA pages, so
//! bus mastering stays off for the whole assignment.
#![forbid(unsafe_code)]

/// The DesignWare registers and, at 0x200, the LPSS private registers: BAR0.
pub(super) const BAR: usize = 0;
const IC_INTR_MASK: u64 = 0x30;
const IC_ENABLE: u64 = 0x6c;
const IC_ENABLE_STATUS: u64 = 0x9c;
const IC_COMP_TYPE: u64 = 0xfc;
/// "DW" and 0x0140 (Linux `DW_IC_COMP_TYPE_VALUE`).
const DW_COMP_TYPE: u32 = 0x4457_0140;
/// LPSS private RESETS: 0 holds the function and its DMA engine in reset, these bits let them go
/// (Linux `intel-lpss.c`).
const LPSS_RESETS: u64 = 0x204;
const LPSS_OUT_OF_RESET: u32 = 0x7;
const MIN_SIZE: u64 = 0x300;
/// Disabling waits for the current byte at the slowest bus speed; Linux polls ~25 ms.
const DISABLE_NS: u64 = 25_000_000;

/// Intel product ids of LPSS I2C functions by clock family, each list sorted: Sunrise
/// Point and later (120 MHz), Broxton/Apollo/Gemini Lake (133 MHz), Cannon/Comet Lake
/// (216 MHz), Elkhart Lake and later (100 MHz). Linux `intel-lpss-pci.c`, 2026-12.
const SPT_IDS: [u16; 25] = [
    0x9d60, 0x9d61, 0x9d62, 0x9d63, 0x9d64, 0x9d65, 0xa0c5, 0xa0c6, 0xa0d8, 0xa0d9, 0xa0e8, 0xa0e9,
    0xa0ea, 0xa0eb, 0xa160, 0xa161, 0xa162, 0xa2e0, 0xa2e1, 0xa2e2, 0xa2e3, 0xa3e0, 0xa3e1, 0xa3e2,
    0xa3e3,
];
const BXT_IDS: [u16; 101] = [
    0x0aac, 0x0aae, 0x0ab0, 0x0ab2, 0x0ab4, 0x0ab6, 0x0ab8, 0x0aba, 0x1aac, 0x1aae, 0x1ab0, 0x1ab2,
    0x1ab4, 0x1ab6, 0x1ab8, 0x1aba, 0x31ac, 0x31ae, 0x31b0, 0x31b2, 0x31b4, 0x31b6, 0x31b8, 0x31ba,
    0x34c5, 0x34c6, 0x34e8, 0x34e9, 0x34ea, 0x34eb, 0x43ad, 0x43ae, 0x43d8, 0x43e8, 0x43e9, 0x43ea,
    0x43eb, 0x4dc5, 0x4dc6, 0x4de8, 0x4de9, 0x4dea, 0x4deb, 0x51c5, 0x51c6, 0x51d8, 0x51d9, 0x51e8,
    0x51e9, 0x51ea, 0x51eb, 0x54c5, 0x54c6, 0x54e8, 0x54e9, 0x54ea, 0x54eb, 0x5aac, 0x5aae, 0x5ab0,
    0x5ab2, 0x5ab4, 0x5ab6, 0x5ab8, 0x5aba, 0x7750, 0x7751, 0x7778, 0x7779, 0x777a, 0x777b, 0x7a4c,
    0x7a4d, 0x7a4e, 0x7a4f, 0x7a7c, 0x7a7d, 0x7acc, 0x7acd, 0x7ace, 0x7acf, 0x7afc, 0x7afd, 0x7e50,
    0x7e51, 0x7e78, 0x7e79, 0x7e7a, 0x7e7b, 0x7f4c, 0x7f4d, 0x7f4e, 0x7f4f, 0x7f7a, 0x7f7b, 0x98c5,
    0x98c6, 0x98e8, 0x98e9, 0x98ea, 0x98eb,
];
const CNL_IDS: [u16; 20] = [
    0x02c5, 0x02c6, 0x02e8, 0x02e9, 0x02ea, 0x02eb, 0x06e8, 0x06e9, 0x06ea, 0x06eb, 0x9dc5, 0x9dc6,
    0x9de8, 0x9de9, 0x9dea, 0x9deb, 0xa368, 0xa369, 0xa36a, 0xa36b,
];
const EHL_IDS: [u16; 44] = [
    0x4b44, 0x4b45, 0x4b4b, 0x4b4c, 0x4b78, 0x4b79, 0x4b7a, 0x4b7b, 0x4d50, 0x4d51, 0x4d78, 0x4d79,
    0x4d7a, 0x4d7b, 0x6e4c, 0x6e4d, 0x6e4e, 0x6e4f, 0x6e7a, 0x6e7b, 0xa850, 0xa851, 0xa878, 0xa879,
    0xa87a, 0xa87b, 0xd350, 0xd351, 0xd378, 0xd379, 0xd37a, 0xd37b, 0xe350, 0xe351, 0xe378, 0xe379,
    0xe37a, 0xe37b, 0xe450, 0xe451, 0xe478, 0xe479, 0xe47a, 0xe47b,
];
const FAMILIES: [(&[u16], u32); 4] = [
    (&SPT_IDS, 120_000_000),
    (&BXT_IDS, 133_000_000),
    (&CNL_IDS, 216_000_000),
    (&EHL_IDS, 100_000_000),
];

/// The controller's input clock for an Intel function, if it is an LPSS I2C controller.
pub(super) fn i2c_clock(vendor: u16, product: u16) -> Option<u32> {
    if vendor != 0x8086 {
        return None;
    }
    FAMILIES
        .iter()
        .find(|(ids, _)| ids.binary_search(&product).is_ok())
        .map(|&(_, clock)| clock)
}

#[derive(Debug, PartialEq, Eq)]
pub(super) enum Error {
    /// The BAR is too small for the registers used here.
    Aperture,
    /// A register could not be accessed, or this is not a DesignWare core.
    Access,
    Timeout,
}

/// With `take`, take the controller through the LPSS reset, so that nothing the firmware or
/// another system set in it is left (DOS-301), and check that a DesignWare core answers (memory decoding on, before the grant). Then stop it:
/// no transfer, no interrupt (also at retirement, without `take`).
pub(super) fn stop(
    take: bool,
    size: u64,
    access: &mut dyn FnMut(u64, Option<u32>) -> Option<u32>,
    now: &mut dyn FnMut() -> u64,
    wait: &mut dyn FnMut(),
) -> Result<(), Error> {
    if size < MIN_SIZE {
        return Err(Error::Aperture);
    }
    if take {
        take_from_firmware(access)?;
    }
    access(IC_INTR_MASK, Some(0)).ok_or(Error::Access)?;
    access(IC_ENABLE, Some(0)).ok_or(Error::Access)?;
    let start = now();
    loop {
        let status = access(IC_ENABLE_STATUS, None).ok_or(Error::Access)?;
        if status & 1 == 0 {
            return Ok(());
        }
        if now().saturating_sub(start) > DISABLE_NS {
            return Err(Error::Timeout);
        }
        wait();
    }
}

fn take_from_firmware(access: &mut dyn FnMut(u64, Option<u32>) -> Option<u32>) -> Result<(), Error> {
    access(LPSS_RESETS, Some(0)).ok_or(Error::Access)?;
    // The read makes sure that the write has arrived before the next one.
    access(LPSS_RESETS, None).ok_or(Error::Access)?;
    access(LPSS_RESETS, Some(LPSS_OUT_OF_RESET)).ok_or(Error::Access)?;
    if access(IC_COMP_TYPE, None) != Some(DW_COMP_TYPE) {
        return Err(Error::Access);
    }
    Ok(())
}

/// The lowest `align`-aligned range of `size` bytes at or above `from` that ends by `end`
/// and that `busy` accepts. `busy(start, end)` returns the end of an occupied range that
/// overlaps `start..end`, if any. For the BAR the firmware left unassigned.
pub(super) fn first_fit(
    busy: &mut dyn FnMut(u64, u64) -> Option<u64>, from: u64, size: u64, align: u64, end: u64,
) -> Option<u64> {
    let mut base = from.checked_next_multiple_of(align)?;
    loop {
        let last = base.checked_add(size).filter(|&last| last <= end)?;
        match busy(base, last) {
            None => return Some(base),
            // Each step moves past an occupied range, so this ends.
            Some(stop) => base = stop.max(base + 1).checked_next_multiple_of(align)?,
        }
    }
}

#[cfg(feature = "selftest")]
pub(super) fn test() -> bool {
    use core::cell::Cell;
    // A controller whose enable status clears `stuck` polls after IC_ENABLE = 0; RESETS starts
    // at `resets`. Also whether everything that was set before is gone.
    let run = |resets: u32, comp: u32, stuck: u32| {
        let regs = Cell::new((resets, 1u32, 0u32));
        let clock = Cell::new(0u64);
        let polls = Cell::new(0u32);
        let clean = Cell::new(false);
        let mut access = |offset: u64, write: Option<u32>| -> Option<u32> {
            let (mut resets, mut enabled, mut mask) = regs.get();
            let value = match (offset, write) {
                (LPSS_RESETS, Some(v)) => { clean.set(clean.get() || v == 0); resets = v; v }
                (LPSS_RESETS, None) => resets,
                (IC_COMP_TYPE, None) => comp,
                (IC_INTR_MASK, Some(v)) => { mask = v; v }
                (IC_ENABLE, Some(v)) => { enabled = v; v }
                // The core reports enabled until `stuck` polls after it was told to stop.
                (IC_ENABLE_STATUS, None) => {
                    polls.set(polls.get() + 1);
                    u32::from(enabled == 0 && polls.get() <= stuck)
                }
                _ => return None,
            };
            regs.set((resets, enabled, mask));
            Some(value)
        };
        let result = stop(true, 0x1000, &mut access, &mut || clock.get(), &mut || clock.set(clock.get() + 1_000_000));
        (result, regs.get(), clean.get())
    };
    let fit = |used: &[(u64, u64)], from, end| {
        let mut busy = |start: u64, stop: u64| {
            used.iter().filter(|&&(a, b)| a < stop && start < b).map(|&(_, b)| b).max()
        };
        first_fit(&mut busy, from, 0x1000, 0x1000, end)
    };
    let ok = FAMILIES.iter().all(|(ids, _)| ids.windows(2).all(|w| w[0] < w[1]))
        // Cannon Lake-H I2C1 (the Asus i7-8750H touchpad controller), Sunrise Point-LP I2C0.
        && i2c_clock(0x8086, 0xa369) == Some(216_000_000)
        && i2c_clock(0x8086, 0x9d60) == Some(120_000_000)
        && i2c_clock(0x1022, 0xa369).is_none()
        && i2c_clock(0x8086, 0xa36f).is_none()
        && run(0, DW_COMP_TYPE, 2) == (Ok(()), (LPSS_OUT_OF_RESET, 0, 0), true)
        && run(LPSS_OUT_OF_RESET, DW_COMP_TYPE, 0) == (Ok(()), (LPSS_OUT_OF_RESET, 0, 0), true)
        && run(LPSS_OUT_OF_RESET, 0xffff_ffff, 0).0 == Err(Error::Access)
        && run(LPSS_OUT_OF_RESET, DW_COMP_TYPE, 1000).0 == Err(Error::Timeout)
        && stop(true, 0x100, &mut |_, _| Some(0), &mut || 0, &mut || {}) == Err(Error::Aperture)
        // Unsorted, nested and touching ranges; the gap at 0x7000 is the first fit.
        && fit(&[(0x8000, 0x9000), (0x1000, 0x2000), (0x2000, 0x7000), (0x3000, 0x4000)], 0x1800, 0x10000)
            == Some(0x7000)
        && fit(&[(0x8000, 0x9000), (0x7000, 0x8000)], 0x7000, 0x10000) == Some(0x9000)
        && fit(&[(0x0, 0x10000)], 0, 0x10000).is_none()
        && fit(&[], 0x1001, 0x2000).is_none()
        && fit(&[], 0x1001, 0x3000) == Some(0x2000);
    if !ok {
        crate::println!("TEST: pci_lpss prepare/disable model failed");
    }
    ok
}
