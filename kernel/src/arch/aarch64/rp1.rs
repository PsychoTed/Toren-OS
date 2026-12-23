//! The USB controllers of the Raspberry Pi 5, which sit in its RP1 chip behind a PCIe link.
//!
//! The PCIe host is Broadcom's own, without the standard configuration space (ECAM). The boot
//! firmware brings it up, and leaves it so with `pciex4_reset=0` in config.txt. Then the two USB
//! controllers are ordinary xHCI registers at a fixed place in one of RP1's address windows
//! ("RP1 Peripherals", Raspberry Pi Ltd, chapter 2). They are not PCI functions of their own, but
//! the kernel gives drivers PCI functions, so each gets a configuration page in memory: the
//! assignment, reset and retirement of `arch::pci` then work as for any other controller.
//!
//! Two things differ from the PCIe hosts that `platform::pci` accepts. The devices do not see the
//! CPU's caches, and memory begins at another address for them: see `Fixed::dma_offset`. And their
//! interrupts are not routed yet: `msi::poll` wakes the drivers at every timer tick instead.
//!
//! Register names and places: the Linux and U-Boot drivers `pcie-brcmstb`.

use super::{msi, platform, read32, write32};
use crate::arch::pci::{self, Fixed};
use crate::mm::{MapFlags, map_phys};

/// Size of the host's registers.
pub const HOST_SIZE: u64 = 0xa000;
const COMMAND: u64 = 0x04;
const MEMORY_AND_MASTER: u32 = 1 << 1 | 1 << 2;
/// Bus numbers of the host's own bridge: primary, secondary, subordinate.
const BUSES: u64 = 0x18;
/// The memory that the bridge passes on: base and limit, in units of 1 MiB from bit 4 and 20.
const BRIDGE: u64 = 0x20;
/// Four windows from the CPU to the bus: the bus address, 8 bytes apart.
const WINDOW: u64 = 0x400c;
/// Three windows to memory: the low half of the address the device uses, with a size code (the
/// high half follows), and the physical address behind it, with an on bit.
const INBOUND: [(u64, u64); 3] = [(0x402c, 0x40ac), (0x4034, 0x40b4), (0x403c, 0x40bc)];
const INBOUND_SIZE: u32 = 0x1f;
const STATUS: u64 = 0x4068;
const LINK_UP: u32 = 1 << 4 | 1 << 5;
/// First and last MiB of the window for the CPU, 4 bytes apart, and the bits above, 8 apart.
const WINDOW_BASE_LIMIT: u64 = 0x4070;
const WINDOW_ABOVE: u64 = 0x4080;
const ERRORS: u64 = 0x40a4;
/// Answer a failed read with ones, not with an exception.
const NO_READ_ERRORS: u32 = 1 << 13 | 1 << 19;
const REMAP_ON: u32 = 1;
const FAILED_READ: u64 = 0x4170;
const DEVICE: u64 = 0x8000;
const DEVICE_INDEX: u64 = 0x9000;

/// RP1's PCI identity (device, vendor).
const RP1: u32 = 0x0001_1de4;
const BAR1: u64 = 0x14;
const BAR1_SIZE: u64 = 0x40_0000;
/// The controllers in BAR 1.
const USB: [u64; 2] = [0x20_0000, 0x30_0000];
const USB_SIZE: u64 = 0x10_0000;

/// Where memory begins for the devices, from the inbound window's registers. The window has to
/// begin at physical address 0 and hold all memory that `frame::alloc_dma32` can give.
fn inbound(low: u32, high: u32, remap: [u32; 2]) -> Option<u64> {
    let size = low & INBOUND_SIZE;
    let address = u64::from(high) << 32 | u64::from(low & !0xfff);
    // Codes 1 to 21 are 64 KiB to 64 GiB, so 17 is 4 GiB.
    ((17..=21).contains(&size) && address != 0 && remap[0] & !0xfff == 0 && remap[0] & REMAP_ON != 0 && remap[1] & 0xff == 0).then_some(address)
}

/// Where the CPU finds BAR 1 at bus address `bar`, if this window covers it: the window's bus
/// address (low, high), its base and limit register, and what is above those (base, limit).
fn outbound(bar: u64, bus: [u32; 2], base_limit: u32, above: [u32; 2]) -> Option<u64> {
    let bus = u64::from(bus[1]) << 32 | u64::from(bus[0] & !0xf_ffff);
    let megabytes = |low: u32, above: u32| u64::from(low & 0xfff) | u64::from(above & 0xff) << 12;
    let (first, last) = (megabytes(base_limit >> 4, above[0]), megabytes(base_limit >> 20, above[1]));
    let size = (last + 1).checked_sub(first)? << 20;
    let at = bar.checked_sub(bus)?;
    (first != 0 && at + BAR1_SIZE <= size).then_some((first << 20) + at)
}

