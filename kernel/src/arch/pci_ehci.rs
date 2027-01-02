//! Take a USB 2 (EHCI) controller from the firmware. Toren has no driver for one: it is only stopped.
#![forbid(unsafe_code)]

const LEGACY_SUPPORT: u32 = 1;
const BIOS_OWNED: u32 = 1 << 16;
const OS_OWNED: u32 = 1 << 24;
const RUN: u32 = 1;
const HALTED: u32 = 1 << 12;
const EVENTS: u32 = 0x3f;
const TIMEOUT_NS: u64 = 1_000_000_000;
/// The controller has 16 microframes (2 ms) to stop.
const HALT_NS: u64 = 20_000_000;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Error {
    Register,
    CapabilityChain,
    HaltTimeout,
}

/// A write to configuration space. The two owner flags are bytes of their own, so that neither side
/// writes the other's.
#[derive(Clone, Copy)]
pub(super) enum Write {
    Byte(u8),
    Dword(u32),
}

/// What the firmware had left.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) struct Left {
    pub owned: bool,
    /// It did not let go within a second.
    pub forced: bool,
    pub running: bool,
}

/// `config` writes if asked to, and returns the dword that holds the address.
pub(super) fn take(
    size: u64,
    mut access: impl FnMut(u64, Option<u32>) -> Option<u32>,
    mut config: impl FnMut(u64, Option<Write>) -> u32,
    mut now: impl FnMut() -> u64,
    mut wait: impl FnMut(),
) -> Result<Left, Error> {
    let base = u64::from(access(0, None).ok_or(Error::Register)? & 0xff);
    if base < 0x0c || base & 3 != 0 || base + 12 > size {
        return Err(Error::Register);
    }
    let mut left = Left { owned: false, forced: false, running: false };
    let mut offset = u64::from(access(8, None).ok_or(Error::Register)? >> 8 & 0xff);
    // So many capabilities have room in configuration space.
    for _ in 0..48 {
        if offset == 0 {
            break;
        }
        if offset < 0x40 || offset & 3 != 0 || offset > 0xf8 {
            return Err(Error::CapabilityChain);
        }
        let capability = config(offset, None);
        if capability & 0xff == LEGACY_SUPPORT {
            left.owned = capability & BIOS_OWNED != 0;
            config(offset + 3, Some(Write::Byte((OS_OWNED >> 24) as u8)));
            let deadline = now().saturating_add(TIMEOUT_NS);
            while config(offset, None) & BIOS_OWNED != 0 {
                if now() >= deadline {
                    left.forced = true;
                    config(offset + 2, Some(Write::Byte(0)));
                    break;
                }
                wait();
            }
            // No more interrupts to the firmware, whatever it did.
            config(offset + 4, Some(Write::Dword(0)));
        }
        offset = u64::from(capability >> 8 & 0xff);
    }
    if offset != 0 {
        return Err(Error::CapabilityChain);
    }
    let command = access(base, None).ok_or(Error::Register)?;
    left.running = command & RUN != 0;
    access(base + 8, Some(0)).ok_or(Error::Register)?;
    access(base, Some(command & !RUN)).ok_or(Error::Register)?;
    let deadline = now().saturating_add(HALT_NS);
    while access(base + 4, None).ok_or(Error::Register)? & HALTED == 0 {
        if now() >= deadline {
            return Err(Error::HaltTimeout);
        }
        wait();
    }
    access(base + 4, Some(EVENTS)).ok_or(Error::Register)?;
    Ok(left)
}

#[cfg(feature = "selftest")]
pub(super) fn test() -> bool {
    use core::cell::Cell;
    const LEGACY: u64 = 0x68;
    // `releases`: the firmware lets go after so many looks. `first`: where the chain starts.
    let run = |owned: bool, releases: Option<u32>, halts: bool, first: u64, next: u32| {
        let owner = Cell::new(LEGACY_SUPPORT | next << 8 | if owned { BIOS_OWNED } else { 0 });
        let (control, command, interrupts) = (Cell::new(0xe000_203f_u32), Cell::new(0x0008_0031_u32), Cell::new(0x37_u32));
        let (looks, time) = (Cell::new(0), Cell::new(0));
        let result = take(
            0x400,
            |offset, write| {
                let register = match offset {
                    0 => return Some(0x0100_0020),
                    8 => return Some((first as u32) << 8),
                    0x20 => &command,
                    0x24 => return Some(if halts && command.get() & RUN == 0 { HALTED } else { 0 }),
                    0x28 => &interrupts,
                    _ => return None,
                };
                if let Some(value) = write {
                    // The firmware answers an interrupt as long as it may, so that is turned off first.
                    assert!(first == 0 || control.get() == 0);
                    register.set(value);
                }
                Some(register.get())
            },
            |offset, write| {
                match (offset, write) {
                    (0x6b, Some(Write::Byte(value))) => owner.set(owner.get() & 0x00ff_ffff | u32::from(value) << 24),
                    (0x6a, Some(Write::Byte(value))) => owner.set(owner.get() & 0xff00_ffff | u32::from(value) << 16),
                    (0x6c, Some(Write::Dword(value))) => control.set(value),
                    (LEGACY, None) => {
                        looks.set(looks.get() + 1);
                        if owner.get() & OS_OWNED != 0 && releases.is_some_and(|after| looks.get() > after) {
                            owner.set(owner.get() & !BIOS_OWNED);
                        }
                    }
                    _ => panic!("EHCI: wrong access to configuration space at {offset:#x}"),
                }
                owner.get()
            },
            || time.get(),
            || time.set(time.get() + 1_000_000),
        );
        (result, owner.get() & (OS_OWNED | BIOS_OWNED), command.get(), interrupts.get(), time.get() / 1_000_000)
    };
    let left = |owned, forced| Ok(Left { owned, forced, running: true });
    let stopped = 0x0008_0030;
    run(true, Some(5), true, LEGACY, 0) == (left(true, false), OS_OWNED, stopped, 0, 4)
        && run(false, None, true, LEGACY, 0) == (left(false, false), OS_OWNED, stopped, 0, 0)
        && run(true, None, true, LEGACY, 0) == (left(true, true), OS_OWNED, stopped, 0, 1000)
        // Nothing about ownership: only stopped.
        && run(false, None, true, 0, 0) == (left(false, false), 0, stopped, 0, 0)
        && run(true, Some(0), false, LEGACY, 0).0 == Err(Error::HaltTimeout)
        // A chain that leads to itself, and one that leads out of the space for capabilities.
        && run(true, Some(0), true, LEGACY, LEGACY as u32).0 == Err(Error::CapabilityChain)
        && run(true, Some(0), true, LEGACY, 0x20).0 == Err(Error::CapabilityChain)
}
