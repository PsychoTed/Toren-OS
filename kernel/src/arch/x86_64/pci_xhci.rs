//! Firmware ownership and controller stop before a PCI driver grant.
#![forbid(unsafe_code)]

const BIOS_OWNED: u32 = 1 << 16;
const OS_OWNED: u32 = 1 << 24;
const LEGACY_ENABLES: u32 = 1 | (1 << 4) | (7 << 13);
const LEGACY_RSVDP: u32 = (0b111 << 1) | (0xff << 5) | (0b111 << 17);
const LEGACY_EVENTS: u32 = 0b111 << 29;
const CONTROLLER_NOT_READY: u32 = 1 << 11;
const RUN: u32 = 1;
const HOST_CONTROLLER_RESET: u32 = 1 << 1;
const INTERRUPT_ENABLES: u32 = (1 << 2) | (1 << 3);
const HALTED: u32 = 1;
const TIMEOUT_NS: u64 = 1_000_000_000;
const USB2_ROUTE: u64 = 0xd0;
const USB2_ROUTE_MASK: u64 = 0xd4;
const USB3_ENABLE: u64 = 0xd8;
const USB3_ENABLE_MASK: u64 = 0xdc;

pub(super) fn intel_shared_ports(vendor: u16, product: u16, subsystem: u32) -> bool {
    const INTEL: u16 = 0x8086;
    const SONY_VAIO_T: u32 = 0x90a8_104d;
    vendor == INTEL && matches!(product, 0x1e31 | 0x8c31 | 0x9c31) && subsystem != SONY_VAIO_T
}

/// Panther Point and Lynx Point LP may restart instead of powering off
/// if their shared ports still belong to xHCI.
pub(super) fn intel_ports_return_to_ehci(vendor: u16, product: u16) -> bool {
    vendor == 0x8086 && matches!(product, 0x1e31 | 0x9c31)
}