/// What the firmware left of the network port, for the boot log.
fn ethernet(base: u64) {
    const CLOCKS: u64 = 0x1_8000;
    const PLL: u64 = 0x2_0000;
    const PINS: u64 = 0xd_4000;
    const MAC: u64 = 0x10_0000;
    const SETUP: u64 = 0x10_4000;
    let show = |what: &str, at: u64, registers: [u64; 6]| match pci::peek(base + at, registers) {
        Some(v) => crate::println!("RP1: net {what}: {:x} {:x} {:x} {:x} {:x} {:x}", v[0], v[1], v[2], v[3], v[4], v[5]),
        None => crate::println!("RP1: net {what}: not mapped"),
    };
    show("clocks", CLOCKS, [0x14, 0x64, 0x68, 0x70, 0x134, 0x138]);
    show("pll", PLL, [0x0, 0x4, 0x8, 0xc, 0x10, 0x14]);
    show("reset pin", PINS, [0x20, 0x24, 0x1_0000, 0x1_0004, 0x1_0008, 0x1_c014]);
    show("mac", MAC, [0xfc, 0x00, 0x04, 0x08, 0x0c, 0x10]);
    show("mac", MAC, [0x54, 0x88, 0x8c, 0x284, 0x290, 0x294]);
    show("setup", SETUP, [0x00, 0x04, 0x08, 0x0c, 0x10, 0x14]);
    // The chip on the port, through the MAC's management registers: turn them on with the
    // slowest clock, and read it at address 1.
    let mac = base + MAC;
    let phy = |register: u32| {
        pci::poke(mac, 0x34, 0x6002_0000 | 1 << 23 | register << 18)?;
        for _ in 0..10 {
            super::smp::delay_ms(1);
            if pci::peek(mac, [0x08])?[0] & 1 << 2 != 0 {
                return Some(pci::peek(mac, [0x34])?[0] & 0xffff);
            }
        }
        None
    };
    let ready = pci::peek(mac, [0x00, 0x04]).and_then(|[control, config]| {
        pci::poke(mac, 0x04, config | 7 << 18)?;
        pci::poke(mac, 0x00, control | 1 << 4)
    });
    if ready.is_some() {
        crate::println!("RP1: net phy: {:x?}", [0, 1, 2, 3, 5, 10].map(phy));
    }
}

