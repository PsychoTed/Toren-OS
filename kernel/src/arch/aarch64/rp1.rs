//! The USB controllers and the network port of the Raspberry Pi 5, which sit in its RP1 chip
//! behind a PCIe link.
//!
//! The PCIe host is Broadcom's own, without the standard configuration space (ECAM). The boot
//! firmware brings it up, and leaves it so with `pciex4_reset=0` in config.txt. Then the two USB
//! controllers are ordinary xHCI registers at a fixed place in one of RP1's address windows
//! ("RP1 Peripherals", Raspberry Pi Ltd, chapter 2). They are not PCI functions of their own, but
//! the kernel gives drivers PCI functions, so each gets a configuration page in memory: the
//! assignment, reset and retirement of `arch::pci` then work as for any other controller.
//!
//! Two things differ from the PCIe hosts that `platform::pci` accepts. The devices do not see the
//! CPU's caches, and memory begins at another address for them: see `Fixed::dma_offset`. And RP1
//! makes messages of their interrupts, which another block of the main chip (MIP) turns into
//! lines of the interrupt controller. That way is tried at boot, with a test bit that RP1 has
//! for it. If nothing arrives, `msi::poll` wakes the drivers at every timer tick instead.
//!
//! Register names and places: the Linux and U-Boot drivers `pcie-brcmstb`, and Linux's
//! `rp1_pci` and `irq-bcm2712-mip`.

use super::{gic, msi, platform, read32, rp1_net, write32};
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
/// More such windows, which the firmware has no use for.
const MORE_INBOUND: [(u64, u64); 3] = [(0x40d4, 0x410c), (0x40dc, 0x4114), (0x40e4, 0x411c)];
const FAILED_READ: u64 = 0x4170;
const DEVICE: u64 = 0x8000;
const DEVICE_INDEX: u64 = 0x9000;

/// RP1's PCI identity (device, vendor).
const RP1: u32 = 0x0001_1de4;
const BAR1: u64 = 0x14;
const BAR1_SIZE: u64 = 0x40_0000;
/// The controllers in BAR 1, with the number of their interrupt.
const USB: [(u64, u32); 2] = [(0x20_0000, 31), (0x30_0000, 36)];
const NET_INTERRUPT: u32 = 6;
const INTERRUPTS: [u32; 3] = [NET_INTERRUPT, USB[0].1, USB[1].1];
const USB_SIZE: u64 = 0x10_0000;
/// The port's device number, after USB (0 and 1) and the memory card slot (2).
const NET_DEVICE: u8 = 3;

/// The table of RP1's messages (MSI-X), 16 bytes each, is in this BAR.
const BAR0: u64 = 0x10;
const CAPABILITIES: u64 = 0x34;
const MSIX: u32 = 0x11;
const MSIX_ON: u32 = 1 << 31;
const MSIX_MASKED: u32 = 1 << 30;
/// A register per interrupt in BAR 1, with twins that set and clear single bits.
const SOURCES: u64 = 0x10_8000;
const SOURCES_SET: u64 = 0x800;
const SOURCES_CLEAR: u64 = 0xc00;
const SOURCE_ON: u32 = 1 << 0;
const SOURCE_TEST: u32 = 1 << 1;
/// A message again and again until it is answered. Without it there is one for each rise.
const SOURCE_REPEAT: u32 = 1 << 3;

/// The main chip's block that takes the messages: where it is, where RP1 finds it, and the
/// interrupt that it makes of message 0.
const MIP: u64 = 0x10_0013_0000;
const MIP_SEEN: u64 = 0xff_ffff_f000;
const MIP_FIRST: u32 = 32 + 128;
/// Edge or level, and masks for this CPU and for the other processor (two halves each).
const MIP_EDGE: [u64; 2] = [0x20, 0x30];
const MIP_MASK: [u64; 2] = [0x40, 0x50];
const MIP_OTHER_MASK: [u64; 2] = [0x60, 0x70];
/// The size code of a 4 KiB window.
const WINDOW_4K: u32 = 0x1c;

/// Where memory begins for the devices, from the inbound window's registers. The window has to
/// begin at physical address 0 and hold all memory that `frame::alloc_dma32` can give.
fn inbound(low: u32, high: u32, remap: [u32; 2]) -> Option<u64> {
    let size = low & INBOUND_SIZE;
    let address = u64::from(high) << 32 | u64::from(low & !0xfff);
    // Codes 1 to 21 are 64 KiB to 64 GiB, so 17 is 4 GiB.
    ((17..=21).contains(&size) && address != 0 && remap[0] & !0xfff == 0 && remap[0] & REMAP_ON != 0 && remap[1] & 0xff == 0).then_some(address)
}

