//! What the board is made of, read once from the device tree at boot.
//!
//! The device tree is the only hardware description on this architecture: QEMU
//! `virt` (started with `acpi=off`) and the Raspberry Pi 5 both have one.

use super::fdt::{self, Fdt};
use crate::arch::pci::{Mcfg, Region};
use crate::limine::Request;
use crate::sync::Mutex;

#[repr(C)]
pub struct DtbResponse {
    revision: u64,
    dtb: *const u8,
}

#[used]
#[unsafe(link_section = ".limine_requests")]
static DTB: Request<DtbResponse> = Request::new([0xb40ddb48fb54bac7, 0x545081493f81ffb7], 0);

/// A PL011 serial port: (register address, interrupt).
#[derive(Clone, Copy)]
pub struct Uart {
    pub base: u64,
    pub irq: Option<u32>,
}

#[derive(Clone, Copy)]
pub struct Platform {
    pub uart: Option<Uart>,
    /// The GICv2 interrupt controller: distributor and CPU interface.
    pub gic: Option<(u64, u64)>,
    /// The interrupt of the timer that the kernel's exception level has.
    pub timer_irq: Option<u32>,
    /// The GICv2m frame, for the interrupts of PCI devices.
    pub msi: Option<u64>,
    /// Configuration space of the PCIe host.
    pub pci: Option<Mcfg>,
    /// Registers of the Raspberry Pi 5's PCIe host that leads to its RP1 chip.
    pub pi_pcie: Option<u64>,
    /// The Raspberry Pi 5's memory card slot: registers and interrupt.
    pub sd: Option<(u64, u32)>,
    /// The address of its network port.
    pub ethernet_mac: Option<[u8; 6]>,
    /// The Raspberry Pi's random number generator.
    pub rng: Option<u64>,
    /// How to call the firmware (PSCI), for power-off and restart.
    pub psci: Option<Conduit>,
    /// `/chosen/kaslr-seed`, for address layout only.
    pub seed: u64,
}

#[derive(Clone, Copy, PartialEq, Eq)]
pub enum Conduit {
    Hvc,
    Smc,
}

static PLATFORM: Mutex<Platform> = Mutex::new(Platform { uart: None, gic: None, msi: None, pci: None, pi_pcie: None, sd: None, ethernet_mac: None, rng: None, timer_irq: None, psci: None, seed: 0 });

pub fn get() -> Platform {
    *PLATFORM.lock()
}

/// The interrupt number of a GIC `interrupts` entry (type, number, flags).
fn interrupt(n: &fdt::Node, index: usize) -> Option<u32> {
    let at = index.checked_mul(3)?;
    let number = n.cell("interrupts", at.checked_add(1)?)?;
    match n.cell("interrupts", at)? {
        0 if number < 988 => Some(number + 32),
        1 if number < 16 => Some(number + 16),
        _ => None,
    }
}

/// A PCIe host whose configuration space is plain memory (ECAM). Only one whose devices see
/// the same addresses as the CPU, and the CPU's caches: drivers count on both.
fn pci(n: &fdt::Node) -> Option<Mcfg> {
    const MEMORY_SPACE: u32 = 1 << 25;
    (n.compatible(&["pci-host-ecam-generic"]) && n.enabled() && n.prop("dma-coherent").is_some()).then_some(())?;
    let (base, size) = n.reg(0)?;
    // Three cells of PCI address (the first is flags), two of CPU address, two of size.
    let windows = n.prop("ranges")?.len() / 28;
    for at in (0..windows).map(|w| w * 7) {
        let same = n.cell("ranges", at + 1)? == n.cell("ranges", at + 3)? && n.cell("ranges", at + 2)? == n.cell("ranges", at + 4)?;
        if n.cell("ranges", at)? & MEMORY_SPACE != 0 && !same {
            return None;
        }
    }
    let first = u8::try_from(n.cell("bus-range", 0).unwrap_or(0)).ok()?;
    let last = u8::try_from(n.cell("bus-range", 1).unwrap_or(255)).ok()?;
    let segment = u16::try_from(n.cell("linux,pci-domain", 0).unwrap_or(0)).ok()?;
    // `reg` begins at the first bus, a region at bus 0.
    let base = base.checked_sub(u64::from(first) << 20)?;
    (first <= last && size >= (u64::from(last - first) + 1) << 20 && base.is_multiple_of(1 << 20)).then_some(())?;
    Some(Mcfg::one(Region { base, segment, first_bus: first, last_bus: last }))
}