pub(super) fn route_intel_ports(to_xhci: bool, mut config: impl FnMut(u64, Option<u32>) -> u32) -> bool {
    // Follow the chipset shutdown ordering used by Linux as well as the
    // enable ordering: SuperSpeed terminations before USB 2 routing.
    let registers = [(USB3_ENABLE, USB3_ENABLE_MASK), (USB2_ROUTE, USB2_ROUTE_MASK)];
    let mut verified = true;
    for (register, mask_register) in registers {
        let mask = config(mask_register, None);
        if mask == u32::MAX {
            verified = false;
            continue;
        }
        if mask == 0 {
            continue;
        }
        let current = config(register, None);
        if current == u32::MAX {
            verified = false;
            continue;
        }
        let desired = if to_xhci { current | mask } else { current & !mask };
        if current != desired {
            let applied = config(register, Some(desired));
            verified &= applied != u32::MAX && applied & mask == desired & mask;
        }
    }
    verified
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Error {
    Register,
    CapabilityChain,
    ReadyTimeout,
    LegacySmi,
    HaltTimeout,
    ResetTimeout,
    NotHalted,
}

fn operational_base(
    size: u64,
    access: &mut impl FnMut(u64, Option<u32>) -> Option<u32>,
) -> Result<u64, Error> {
    let base = u64::from(access(0, None).ok_or(Error::Register)? & 0xff);
    if base < 0x20 || base & 3 != 0 || base + 8 > size {
        return Err(Error::Register);
    }
    Ok(base)
}

pub(super) fn handoff(
    size: u64,
    mut access: impl FnMut(u64, Option<u32>) -> Option<u32>,
    mut now: impl FnMut() -> u64,
    mut wait: impl FnMut(),
    mut warn_force_ownership: impl FnMut(),
) -> Result<(), Error> {
    let cap_length = operational_base(size, &mut access)?;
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
    stop_at(cap_length, access, now, wait, TIMEOUT_NS)
}

pub(super) fn stop(
    size: u64,
    mut access: impl FnMut(u64, Option<u32>) -> Option<u32>,
    now: impl FnMut() -> u64,
    wait: impl FnMut(),
    timeout_ns: u64,
) -> Result<(), Error> {
    let base = operational_base(size, &mut access)?;
    stop_at(base, access, now, wait, timeout_ns)
}

fn stop_at(
    cap_length: u64,
    mut access: impl FnMut(u64, Option<u32>) -> Option<u32>,
    mut now: impl FnMut() -> u64,
    mut wait: impl FnMut(),
    timeout_ns: u64,
) -> Result<(), Error> {
    let deadline = now().saturating_add(timeout_ns);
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
    let deadline = now().saturating_add(timeout_ns);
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

/// Reset a stopped controller after the caller has disabled bus mastering
/// and verified that outstanding PCIe transactions have drained. The write
/// callback must skip readback, and each wait must sleep for at least 1 ms.
pub(super) fn reset(
    size: u64,
    mut access: impl FnMut(u64, Option<u32>) -> Option<u32>,
    mut now: impl FnMut() -> u64,
    mut wait: impl FnMut(),
) -> Result<(), Error> {
    let base = operational_base(size, &mut access)?;
    let status = access(base + 4, None).ok_or(Error::Register)?;
    let command = access(base, None).ok_or(Error::Register)?;
    if status & (HALTED | CONTROLLER_NOT_READY) != HALTED
        || command & (RUN | HOST_CONTROLLER_RESET) != 0
    {
        return Err(Error::NotHalted);
    }
    let deadline = now().saturating_add(TIMEOUT_NS);
    // The write callback must not read back USBCMD. Some Intel
    // controllers hang if accessed during the first millisecond after HCRST.
    access(base, Some((command & !INTERRUPT_ENABLES) | HOST_CONTROLLER_RESET))
        .ok_or(Error::Register)?;
    wait();
    loop {
        let command = access(base, None).ok_or(Error::Register)?;
        let status = access(base + 4, None).ok_or(Error::Register)?;
        if command & HOST_CONTROLLER_RESET == 0 && status & CONTROLLER_NOT_READY == 0 {
            return if status & HALTED != 0 && command & RUN == 0 {
                Ok(())
            } else {
                Err(Error::NotHalted)
            };
        }
        if now() >= deadline {
            return Err(Error::ResetTimeout);
        }
        wait();
    }
}

#[cfg(feature = "selftest")]
fn test_reset() -> bool {
    use core::cell::Cell;

    let run = |initial, command_delay, ready_delay, final_status| {
        let polls = Cell::new(0);
        let written = Cell::new(false);
        let result = reset(
            0x100,
            |offset, write| match (offset, write) {
                (_, None) if written.get() && polls.get() == 0 => None,
                (0, None) => Some(0x20),
                (0x20, Some(value)) => {
                    assert_eq!(value, HOST_CONTROLLER_RESET);
                    written.set(true);
                    Some(value)
                }
                (0x20, None) => Some(if written.get() && polls.get() < command_delay {
                    HOST_CONTROLLER_RESET
                } else {
                    0
                }),
                (0x24, None) => Some(if !written.get() {
                    initial
                } else if polls.get() < ready_delay {
                    CONTROLLER_NOT_READY
                } else {
                    final_status
                }),
                _ => None,
            },
            || polls.get() * (TIMEOUT_NS / 4),
            || polls.set(polls.get() + 1),
        );
        (result, written.get(), polls.get())
    };
    run(HALTED, 2, 3, HALTED) == (Ok(()), true, 3)
        && run(HALTED, 5, 0, HALTED) == (Err(Error::ResetTimeout), true, 4)
        && run(HALTED, 0, 5, HALTED) == (Err(Error::ResetTimeout), true, 4)
        && run(HALTED, 0, 0, 0) == (Err(Error::NotHalted), true, 1)
        && run(CONTROLLER_NOT_READY, 0, 0, HALTED) == (Err(Error::NotHalted), false, 0)
}

#[cfg(feature = "selftest")]
fn test_stop() -> bool {
    use core::cell::Cell;

    let run = |ready, halt| {
        let polls = Cell::new(0);
        let command = Cell::new(RUN | INTERRUPT_ENABLES | (1 << 10));
        let result = stop(
            0x100,
            |offset, write| match offset {
                0 => Some(0x20),
                0x20 => {
                    if let Some(value) = write {
                        assert!(ready && polls.get() >= 1);
                        command.set(value);
                    }
                    Some(command.get())
                }
                0x24 => Some(if !ready || polls.get() == 0 {
                    CONTROLLER_NOT_READY
                } else if halt && polls.get() >= 2 && command.get() & RUN == 0 {
                    HALTED
                } else {
                    0
                }),
                // Retirement must not repeat the firmware handoff.
                _ => None,
            },
            || polls.get(),
            || polls.set(polls.get() + 1),
            4,
        );
        (result, command.get(), polls.get())
    };
    run(true, true) == (Ok(()), 1 << 10, 2)
        && run(true, false) == (Err(Error::HaltTimeout), 1 << 10, 5)
        && run(false, false) == (Err(Error::ReadyTimeout), RUN | INTERRUPT_ENABLES | (1 << 10), 4)
}

#[cfg(feature = "selftest")]
fn test_intel_port_routing() -> bool {
    let plans = [
        (true, [(USB3_ENABLE_MASK, USB3_ENABLE, 0b1000, 0b1101),
                (USB2_ROUTE_MASK, USB2_ROUTE, 0b0001, 0b1011)]),
        (false, [(USB3_ENABLE_MASK, USB3_ENABLE, 0b1101, 0b1000),
                 (USB2_ROUTE_MASK, USB2_ROUTE, 0b1011, 0b0001)]),
    ];
    let ordered = plans.into_iter().all(|(to_xhci, steps)| {
        let mut calls = 0;
        let routed = route_intel_ports(to_xhci, |register, write| {
            let (mask, control, current, desired) = steps[calls / 3];
            let expected = match calls % 3 {
                0 => (mask, None, current ^ desired),
                1 => (control, None, current),
                _ => (control, Some(desired), desired),
            };
            calls += 1;
            if (register, write) == (expected.0, expected.1) { expected.2 } else { u32::MAX }
        });
        routed && calls == 6
    });
    let mut wrote_usb2 = false;
    let rejected = !route_intel_ports(true, |register, value| {
        wrote_usb2 |= register == USB2_ROUTE && value.is_some();
        match register {
            USB3_ENABLE_MASK | USB2_ROUTE_MASK => 1,
            USB2_ROUTE => value.unwrap_or(0),
            _ => 0,
        }
    });
    ordered && rejected && wrote_usb2
        && intel_ports_return_to_ehci(0x8086, 0x1e31)
        && intel_ports_return_to_ehci(0x8086, 0x9c31)
        && !intel_ports_return_to_ehci(0x8086, 0x8c31)
        && !intel_ports_return_to_ehci(0x1033, 0x1e31)
        && intel_shared_ports(0x8086, 0x1e31, 0)
        && intel_shared_ports(0x8086, 0x8c31, 0)
        && intel_shared_ports(0x8086, 0x9c31, 0)
        && !intel_shared_ports(0x8086, 0x1e31, 0x90a8_104d)
        && !intel_shared_ports(0x8086, 0x9d2f, 0)
        && !intel_shared_ports(0x1033, 0x1e31, 0)
}

#[cfg(feature = "selftest")]
pub(super) fn test() -> bool {
    if !test_intel_port_routing() { return false; }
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
    test_reset() && test_stop() && run(true, true, 1, 0x100) == (Ok(()), true, 0, 0)
        && run(false, true, 0, 0x100) == (Ok(()), true, 0, 1)
        && run(false, false, 0, 0x100) == (Err(Error::HaltTimeout), true, 0, 1)
        && run(true, false, 0, 0x100) == (Err(Error::HaltTimeout), true, 0, 0)
        && run(true, true, 2, 0x100)
            == (Err(Error::ReadyTimeout), true, RUN | INTERRUPT_ENABLES, 0)
        && run(true, true, 0, 0x84)
            == (Err(Error::CapabilityChain), false, RUN | INTERRUPT_ENABLES, 0)
}