/// Where the CPU finds the BAR of `length` bytes at bus address `bar`, if this window covers it:
/// the window's bus address (low, high), its base and limit register, and what is above those
/// (base, limit).
fn outbound(bar: u64, length: u64, bus: [u32; 2], base_limit: u32, above: [u32; 2]) -> Option<u64> {
    let bus = u64::from(bus[1]) << 32 | u64::from(bus[0] & !0xf_ffff);
    let megabytes = |low: u32, above: u32| u64::from(low & 0xfff) | u64::from(above & 0xff) << 12;
    let (first, last) = (megabytes(base_limit >> 4, above[0]), megabytes(base_limit >> 20, above[1]));
    let size = (last + 1).checked_sub(first)? << 20;
    let at = bar.checked_sub(bus)?;
    (first != 0 && at + length <= size).then_some((first << 20) + at)
}

/// Bring the interrupts of the controllers in use to the interrupt controller, and check with a
/// test message each that they arrive. `base` and `bar`: where the CPU and the bus have BAR 1.
/// `place`: where the CPU finds a BAR.
fn interrupts(
    read: &dyn Fn(u64) -> u32,
    write: &dyn Fn(u64, u32),
    base: u64,
    bar: u64,
    place: &dyn Fn(u64, u64) -> Option<u64>,
) -> Result<(), &'static str> {
    const TABLE_BYTES: u64 = 16 * 64;
    let mut at = u64::from(read(DEVICE + CAPABILITIES) & 0xfc);
    // Each is at least 4 bytes and starts after the header.
    for _ in 0..48 {
        if at < 0x40 || read(DEVICE + at) & 0xff == MSIX {
            break;
        }
        at = u64::from(read(DEVICE + at) >> 8 & 0xfc);
    }
    if at < 0x40 {
        return Err("RP1 has no MSI-X capability");
    }
    let capability = DEVICE + at;
    let (control, table) = (read(capability), read(capability + 4));
    if (control >> 16 & 0x7ff) < INTERRUPTS[2] || table & 7 != 0 {
        return Err("RP1's message table is not where it is on other boards");
    }
    let table = u64::from(table & !7);
    let mut bar0 = u64::from(read(DEVICE + BAR0) & !0xf);
    if bar0 < bar + BAR1_SIZE && bar0 + table + TABLE_BYTES > bar || bar0 == 0 {
        // The firmware did not place it. Behind BAR 1, clear of BAR 2 (64 KiB).
        bar0 = bar + BAR1_SIZE + 0x10_0000;
        write(DEVICE + BAR0, bar0 as u32);
    }
    let bridge = read(BRIDGE);
    if bar0 + table + TABLE_BYTES - 1 > u64::from(bridge | 0xf_ffff) {
        write(BRIDGE, bridge & 0xffff | (bar0 + table + TABLE_BYTES - 1) as u32 & 0xfff0_0000);
    }
    let table = place(bar0, table + TABLE_BYTES).ok_or("the CPU has no window to RP1's message table")? + table;

    // RP1 needs a window to the block that takes the messages.
    let (low, high) = (MIP_SEEN as u32 | WINDOW_4K, (MIP_SEEN >> 32) as u32);
    let mut windows = INBOUND.into_iter().chain(MORE_INBOUND);
    let ready = windows.clone().any(|(seen, _)| read(seen) == low && read(seen + 4) == high);
    if !ready {
        let (seen, real) = windows.rfind(|&(seen, _)| read(seen) & INBOUND_SIZE == 0).ok_or("no free window for RP1's messages")?;
        write(real, MIP as u32 | REMAP_ON);
        write(real + 4, (MIP >> 32) as u32);
        write(seen + 4, high);
        write(seen, low);
    }
    let mip = |at, value| pci::poke(MIP, at, value).ok_or("cannot map the block for RP1's messages");
    for half in 0..2 {
        mip(MIP_EDGE[half], u32::MAX)?;
        mip(MIP_OTHER_MASK[half], u32::MAX)?;
        mip(MIP_MASK[half], 0)?;
    }

    let source = |twin: u64, number: u32, bits| pci::poke(base + SOURCES + twin, 8 + 4 * u64::from(number), bits).ok_or("cannot map RP1's interrupts");
    for number in INTERRUPTS {
        let entry = table + 16 * u64::from(number);
        for (at, value) in [(0, MIP_SEEN as u32), (4, high), (8, number), (12, 0)] {
            pci::poke(entry, at, value).ok_or("cannot map RP1's message table")?;
        }
        source(SOURCES_CLEAR, number, SOURCE_REPEAT | SOURCE_TEST)?;
    }
    write(capability, control & !MSIX_MASKED | MSIX_ON);
    let mut result = Ok(());
    for number in INTERRUPTS {
        let irq = MIP_FIRST + number;
        gic::set_edge(irq);
        source(SOURCES_SET, number, SOURCE_ON)?;
        gic::take_pending(irq);
        source(SOURCES_SET, number, SOURCE_TEST)?;
        let arrived = (0..10).any(|_| {
            super::smp::delay_ms(1);
            gic::take_pending(irq)
        });
        source(SOURCES_CLEAR, number, SOURCE_TEST)?;
        crate::println!("RP1: interrupt {number} as {irq}: {}", if arrived { "arrives" } else { "does not arrive" });
        if !arrived {
            result = Err("a test message did not arrive");
        }
    }
    if result.is_err() {
        for number in INTERRUPTS {
            source(SOURCES_CLEAR, number, SOURCE_ON)?;
        }
    }
    result
}

