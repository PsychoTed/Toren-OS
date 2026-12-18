//! NVMe controllers: which functions a driver may be assigned, and the
//! controller disable that the kernel performs before a grant and when it
//! retires one (NVM Express Base Specification 2.x, 3.1.3 and 3.5).
//! Clearing `CC.EN` is a controller reset: it deletes every I/O queue,
//! aborts outstanding commands and stops all DMA. The register accesses go
//! through a callback, so this module is pure.
#![forbid(unsafe_code)]

/// PCI class 01 (mass storage), subclass 08 (NVM), prog-if 02 (NVM Express
/// I/O controller). Administrative controllers (prog-if 03) are not served.
pub(super) const CLASS: u32 = 0x01_08_02;
/// BAR0 (with BAR1 as its upper half): the controller registers and doorbells.
pub(super) const BAR: usize = 0;

const CAP_LOW: u64 = 0x00;
const CC: u64 = 0x14;
const CSTS: u64 = 0x1c;
const CC_EN: u32 = 1;
const CSTS_RDY: u32 = 1;
const CSTS_CFS: u32 = 1 << 1;
/// The registers used here (CAP .. CSTS).
const MIN_SIZE: u64 = 0x20;
/// `CAP.TO` counts in units of 500 ms. A controller that reports 0 still
/// gets one unit.
const TIMEOUT_UNIT_NS: u64 = 500_000_000;

#[derive(Debug, PartialEq, Eq)]
pub(super) enum Error {
    /// BAR0 is too small for the registers used here.
    Aperture,
    /// A register could not be accessed or read all-ones (device gone).
    Access,
    Timeout,
}

/// The worst-case time for `CSTS.RDY` to follow `CC.EN` (`CAP.TO`).
fn ready_timeout(cap_low: u32) -> u64 {
    u64::from((cap_low >> 24) & 0xff).max(1) * TIMEOUT_UNIT_NS
}

fn read(access: &mut dyn FnMut(u64, Option<u32>) -> Option<u32>, offset: u64) -> Result<u32, Error> {
    access(offset, None).filter(|&value| value != u32::MAX).ok_or(Error::Access)
}

/// Disable the controller and wait until `CSTS.RDY` is clear. A controller
/// that is still enabling (`CC.EN` set, `CSTS.RDY` clear) first gets up to
/// `CAP.TO` to become ready, as FreeBSD and Linux do: some controllers hang
/// if `CC.EN` is cleared in that window. After a fatal status (`CSTS.CFS`)
/// `RDY` may never rise, so that wait is skipped.
pub(super) fn disable(
    size: u64,
    access: &mut dyn FnMut(u64, Option<u32>) -> Option<u32>,
    now: &mut dyn FnMut() -> u64,
    wait: &mut dyn FnMut(),
) -> Result<(), Error> {
    if size < MIN_SIZE {
        return Err(Error::Aperture);
    }
    let timeout = ready_timeout(read(access, CAP_LOW)?);
    let cc = read(access, CC)?;
    let mut csts = read(access, CSTS)?;
    if cc & CC_EN != 0 && csts & (CSTS_RDY | CSTS_CFS) == 0 {
        let deadline = now().saturating_add(timeout);
        while csts & (CSTS_RDY | CSTS_CFS) == 0 && now() < deadline {
            wait();
            csts = read(access, CSTS)?;
        }
    }
    if cc & CC_EN != 0 {
        access(CC, Some(cc & !CC_EN)).ok_or(Error::Access)?;
    }
    let deadline = now().saturating_add(timeout);
    while read(access, CSTS)? & CSTS_RDY != 0 {
        if now() >= deadline {
            return Err(Error::Timeout);
        }
        wait();
    }
    Ok(())
}

/// After retirement: the controller is disabled and not ready.
#[cfg(feature = "selftest")]
pub(super) fn test_idle(access: &mut dyn FnMut(u64, Option<u32>) -> Option<u32>) -> bool {
    matches!((read(access, CC), read(access, CSTS)), (Ok(cc), Ok(csts)) if cc & CC_EN == 0 && csts & CSTS_RDY == 0)
}

#[cfg(feature = "selftest")]
pub(super) fn test() -> bool {
    use core::cell::Cell;
    // A model controller: `RDY` follows `EN` after `lag` polls of CSTS;
    // `stuck` never lets it fall, `cfs` reports a fatal status.
    let run = |enabled: bool, ready: bool, lag: u32, stuck: bool, cfs: bool, to: u32| {
        let cc = Cell::new(u32::from(enabled) | (4 << 20));
        let csts = Cell::new(u32::from(ready) | if cfs { CSTS_CFS } else { 0 });
        let polls = Cell::new(0u32);
        let clock = Cell::new(0u64);
        let writes = Cell::new(0u32);
        let mut access = |offset: u64, write: Option<u32>| -> Option<u32> {
            match (offset, write) {
                (CAP_LOW, None) => Some(to << 24),
                (CC, Some(value)) => {
                    writes.set(writes.get() + 1);
                    // Clearing EN while not yet ready is what hangs real controllers.
                    if csts.get() & (CSTS_RDY | CSTS_CFS) == 0 && cc.get() & CC_EN != 0 {
                        return None;
                    }
                    cc.set(value);
                    polls.set(0);
                    Some(value)
                }
                (CC, None) => Some(cc.get()),
                (CSTS, None) => {
                    polls.set(polls.get() + 1);
                    let want = cc.get() & CC_EN;
                    if polls.get() > lag && !(stuck && want == 0) && !cfs {
                        csts.set((csts.get() & !CSTS_RDY) | want);
                    }
                    Some(csts.get())
                }
                _ => None,
            }
        };
        let result = disable(0x4000, &mut access, &mut || clock.get(), &mut || clock.set(clock.get() + 1_000_000));
        (result, cc.get() & CC_EN, csts.get() & CSTS_RDY, writes.get(), clock.get())
    };
    let ok = ready_timeout(0) == TIMEOUT_UNIT_NS
        && ready_timeout(20 << 24) == 10_000_000_000
        // Already disabled: no write.
        && run(false, false, 0, false, false, 1) == (Ok(()), 0, 0, 0, 0)
        // Enabled and ready: one write, RDY falls after a few polls.
        && run(true, true, 3, false, false, 1).0 == Ok(())
        && run(true, true, 3, false, false, 1).1 == 0
        && run(true, true, 3, false, false, 1).3 == 1
        // Still enabling: waits for RDY first, then disables.
        && run(true, false, 5, false, false, 1) == (Ok(()), 0, 0, 1, 10_000_000)
        // RDY never falls: timeout after CAP.TO (2 units = 1 s).
        && run(true, true, 0, true, false, 2).0 == Err(Error::Timeout)
        && run(true, true, 0, true, false, 2).4 >= 1_000_000_000
        // Fatal status with RDY clear: no wait for RDY, disabled at once.
        && run(true, false, 0, false, true, 1) == (Ok(()), 0, 0, 1, 0)
        && disable(0x10, &mut |_, _| Some(0), &mut || 0, &mut || {}) == Err(Error::Aperture)
        && disable(0x4000, &mut |_, _| Some(u32::MAX), &mut || 0, &mut || {}) == Err(Error::Access)
        && disable(0x4000, &mut |_, _| None, &mut || 0, &mut || {}) == Err(Error::Access);
    if !ok {
        crate::println!("TEST: pci_nvme disable model failed");
    }
    ok
}
