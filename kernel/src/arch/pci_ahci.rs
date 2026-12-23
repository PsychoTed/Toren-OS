//! AHCI (SATA) host controllers: which functions a driver may be assigned,
//! the BIOS/OS handoff, and the HBA reset that the kernel performs before a
//! grant and when it retires one (AHCI 1.3.1, sections 10.4.3 and 10.6).
//! The register accesses go through a callback, so this module is pure.
#![forbid(unsafe_code)]

/// PCI class 01 (mass storage), subclass 06 (SATA), prog-if 01 (AHCI 1.x).
pub(super) const CLASS: u32 = 0x01_06_01;
/// ABAR, the AHCI register block.
pub(super) const ABAR: usize = 5;

const GHC: u64 = 0x04;
const CAP2: u64 = 0x24;
const BOHC: u64 = 0x28;
const GHC_HR: u32 = 1;
const GHC_AE: u32 = 1 << 31;
const CAP2_BOH: u32 = 1;
const BOHC_BOS: u32 = 1;
const BOHC_OOS: u32 = 1 << 1;
const BOHC_OOC: u32 = 1 << 3;
const BOHC_BB: u32 = 1 << 4;
/// The generic host control registers and the first port (0x100..0x180).
const MIN_SIZE: u64 = 0x180;
/// The BIOS releases ownership within 25 ms, or sets BB and gets 2 s more.
const HANDOFF_NS: u64 = 25_000_000;
const HANDOFF_BUSY_NS: u64 = 2_000_000_000;
/// An HBA reset completes within 1 s (AHCI 1.3.1, 10.4.3).
pub(super) const RESET_NS: u64 = 1_000_000_000;

/// A storage controller Toren has no driver for, but could use in AHCI
/// mode: the firmware's SATA mode is IDE (legacy) or RAID.
pub(super) fn other_sata_mode(class: u32) -> Option<&'static str> {
    match class >> 8 {
        0x0101 => Some("IDE"),
        0x0104 => Some("RAID"),
        _ => None,
    }
}

#[derive(Debug, PartialEq, Eq)]
pub(super) enum Error {
    /// The ABAR is too small for the registers used here.
    Aperture,
    /// A register could not be accessed or read all-ones.
    Access,
    Timeout,
}

/// BIOS/OS handoff (10.6.3) when `CAP2.BOH` is set: request ownership and
/// wait for the BIOS to release it. On timeout ownership is taken anyway,
/// with a warning that gets the last BOHC value and the time waited (ns),
/// as for the xHCI handoff. Without `CAP2.BOH` (most Intel PCH SATA) there
/// is nothing to hand off.
pub(super) fn handoff(
    size: u64,
    access: &mut dyn FnMut(u64, Option<u32>) -> Option<u32>,
    now: &mut dyn FnMut() -> u64,
    wait: &mut dyn FnMut(),
    warn: impl FnOnce(u32, u64),
) -> Result<(), Error> {
    if size < MIN_SIZE {
        return Err(Error::Aperture);
    }
    if access(CAP2, None).ok_or(Error::Access)? & CAP2_BOH == 0 {
        return Ok(());
    }
    let bohc = access(BOHC, None).ok_or(Error::Access)?;
    if bohc & BOHC_BOS == 0 && bohc & BOHC_OOS != 0 {
        return Ok(());
    }
    access(BOHC, Some((bohc & !BOHC_OOC) | BOHC_OOS)).ok_or(Error::Access)?;
    let start = now();
    let mut limit = HANDOFF_NS;
    let (last, elapsed) = loop {
        let bohc = access(BOHC, None).ok_or(Error::Access)?;
        if bohc & BOHC_BOS == 0 {
            return Ok(());
        }
        if bohc & BOHC_BB != 0 {
            limit = HANDOFF_NS + HANDOFF_BUSY_NS;
        }
        let elapsed = now().saturating_sub(start);
        if elapsed >= limit {
            break (bohc, elapsed);
        }
        wait();
    };
    warn(last, elapsed);
    access(BOHC, Some(BOHC_OOS)).ok_or(Error::Access)?;
    Ok(())
}