fn read(tree: &Fdt) -> Platform {
    let uart = |n: &fdt::Node| {
        n.compatible(&["arm,pl011"]).then_some(())?;
        Some(Uart { base: n.reg(0)?.0, irq: interrupt(n, 0) })
    };
    // The port the firmware names as console, else the first one in use.
    let console = tree.stdout_path().and_then(|path| tree.find(|n| if n.is_at(path) { uart(n) } else { None }));
    Platform {
        uart: console.or_else(|| tree.find(|n| if n.enabled() { uart(n) } else { None })),
        gic: tree.find(|n| {
            (n.compatible(&["arm,gic-400", "arm,cortex-a15-gic"]) && n.enabled()).then_some(())?;
            Some((n.reg(0)?.0, n.reg(1)?.0))
        }),
        msi: tree.find(|n| {
            (n.compatible(&["arm,gic-v2m-frame"]) && n.enabled()).then_some(())?;
            Some(n.reg(0)?.0)
        }),
        pci: tree.find(pci),
        // The chip has three such hosts. RP1's is number 2 on every Pi 5.
        pi_pcie: tree.find(|n| {
            (n.compatible(&["brcm,bcm2712-pcie"]) && n.enabled() && n.cell("linux,pci-domain", 0) == Some(2)).then_some(())?;
            Some(n.reg(0)?.0)
        }),
        // A second one of these leads to the Wi-Fi chip. Only the slot has a pin that says if a
        // card is there.
        sd: tree.find(|n| {
            (n.compatible(&["brcm,bcm2712-sdhci"]) && n.enabled() && n.cell("cd-gpios", 0).is_some()).then_some(())?;
            Some((n.reg(0)?.0, interrupt(n, 0)?))
        }),
        ethernet_mac: tree.find(|n| {
            n.compatible(&["raspberrypi,rp1-gem", "cdns,macb"]).then_some(())?;
            n.prop("local-mac-address")?.try_into().ok()
        }),
        rng: tree.find(|n| (n.compatible(&["brcm,bcm2711-rng200"]) && n.enabled()).then_some(n.reg(0)?.0)),
        // Secure, non-secure, virtual, hypervisor: `timer` uses the virtual one in
        // EL1 and the hypervisor's in EL2.
        timer_irq: tree.find(|n| {
            n.compatible(&["arm,armv8-timer"]).then_some(())?;
            interrupt(n, if super::in_el2() { 3 } else { 2 })
        }),
        psci: tree.find(|n| {
            n.compatible(&["arm,psci-1.0", "arm,psci-0.2"]).then_some(())?;
            match n.text("method")? {
                "hvc" => Some(Conduit::Hvc),
                "smc" => Some(Conduit::Smc),
                _ => None,
            }
        }),
        seed: tree
            .find(|n| if n.is_at("/chosen") { Some(u64::from(n.cell("kaslr-seed", 0)?) << 32 | u64::from(n.cell("kaslr-seed", 1)?)) } else { None })
            .unwrap_or(0),
    }
}

/// Read the device tree. Needs only the boot loader's page tables.
pub fn init() -> Platform {
    if let Some(r) = DTB.response()
        && !r.dtb.is_null()
    {
        // SAFETY: Limine maps the whole blob, whose first 8 bytes give its size, and
        // nothing writes it before the bootloader memory is reclaimed.
        let blob = unsafe {
            fdt::total_size(&*r.dtb.cast()).map(|size| core::slice::from_raw_parts(r.dtb, size))
        };
        if let Some(tree) = blob.and_then(Fdt::new) {
            *PLATFORM.lock() = read(&tree);
        }
    }
    get()
}