/// Give the USB controllers and the network port to `arch::pci`. The error is for the boot log.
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
    let base = (0..4).map(window).find_map(|(bus, base_limit, above)| outbound(bar, BAR1_SIZE, bus, base_limit, above))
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

    let place = |bar: u64, length: u64| (0..4).map(window).find_map(|(bus, base_limit, above)| outbound(bar, length, bus, base_limit, above));
    let routed = match interrupts(&read, &write, base, u64::from(bar as u32), &place) {
        Ok(()) => true,
        Err(error) => {
            crate::println!("RP1: no interrupts, looking 100 times a second instead: {error}");
            msi::poll_instead();
            false
        }
    };
    let irq = |number: u32| if routed { MIP_FIRST + number } else { 0 };
    let mut found = 0;
    for (device, (at, number)) in USB.into_iter().enumerate() {
        let base = base + at;
        // CAPLENGTH and HCIVERSION, then the core's identity and mode (Synopsys DWC3).
        let [version, core, mode] = pci::peek(base, [0, 0xc120, 0xc110]).ok_or("cannot map a USB controller")?;
        crate::println!("RP1: USB {device} at {base:#x}: xHCI {version:#010x}, core {core:#010x}, mode {mode:#010x}");
        if version >> 16 < 0x100 || version == u32::MAX {
            continue;
        }
        pci::add_fixed(Fixed { device: device as u8, vendor: RP1 as u16, product: (RP1 >> 16) as u16, class: 0x0c_0330, base, size: USB_SIZE, dma_offset: offset, irq: irq(number) })
            .ok_or("no memory for a USB controller")?;
        found += 1;
    }
    match rp1_net::init(base) {
        Ok(()) => pci::add_fixed(Fixed {
            device: NET_DEVICE,
            vendor: pci::NET_VENDOR,
            product: pci::NET_PRODUCT,
            class: pci::NET_CLASS,
            base: base + rp1_net::PORT,
            size: rp1_net::PORT_SIZE,
            dma_offset: offset,
            irq: irq(NET_INTERRUPT),
        })
        .ok_or("no memory for the network port")?,
        Err(error) => crate::println!("RP1: no network port: {error}"),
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
        && outbound(0, BAR1_SIZE, [0, 0], 0xfff0_0000, [0x1f, 0x1f]) == Some(0x1f_0000_0000)
        && outbound(0x50_0000, BAR1_SIZE, [0x40_0000, 0], 0x00f0_0000, [0x1f, 0x1f]) == Some(0x1f_0010_0000)
        && outbound(0, BAR1_SIZE, [0, 4], 0xfff0_0000, [0x1c, 0x1c]).is_none()
        && outbound(0, BAR1_SIZE, [0, 0], 0x0020_0000, [0x1f, 0x1f]).is_none()
        && outbound(0, BAR1_SIZE, [0, 0], 0, [0, 0]).is_none()
        && rp1_net::test()
}