/// HBA reset (`GHC.HR`): stops every port and all DMA, and clears the
/// interrupt enable. Leaves `GHC.AE` set.
pub(super) fn reset(
    size: u64,
    access: &mut dyn FnMut(u64, Option<u32>) -> Option<u32>,
    now: &mut dyn FnMut() -> u64,
    wait: &mut dyn FnMut(),
) -> Result<(), Error> {
    if size < MIN_SIZE {
        return Err(Error::Aperture);
    }
    access(GHC, None).ok_or(Error::Access)?;
    access(GHC, Some(GHC_AE)).ok_or(Error::Access)?;
    access(GHC, Some(GHC_AE | GHC_HR)).ok_or(Error::Access)?;
    let deadline = now().saturating_add(RESET_NS);
    while access(GHC, None).ok_or(Error::Access)? & GHC_HR != 0 {
        if now() >= deadline {
            return Err(Error::Timeout);
        }
        wait();
    }
    access(GHC, Some(GHC_AE)).ok_or(Error::Access)?;
    Ok(())
}

/// After retirement: interrupts off and every implemented port's command
/// engine and FIS receive stopped.
#[cfg(feature = "selftest")]
pub(super) fn test_idle(size: u64, access: &mut dyn FnMut(u64, Option<u32>) -> Option<u32>) -> bool {
    const PORT_CMD_RUNNING: u32 = 1 | (1 << 4) | (1 << 14) | (1 << 15);
    let (Some(ghc), Some(pi)) = (access(GHC, None), access(0x0c, None)) else { return false };
    ghc & 2 == 0 && (0..32u64).filter(|port| pi & (1 << port) != 0).all(|port| {
        let cmd = 0x118 + 0x80 * port;
        cmd + 4 <= size && access(cmd, None).is_some_and(|cmd| cmd & PORT_CMD_RUNNING == 0)
    })
}

#[cfg(feature = "selftest")]
pub(super) fn test() -> bool {
    use core::cell::Cell;
    // (BOHC, GHC) and how many polls the "BIOS" or reset takes.
    let run_handoff = |boh: bool, release_after: u32, busy: bool| {
        let bohc = Cell::new(BOHC_BOS | if busy { BOHC_BB } else { 0 });
        let polls = Cell::new(0u32);
        let clock = Cell::new(0u64);
        let warned = Cell::new(false);
        let mut access = |offset: u64, write: Option<u32>| -> Option<u32> {
            match offset {
                CAP2 => Some(u32::from(boh)),
                BOHC => {
                    if let Some(value) = write {
                        bohc.set(value);
                    } else {
                        polls.set(polls.get() + 1);
                        if polls.get() > release_after {
                            bohc.set(bohc.get() & !BOHC_BOS);
                        }
                    }
                    Some(bohc.get())
                }
                _ => None,
            }
        };
        let result = handoff(0x1000, &mut access, &mut || clock.get(), &mut || clock.set(clock.get() + 1_000_000),
            |_, _| warned.set(true));
        (result, bohc.get() & (BOHC_BOS | BOHC_OOS), warned.get(), polls.get())
    };
    let run_reset = |hang: bool| {
        let ghc = Cell::new(0u32);
        let clock = Cell::new(0u64);
        let mut access = |offset: u64, write: Option<u32>| -> Option<u32> {
            assert_eq!(offset, GHC);
            if let Some(value) = write {
                ghc.set(value);
            } else if !hang {
                ghc.set(ghc.get() & !GHC_HR);
            }
            Some(ghc.get())
        };
        let result = reset(0x1000, &mut access, &mut || clock.get(), &mut || clock.set(clock.get() + 1_000_000));
        (result, ghc.get())
    };
    let ok = run_handoff(false, 0, false) == (Ok(()), BOHC_BOS, false, 0)
        && run_handoff(true, 3, false) == (Ok(()), BOHC_OOS, false, 4)
        // No release within 25 ms: forced, with a warning.
        && run_handoff(true, 1000, false).0 == Ok(())
        && run_handoff(true, 1000, false).1 == BOHC_OOS
        && run_handoff(true, 1000, false).2
        && run_handoff(true, 1000, false).3 < 40
        // BIOS busy: waits up to 2 s more before forcing.
        && run_handoff(true, 1000, true).3 > 1000
        && run_handoff(true, 100, true) == (Ok(()), BOHC_OOS, false, 101)
        && run_reset(false) == (Ok(()), GHC_AE)
        && run_reset(true).0 == Err(Error::Timeout)
        && handoff(0x100, &mut |_, _| Some(0), &mut || 0, &mut || {}, |_, _| {}) == Err(Error::Aperture)
        && reset(0x1000, &mut |_, _| None, &mut || 0, &mut || {}) == Err(Error::Access)
        && other_sata_mode(0x01_01_8a) == Some("IDE")
        && other_sata_mode(0x01_04_00) == Some("RAID")
        && other_sata_mode(CLASS).is_none();
    if !ok {
        crate::println!("TEST: pci_ahci handoff/reset model failed");
    }
    ok
}