/// Give the USB controllers to `arch::pci`. The error is for the boot log.
pub fn init() -> Result<(), &'static str> {
    let Some(host) = platform::get().pi_pcie else { return Err("the device tree has no usable generic PCIe host") };
    let host = map_phys(host, HOST_SIZE, MapFlags::MMIO).map_err(|_| "cannot map the Pi's PCIe host")? as u64;
    // SAFETY (both): registers of the host, mapped for good. Nothing else uses them.
    let read = |at| unsafe { read32(host + at) };
    let write = |at, value| unsafe { write32(host + at, value) };

    let status = read(STATUS);
    crate::println!("RP1: PCIe status {status:#x}, command {:#x}, buses {:#x}, bridge {:#x}", read(COMMAND), read(BUSES), read(BRIDGE));
    if status == u32::MAX || status & LINK_UP != LINK_UP {
        return Err("the PCIe link to RP1 is down (config.txt needs pciex4_reset=0)");
    }
    // From here on a device that does not answer gives ones.
    write(FAILED_READ, u32::MAX);
    write(ERRORS, read(ERRORS) | NO_READ_ERRORS);

    let window = || INBOUND.into_iter().find_map(|(seen, real)| inbound(read(seen), read(seen + 4), [read(real), read(real + 4)]));
    for (seen, real) in INBOUND {
        crate::println!("RP1: memory window {:#x} {:#x}, at {:#x} {:#x}", read(seen), read(seen + 4), read(real), read(real + 4));
    }
    let offset = match window() {
        Some(offset) => offset,
        None => {
            // As the device tree has it (and Linux sets it): 64 GiB from 0x10_0000_0000.
            let (seen, real) = INBOUND[1];
            write(seen, 21);
            write(seen + 4, 0x10);
            write(real, REMAP_ON);
            write(real + 4, 0);
            crate::println!("RP1: memory window set by the kernel");
            window().ok_or("RP1 gets no window to memory")?
        }
    };

    if read(BUSES) >> 8 & 0xff != 1 {
        write(BUSES, read(BUSES) & 0xff00_0000 | 0x01_0100);
    }
    write(DEVICE_INDEX, 1 << 20); // bus 1, device 0, function 0
    let identity = read(DEVICE);
    let bar = read(DEVICE + BAR1);
    crate::println!("RP1: device {identity:#010x}, command {:#x}, BAR1 {bar:#x}", read(DEVICE + COMMAND));
    if identity != RP1 {
        return Err("no RP1 behind the Pi's PCIe host");
    }
    // Zero is an address like any other here.
    if bar & 7 != 0 {
        return Err("RP1's registers are not where a 32-bit BAR can be");
    }
    let bar = u64::from(bar & !0xf);
    let window = |n: u64| {
        let (bus, above) = (WINDOW + 8 * n, WINDOW_ABOVE + 8 * n);
        ([read(bus), read(bus + 4)], read(WINDOW_BASE_LIMIT + 4 * n), [read(above), read(above + 4)])
    };
    for (bus, base_limit, above) in (0..4).map(window) {
        crate::println!("RP1: window {:#x} {:#x}, {base_limit:#x} {:#x} {:#x}", bus[0], bus[1], above[0], above[1]);
    }
    let base = (0..4).map(window).find_map(|(bus, base_limit, above)| outbound(bar, bus, base_limit, above))
        .ok_or("the firmware left no usable window to RP1")?;
    let bridge = read(BRIDGE);
    let (first, last) = (u64::from(bridge & 0xfff0) << 16, u64::from(bridge | 0xf_ffff));
    if bar < first || bar + BAR1_SIZE - 1 > last {
        write(BRIDGE, (bar >> 16) as u32 & 0xfff0 | (bar + BAR1_SIZE - 1) as u32 & 0xfff0_0000);
    }
    // The upper half of the register is status bits, which a one clears.
    for at in [COMMAND, DEVICE + COMMAND] {
        write(at, read(at) & 0xffff | MEMORY_AND_MASTER);
    }

    msi::poll_instead();
    ethernet(base);
    let mut found = 0;
    for (device, at) in USB.into_iter().enumerate() {
        let base = base + at;
        // CAPLENGTH and HCIVERSION, then the core's identity and mode (Synopsys DWC3).
        let [version, core, mode] = pci::peek(base, [0, 0xc120, 0xc110]).ok_or("cannot map a USB controller")?;
        crate::println!("RP1: USB {device} at {base:#x}: xHCI {version:#010x}, core {core:#010x}, mode {mode:#010x}");
        if version >> 16 < 0x100 || version == u32::MAX {
            continue;
        }
        pci::add_fixed(Fixed { device: device as u8, vendor: RP1 as u16, product: (RP1 >> 16) as u16, class: 0x0c_0330, base, size: USB_SIZE, dma_offset: offset, irq: 0 })
            .ok_or("no memory for a USB controller")?;
        found += 1;
    }
    if found == 0 { Err("RP1's USB controllers do not answer") } else { Ok(()) }
}

#[cfg(feature = "selftest")]
pub fn test() -> bool {
    // The windows of the Pi 5's own device tree.
    inbound(0x15, 0x10, [1, 0]) == Some(0x10_0000_0000)
        && inbound(0, 0x10, [1, 0]).is_none()
        && inbound(0x15, 0x10, [0, 0]).is_none()
        && inbound(0x15, 0x10, [1, 0x10]).is_none()
        && inbound(0x10, 0x10, [1, 0]).is_none()
        // 4 GiB at 0x1f_0000_0000, from bus address 0.
        && outbound(0, [0, 0], 0xfff0_0000, [0x1f, 0x1f]) == Some(0x1f_0000_0000)
        && outbound(0x50_0000, [0x40_0000, 0], 0x00f0_0000, [0x1f, 0x1f]) == Some(0x1f_0010_0000)
        && outbound(0, [0, 4], 0xfff0_0000, [0x1c, 0x1c]).is_none()
        && outbound(0, [0, 0], 0x0020_0000, [0x1f, 0x1f]).is_none()
        && outbound(0, [0, 0], 0, [0, 0]).is_none()
}
