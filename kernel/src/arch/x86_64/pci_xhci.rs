//! Firmware ownership and controller stop before a PCI driver grant.
#![forbid(unsafe_code)]

const BIOS_OWNED: u32 = 1 << 16;
const OS_OWNED: u32 = 1 << 24;
const LEGACY_ENABLES: u32 = 1 | (1 << 4) | (7 << 13);
const LEGACY_RSVDP: u32 = (0b111 << 1) | (0xff << 5) | (0b111 << 17);
const LEGACY_EVENTS: u32 = 0b111 << 29;
const CONTROLLER_NOT_READY: u32 = 1 << 11;
const RUN: u32 = 1;
const INTERRUPT_ENABLES: u32 = (1 << 2) | (1 << 3);
const HALTED: u32 = 1;
const TIMEOUT_NS: u64 = 1_000_000_000;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Error {
    Register,
    CapabilityChain,
    ReadyTimeout,
    LegacySmi,
    HaltTimeout,
}

pub(super) fn handoff(
    size: u64,
    mut access: impl FnMut(u64, Option<u32>) -> Option<u32>,
    mut now: impl FnMut() -> u64,
    mut wait: impl FnMut(),
    mut warn_force_ownership: impl FnMut(),
) -> Result<(), Error> {
    let cap_length = u64::from(access(0, None).ok_or(Error::Register)? & 0xff);
    if cap_length < 0x20 || cap_length & 3 != 0 || cap_length + 8 > size {
        return Err(Error::Register);
    }
    let hcc = access(0x10, None).ok_or(Error::Register)?;
    let mut offset = u64::from(hcc >> 16) * 4;
    let mut legacy = None;
    for _ in 0..256 {
        if offset == 0 {
            break;
        }
        if offset < 0x20 || offset + 4 > size {
            return Err(Error::CapabilityChain);
        }
        let capability = access(offset, None).ok_or(Error::Register)?;
        if capability as u8 == 1 {
            if legacy.is_some()
                || offset + 8 > size
                || (offset < cap_length + 8 && cap_length < offset + 8)
            {
                return Err(Error::CapabilityChain);
            }
            legacy = Some((offset, capability));
        }
        let next = u64::from((capability >> 8) & 0xff) * 4;
        offset = if next == 0 { 0 } else { offset + next };
    }
    if offset != 0 {
        return Err(Error::CapabilityChain);
    }
    if let Some((offset, capability)) = legacy {
        access(offset, Some(capability | OS_OWNED)).ok_or(Error::Register)?;
        let deadline = now().saturating_add(TIMEOUT_NS);
        loop {
            let ownership = access(offset, None).ok_or(Error::Register)?;
            if ownership & (BIOS_OWNED | OS_OWNED) == OS_OWNED {
                break;
            }
            if now() >= deadline {
                warn_force_ownership();
                access(offset, Some((ownership | OS_OWNED) & !BIOS_OWNED))
                    .ok_or(Error::Register)?;
                break;
            }
            wait();
        }
        let control = access(offset + 4, None).ok_or(Error::Register)?;
        // Preserve the reserved fields defined as RsvdP and acknowledge
        // the three write-one-to-clear events without setting any enables.
        let control = access(offset + 4, Some((control & LEGACY_RSVDP) | LEGACY_EVENTS))
            .ok_or(Error::Register)?;
        if control & LEGACY_ENABLES != 0 {
            return Err(Error::LegacySmi);
        }
    }
    let deadline = now().saturating_add(TIMEOUT_NS);
    loop {
        if access(cap_length + 4, None).ok_or(Error::Register)? & CONTROLLER_NOT_READY == 0 {
            break;
        }
        if now() >= deadline {
            return Err(Error::ReadyTimeout);
        }
        wait();
    }
    let command = access(cap_length, None).ok_or(Error::Register)?;
    access(cap_length, Some(command & !(RUN | INTERRUPT_ENABLES))).ok_or(Error::Register)?;
    let deadline = now().saturating_add(TIMEOUT_NS);
    loop {
        if access(cap_length + 4, None).ok_or(Error::Register)? & HALTED != 0 {
            return Ok(());
        }
        if now() >= deadline {
            return Err(Error::HaltTimeout);
        }
        wait();
    }
}

#[cfg(feature = "selftest")]
pub(super) fn test() -> bool {
    use core::cell::Cell;
    let run = |bios_releases, halt, ready_after, size| {
        let regs = Cell::new((BIOS_OWNED | 1, LEGACY_ENABLES | LEGACY_EVENTS | LEGACY_RSVDP, RUN | INTERRUPT_ENABLES));
        let touched = Cell::new(false);
        let polls = Cell::new(0);
        let forced = Cell::new(0);
        let result = handoff(
            size,
            |offset, write| {
                assert!(offset + 4 <= size);
                let (mut owner, mut legacy, mut command) = regs.get();
                let result = match offset {
                    0 => 0x20,
                    0x10 => 0x20 << 16,
                    0x80 => {
                        if let Some(value) = write {
                            owner = if bios_releases { value & !BIOS_OWNED } else { value };
                        }
                        owner
                    }
                    0x84 => {
                        if let Some(value) = write {
                            assert_eq!(owner & (BIOS_OWNED | OS_OWNED), OS_OWNED);
                            assert_eq!(value, LEGACY_RSVDP | LEGACY_EVENTS);
                            legacy = (value & (LEGACY_ENABLES | LEGACY_RSVDP))
                                | (legacy & LEGACY_EVENTS & !value);
                            touched.set(true);
                        }
                        legacy
                    }
                    0x20 => {
                        if let Some(value) = write {
                            assert!(polls.get() >= ready_after);
                            assert_eq!(legacy, LEGACY_RSVDP);
                            command = value;
                        }
                        command
                    }
                    0x24 => {
                        let ready = if polls.get() < ready_after { CONTROLLER_NOT_READY } else { 0 };
                        ready | u32::from(halt && command & RUN == 0)
                    }
                    _ => return None,
                };
                regs.set((owner, legacy, command));
                Some(result)
            },
            || polls.get() * TIMEOUT_NS,
            || polls.set(polls.get() + 1),
            || forced.set(forced.get() + 1),
        );
        (result, touched.get(), regs.get().2, forced.get())
    };
    run(true, true, 1, 0x100) == (Ok(()), true, 0, 0)
        && run(false, true, 0, 0x100) == (Ok(()), true, 0, 1)
        && run(false, false, 0, 0x100) == (Err(Error::HaltTimeout), true, 0, 1)
        && run(true, false, 0, 0x100) == (Err(Error::HaltTimeout), true, 0, 0)
        && run(true, true, 2, 0x100)
            == (Err(Error::ReadyTimeout), true, RUN | INTERRUPT_ENABLES, 0)
        && run(true, true, 0, 0x84)
            == (Err(Error::CapabilityChain), false, RUN | INTERRUPT_ENABLES, 0)
}
