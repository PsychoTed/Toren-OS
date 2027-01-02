//! PCI enumeration through PCIe ECAM, which ACPI MCFG or a device tree describes, and the
//! assignment of functions to user-space drivers.

use crate::cap::{Object, Table, rights};
use crate::mm::{self, MapFlags, PAGE_SIZE, tryarc::TryArc};
use crate::sync::Mutex;
use alloc::vec::Vec;
#[cfg(feature = "selftest")]
use core::sync::atomic::{AtomicBool, AtomicU64, Ordering};

const BUS_BYTES: u64 = 1 << 20;
const MAX_REGIONS: usize = 8;
const MAX_FUNCTIONS: usize = 1024;
// The heap occupies the lower part of its slot. Reserve the last page
// for temporary PCI configuration and xHCI register accesses.
const PROBE_VA: u64 = mm::slot_base(mm::SLOT_STACKS) - PAGE_SIZE;
const COMMAND_DECODE: u16 = 3;
const COMMAND_MEMORY: u16 = 1 << 1;
const COMMAND_INTX_DISABLE: u16 = 1 << 10;
const COMMAND_MASTER: u16 = 4;
const XHCI_CLASS: u32 = 0x0c0330;
// Driver faults can retire from an interrupt context. Bound the poll
// without asking the scheduler to sleep. xHCI specifies a 16 ms halt.
const XHCI_RETIRE_TIMEOUT_NS: u64 = 20_000_000;
const RETIRE_ALIAS_TIMEOUT_NS: u64 = 100_000_000;
const HOST_BRIDGE: u32 = 0x0600;
const ISA_BRIDGE: u32 = 0x0601;
const PCI_BRIDGE: u32 = 0x0604;

#[derive(Clone, Copy, PartialEq, Eq)]
pub struct Region {
    pub base: u64,
    pub segment: u16,
    pub first_bus: u8,
    pub last_bus: u8,
}

#[derive(Clone, Copy, PartialEq, Eq)]
pub struct Mcfg {
    regions: [Region; MAX_REGIONS],
    count: usize,
}

impl Mcfg {
    pub const EMPTY: Self = Self {
        regions: [Region {
            base: 0,
            segment: 0,
            first_bus: 0,
            last_bus: 0,
        }; MAX_REGIONS],
        count: 0,
    };

    #[cfg(target_arch = "aarch64")]
    pub fn one(region: Region) -> Self {
        let mut mcfg = Self { count: 1, ..Self::EMPTY };
        mcfg.regions[0] = region;
        mcfg
    }
}

impl Region {
    fn bus_base(self, bus: u8) -> u64 {
        // MCFG bases refer to bus zero, even when the first usable bus is higher.
        self.base + u64::from(bus) * BUS_BYTES
    }

    fn extent(self) -> (u64, u64) {
        (
            self.bus_base(self.first_bus),
            self.bus_base(self.last_bus) + BUS_BYTES,
        )
    }
}

/// The machine's MCFG, with a line in the log when the number of regions makes it unusable.
/// Apart from [`parse_mcfg`], which the self-test runs while `selftest --json` prints.
pub fn read_mcfg(table: &[u8]) -> Mcfg {
    let payload = table.get(44..).unwrap_or(&[]);
    let (regions, rest) = (payload.len() / 16, payload.len() % 16);
    if rest != 0 || !(1..=MAX_REGIONS).contains(&regions) {
        crate::println!("PCI: MCFG table has {regions} regions and {rest} bytes more, limit {MAX_REGIONS} regions");
    }
    parse_mcfg(table).unwrap_or(Mcfg::EMPTY)
}

/// Parse the payload of a checksum-verified MCFG. A malformed or ambiguous
/// allocation invalidates the table before the kernel touches any MMIO.
fn parse_mcfg(table: &[u8]) -> Option<Mcfg> {
    let mut entries = table.get(44..)?.chunks_exact(16);
    if !entries.remainder().is_empty() || !(1..=MAX_REGIONS).contains(&entries.len()) {
        return None;
    }
    let mut mcfg = Mcfg::EMPTY;
    for entry in &mut entries {
        let region = Region {
            base: u64::from_le_bytes(entry[..8].try_into().ok()?),
            segment: u16::from_le_bytes(entry[8..10].try_into().ok()?),
            first_bus: entry[10],
            last_bus: entry[11],
        };
        let end = region
            .base
            .checked_add((u64::from(region.last_bus) + 1) * BUS_BYTES)?;
        if region.base == 0 || region.base % BUS_BYTES != 0 || region.first_bus > region.last_bus {
            return None;
        }
        let start = region.bus_base(region.first_bus);
        for previous in &mcfg.regions[..mcfg.count] {
            let (other_start, other_end) = previous.extent();
            if (start < other_end && other_start < end)
                || (region.segment == previous.segment
                    && region.first_bus <= previous.last_bus
                    && previous.first_bus <= region.last_bus)
            {
                return None;
            }
        }
        mcfg.regions[mcfg.count] = region;
        mcfg.count += 1;
    }
    Some(mcfg)
}

#[derive(Clone, Copy)]
pub struct Function {
    pub segment: u16,
    pub bus: u8,
    pub device: u8,
    pub function: u8,
    pub vendor: u16,
    pub product: u16,
    /// Class, subclass and programming interface, packed most significant first.
    pub class: u32,
    config: u64,
    root_bus: u8,
    msix: Result<Option<[MsixRange; 2]>, ()>,
    msix_pages: Option<[(u64, u64); 2]>,
    bars: [Option<MemoryBar>; 6],
    rom: Option<MemoryBar>,
    inventory_complete: bool,
    logged_no_pcie: bool,
    inventory_error: Option<ProbeError>,
    quarantine: Option<Quarantine>,
    assigned: bool,
    returning_usb_ports: bool,
    root: Option<u32>,
    owner: u64,
    /// The last driver start result, for `hwinfo`.
    note: Option<DriverNote>,
    /// The kind of guest that has a driver for it, says `driver-list` ([`find_guests`]).
    guest: Option<DriverClass>,
    /// Only the guest of this driver package has it, which is not part of the system (`virtual_guest::packages`).
    package: Option<u8>,
}

impl Function {
    fn address(&self) -> (u16, u8, u8, u8) {
        (self.segment, self.bus, self.device, self.function)
    }
}

/// What happened when the kernel last tried to start a driver on a
/// function. `hwinfo` shows it next to the live state, so a hardware
/// report says why a controller has no running driver.
#[derive(Clone, Copy, Debug)]
pub enum DriverNote {
    /// The kernel refused the assignment.
    Denied(ClaimError),
    /// Assigned, but the driver program did not start.
    StartFailed,
    /// Started (the driver may have ended since).
    Started,
    /// A storage driver that serves its disk to the file service.
    Serving,
    /// A storage driver that found no disk and ended.
    NoDisk,
    /// A storage driver that listed its disks and ended (the hardware test).
    Listed,
    /// A storage driver that neither served nor reported "no disk" in time.
    NotReady,
    /// The driver ended with `exit(code)` while it held the function.
    Exited(u32),
    /// The driver was stopped by a CPU exception (DOS-186).
    Faulted { vector: u8, rip: u64, address: Option<u64> },
    /// The driver was stopped for a bad syscall return address.
    BadReturn,
    /// A network card that no virtual machine can have (ADR-0067).
    #[cfg(target_arch = "x86_64")]
    NotLent(NotLent, Option<(u16, u8, u8, u8)>, Option<Step>),
}

/// Why a network card is not lent to a virtual machine. The numbers are in docs/ABI.md. The first four are what can be missing
/// in its protection: they stop it only if the user wants that ([`ONLY_SHIELDED`]).
#[cfg(target_arch = "x86_64")]
#[derive(Clone, Copy, Debug)]
pub enum NotLent {
    /// No IOMMU is on.
    NoIommu = 1,
    /// None that is on stands before the card, or it goes past it.
    PastIommu = 2,
    /// It can send false interrupts.
    InterruptsUnchecked = 3,
    /// It can reach a device that is in use.
    Neighbour = 4,
    NoMessages = 5,
    NoReset = 6,
    /// One of [`Step`].
    Failed = 7,
    /// It is not shielded, and the memory that a guest then needs is not there.
    NoMemory = 8,
}

#[cfg(target_arch = "x86_64")]
impl NotLent {
    /// The card uses real addresses, and nothing checks them.
    pub fn reaches_all(self) -> bool {
        matches!(self, Self::NoIommu | Self::PastIommu)
    }

    pub(crate) fn text(self) -> &'static str {
        match self {
            Self::NoIommu => "no IOMMU is on",
            Self::PastIommu => "it goes past the IOMMU",
            Self::InterruptsUnchecked => "the IOMMU does not check interrupts",
            Self::Neighbour => "it can reach a device in use",
            Self::NoMessages => "it has no MSI",
            Self::NoReset => "it is not a PCI Express card",
            Self::Failed => "see the log",
            Self::NoMemory => "there is no memory in one piece for it",
        }
    }
}

/// What did not work when a function was reset or made ready for a virtual machine. The numbers are in docs/ABI.md, and
/// `hwinfo` has the same words.
#[derive(Clone, Copy, Debug)]
#[cfg_attr(target_arch = "aarch64", allow(dead_code))]
pub enum Step {
    Stop = 1,
    OldRequests = 2,
    Silent = 3,
    Unwritable = 4,
    NoTrace = 5,
    PortDamaged = 6,
    PortUnwritable = 7,
    LinkDown = 8,
    Gone = 9,
    StillAsking = 10,
    StillMaster = 11,
    CommandKept = 12,
    AddressesKept = 13,
    Damaged = 14,
    AddressesLost = 15,
    MessagesOn = 16,
    NoSnoop = 17,
    MemoryOff = 18,
    ChipKept = 19,
}

impl Step {
    fn text(self) -> &'static str {
        match self {
            Step::Stop => "it cannot be stopped",
            Step::OldRequests => "it still waits for answers",
            Step::Silent => "it does not answer",
            Step::Unwritable => "its registers cannot be written",
            Step::NoTrace => "nothing would show that it was reset",
            Step::PortDamaged => "its port is damaged",
            Step::PortUnwritable => "the registers of its port cannot be written",
            Step::LinkDown => "its link did not come back after the reset",
            Step::Gone => "it did not come back after the reset",
            Step::StillAsking => "it waits for answers after the reset",
            Step::StillMaster => "it may still reach memory after the reset",
            Step::CommandKept => "its command register was not cleared by the reset",
            Step::AddressesKept => "its addresses were not cleared by the reset",
            Step::Damaged => "it came back damaged from the reset",
            Step::AddressesLost => "it did not take its addresses back after the reset",
            Step::MessagesOn => "its MSI-X does not turn off",
            Step::NoSnoop => "No Snoop cannot be turned off",
            Step::MemoryOff => "its registers do not turn on",
            Step::ChipKept => "neither its port nor its own command resets it",
        }
    }
}

static FUNCTIONS: Mutex<Vec<Function>> = Mutex::new(Vec::new());
static SCAN_COMPLETE: core::sync::atomic::AtomicBool = core::sync::atomic::AtomicBool::new(false);
/// A bridge was left out, with everything behind it. Drivers can start all the same: every
/// function that was found is known in full.
static BRIDGE_SKIPPED: core::sync::atomic::AtomicBool = core::sync::atomic::AtomicBool::new(false);
static PROBE_SLOT: Mutex<()> = Mutex::new(());
static SUPERVISOR: Mutex<Option<&'static Table>> = Mutex::new(None);

fn supervisor() -> Result<&'static Table, ClaimError> {
    let mut slot = SUPERVISOR.lock();
    if let Some(table) = *slot {
        return Ok(table);
    }
    let table = Table::with_owner(0).map_err(|_| ClaimError::NoMemory)?;
    let table = alloc::boxed::Box::leak(mm::try_box(table).map_err(|_| ClaimError::NoMemory)?);
    *slot = Some(table);
    Ok(table)
}

/// The bridges seen and skipped, or why the whole region is left out.
fn scan(region: Region, found: &mut Vec<Function>, trace: bool) -> Result<Bridges, &'static str> {
    let (start, end) = region.extent();
    // An ECAM window may be omitted from the memory map or marked reserved.
    // Reject overlap with anything firmware describes as owned memory.
    if crate::limine::memmap().iter().any(|e| {
        e.length != 0
            && e.kind != crate::limine::MEMMAP_RESERVED
            && start < e.base.saturating_add(e.length)
            && e.base < end
    }) {
        return Err("ECAM range overlaps other memory");
    }
    scan_with(region, found, |bus| {
        let base = region.bus_base(bus);
        if trace {
            crate::println!("PCI trace: segment={:04x} bus={bus:02x} map base={base:#x}", region.segment);
        }
        let config = mm::map_phys(
            base,
            BUS_BYTES,
            MapFlags {
                write: false,
                ..MapFlags::MMIO
            },
        )
        .inspect_err(|error| {
            crate::println!(
                "PCI: ECAM mapping rejected for segment {:04x} bus {:02x}: {:?}",
                region.segment,
                bus,
                error
            );
        })
        .ok()?;
        // map_phys permits a read-only request to reuse a writable mapping.
        // ECAM imposes the stronger rule for every page, including aliases
        // inside the physical direct map.
        for offset in (0..BUS_BYTES).step_by(PAGE_SIZE as usize) {
            if crate::arch::paging::mapping(base + offset + mm::hhdm_offset())
                .is_none_or(|(_, flags)| flags.write)
            {
                crate::println!(
                    "PCI: ECAM mapping is missing or writable for segment {:04x} bus {:02x}",
                    region.segment,
                    bus
                );
                return None;
            }
        }
        if trace {
            crate::println!("PCI trace: segment={:04x} bus={bus:02x} mapped", region.segment);
        }
        Some(move |device: u8, function: u8, reg: usize| {
            if trace && reg == 0 {
                crate::println!("PCI trace: ECAM read {:04x}:{bus:02x}:{device:02x}.{function}", region.segment);
            }
            let offset = usize::from(device) * (1 << 15) + usize::from(function) * (1 << 12);
            // SAFETY: the ECAM bus is mapped read-only and uncached. The
            // scanner supplies aligned offsets within the selected function.
            u32::from_le(unsafe { config.add(offset + reg).cast::<u32>().read_volatile() })
        })
    }, |bus, device, function, numbers| {
        let [primary, secondary, subordinate, _] = numbers.to_le_bytes();
        crate::println!(
            "PCI: bridge {:04x}:{bus:02x}:{device:02x}.{function} skipped with all behind it: bus numbers {primary:02x} {secondary:02x}-{subordinate:02x}",
            region.segment
        );
    })
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct MsixRange {
    bar: u8,
    start: u64,
    end: u64,
}

impl MsixRange {
    fn decode(value: u32, length: u64, bar_count: u8) -> Result<Self, ()> {
        let bar = (value & 7) as u8;
        if bar >= bar_count {
            return Err(());
        }
        let start = u64::from(value & !7);
        Ok(Self {
            bar,
            start,
            end: start + length,
        })
    }
}

/// Find one capability in the conventional PCI list. Validate the
/// whole chain, including links after the requested entry.
/// One copy of this walk for all callers (`dyn`, not a copy each): it is called from some twenty
/// places, none of them often, and the copies were a good part of this module's size.
#[inline(never)]
fn conventional_capability(
    read: &mut dyn FnMut(usize) -> u32,
    header: u8,
    id: u8,
) -> Result<Option<usize>, ()> {
    let mut found = None;
    walk_capabilities(read, header, &mut |offset, capability| {
        if capability == id && found.replace(offset).is_some() { return Err(()); }
        Ok(())
    })?;
    Ok(found)
}

#[inline(never)]
fn walk_capabilities(
    read: &mut dyn FnMut(usize) -> u32,
    header: u8,
    visit: &mut dyn FnMut(usize, u8) -> Result<(), ()>,
) -> Result<(), ()> {
    let command_status = read(4);
    if command_status == u32::MAX {
        return Err(());
    }
    if command_status & (1 << 20) == 0 {
        return Ok(());
    }
    if header & 0x7f > 1 {
        return Err(());
    }
    // The low two bits of each conventional capability pointer are reserved.
    let mut offset = (read(0x34) & 0xfc) as usize;
    if offset == 0 {
        return Err(());
    }
    let mut visited = 0u64;
    while offset != 0 {
        if !(0x40..=0xfc).contains(&offset) {
            return Err(());
        }
        let bit = 1u64 << (offset / 4);
        if visited & bit != 0 {
            return Err(());
        }
        visited |= bit;
        let capability = read(offset);
        if capability == u32::MAX {
            return Err(());
        }
        visit(offset, capability as u8)?;
        offset = ((capability >> 8) & 0xfc) as usize;
    }
    Ok(())
}

fn msix_ranges(
    mut read: impl FnMut(usize) -> u32,
    header: u8,
) -> Result<Option<[MsixRange; 2]>, ()> {
    let Some(offset) = conventional_capability(&mut read, header, 0x11)? else {
        return Ok(None);
    };
    if offset > 0xf4 {
        return Err(());
    }
    let bar_count = if header & 0x7f == 0 { 6 } else { 2 };
    let vectors = u64::from((read(offset) >> 16) & 0x7ff) + 1;
    Ok(Some([
        MsixRange::decode(read(offset + 4), vectors * 16, bar_count)?,
        MsixRange::decode(read(offset + 8), vectors.div_ceil(64) * 8, bar_count)?,
    ]))
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum DrainError {
    ConfigUnavailable,
    Timeout,
}

const PCIE_DRAIN_WAIT_MS: [u64; 3] = [100, 200, 400];
// Device Status occupies the high halfword of Device Control/Status.
const PCIE_TRANSACTIONS_PENDING: u32 = 1 << (16 + 5);

fn pcie_device_control(mut read: impl FnMut(usize) -> u32) -> Result<Option<usize>, DrainError> {
    let header = (read(0x0c) >> 16) as u8;
    let Some(cap) = conventional_capability(&mut read, header, 0x10)
        .map_err(|()| DrainError::ConfigUnavailable)?
    else {
        return Ok(None);
    };
    if cap > 0xf4 || (read(cap) >> 16) & 0xf == 0 {
        return Err(DrainError::ConfigUnavailable);
    }
    Ok(Some(cap + 8))
}

fn transactions_pending(status: u32) -> Result<bool, DrainError> {
    if status == u32::MAX {
        return Err(DrainError::ConfigUnavailable);
    }
    Ok(status & PCIE_TRANSACTIONS_PENDING != 0)
}

fn wait_for_drain(
    mut read_status: impl FnMut() -> u32,
    mut sleep: impl FnMut(u64),
) -> Result<(), DrainError> {
    for delay in PCIE_DRAIN_WAIT_MS {
        sleep(delay);
        if !transactions_pending(read_status())? {
            return Ok(());
        }
    }
    Err(DrainError::Timeout)
}

#[derive(Clone, Copy, Default, Debug, PartialEq, Eq)]
struct Bridges {
    seen: u64,
    /// Without bus numbers: the firmware did not set them up.
    unset: u64,
    /// With bus numbers that cannot be right.
    refused: u64,
}

fn scan_with<R: FnMut(u8, u8, usize) -> u32>(
    region: Region,
    found: &mut Vec<Function>,
    mut open: impl FnMut(u8) -> Option<R>,
    // Told of the first refused bridges: bus, device, function and the register with its bus
    // numbers. A parameter, so that the self-test prints nothing inside its JSON.
    mut refused: impl FnMut(u8, u8, u8, u32),
) -> Result<Bridges, &'static str> {
    let mut bridges = Bridges::default();
    let mut pending = [0; 256];
    let mut seen = [false; 256];
    let mut count = 1;
    pending[0] = region.first_bus;
    seen[region.first_bus as usize] = true;
    let mut index = 0;
    while index < count {
        let bus = pending[index];
        index += 1;
        let mut read = open(bus).ok_or("a bus could not be mapped")?;
        for device in 0..32u8 {
            let mut last_function = 0;
            for function in 0..8u8 {
                if function > last_function {
                    break;
                }
                let id = read(device, function, 0);
                if id as u16 == u16::MAX {
                    continue;
                }
                let header = (read(device, function, 0x0c) >> 16) as u8;
                if function == 0 && header & 0x80 != 0 {
                    last_function = 7;
                }
                let class = read(device, function, 8) >> 8;
                if found.len() == MAX_FUNCTIONS {
                    return Err("over 1024 functions");
                }
                found.try_reserve(1).map_err(|_| "out of memory")?;
                found.push(Function {
                    segment: region.segment,
                    bus,
                    device,
                    function,
                    vendor: id as u16,
                    product: (id >> 16) as u16,
                    class,
                    config: region.bus_base(bus)
                        + (u64::from(device) << 15)
                        + (u64::from(function) << 12),
                    root_bus: region.first_bus,
                    msix: msix_ranges(|reg| read(device, function, reg), header),
                    msix_pages: None,
                    bars: [None; 6],
                    rom: None,
                    inventory_complete: false,
                    logged_no_pcie: false,
                    inventory_error: None,
                    quarantine: None,
                    assigned: false,
                    returning_usb_ports: false,
                    note: None,
                    guest: None,
                    package: None,
                    root: None,
                    owner: 0,
                });
                if header & 0x7f == 1 && class >> 8 == PCI_BRIDGE {
                    let numbers = read(device, function, 0x18);
                    let secondary = (numbers >> 8) as u8;
                    let subordinate = (numbers >> 16) as u8;
                    bridges.seen += 1;
                    if numbers as u8 == bus
                        && secondary > bus
                        && secondary <= subordinate
                        && subordinate <= region.last_bus
                        && !seen[secondary as usize]
                    {
                        seen[secondary as usize] = true;
                        pending[count] = secondary;
                        count += 1;
                    } else if secondary == 0 {
                        bridges.unset += 1;
                    } else {
                        bridges.refused += 1;
                        // Firmware decides how many: the first few, and all of them in the total.
                        if bridges.refused <= 4 {
                            refused(bus, device, function, numbers);
                        }
                    }
                }
            }
        }
    }
    Ok(bridges)
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct MemoryBar {
    base: u64,
    size: u64,
    prefetchable: bool,
}

impl MemoryBar {
    /// Translate a nonempty interval wholly contained in this BAR.
    fn interval(self, offset: u64, length: u64) -> Option<core::ops::Range<u64>> {
        let end = offset.checked_add(length)?;
        if length == 0 || end > self.size {
            return None;
        }
        Some(self.base.checked_add(offset)?..self.base.checked_add(end)?)
    }

    /// Reject the whole BAR if any part aliases configuration space.
    fn mmio_interval(self, offset: u64, length: u64) -> Result<core::ops::Range<u64>, crate::cap::CapError> {
        use crate::cap::CapError;
        let interval = self.interval(offset, length).ok_or(CapError::InvalidArgument)?;
        let end = self.base.checked_add(self.size).ok_or(CapError::Denied)?;
        if ecam_overlaps(self.base, end) {
            return Err(CapError::Denied);
        }
        Ok(interval)
    }
}

/// Check a controller register against its BAR (`slot`) and any MSI-X
/// structures that share that BAR. The kernel can access ordinary registers
/// on a shared page, but must never read or write the table or PBA through
/// this path.
fn xhci_register(
    bar: MemoryBar,
    slot: u8,
    msix: Result<Option<[MsixRange; 2]>, ()>,
    offset: u64,
) -> Option<u64> {
    if offset % 4 != 0 {
        return None;
    }
    let register = bar.interval(offset, 4)?;
    for range in msix.ok()?.into_iter().flatten().filter(|range| range.bar == slot) {
        let protected = bar.interval(range.start, range.end.checked_sub(range.start)?)?;
        if register.start < protected.end && protected.start < register.end {
            return None;
        }
    }
    Some(register.start)
}

fn memory_bar(low: u32, high: Option<u32>, mask: u64) -> Option<MemoryBar> {
    let width = if high.is_some() { u64::MAX } else { u64::from(u32::MAX) };
    let mask = mask & !15;
    let size = (width ^ mask).checked_add(1)?;
    let base = (u64::from(high.unwrap_or(0)) << 32) | u64::from(low & !15);
    if mask == 0 || !size.is_power_of_two() || base == 0 || base & (size - 1) != 0 {
        return None;
    }
    base.checked_add(size)?;
    Some(MemoryBar { base, size, prefetchable: low & 8 != 0 })
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum ProbeError {
    Unavailable,
    DecodeReadback { requested: u16, actual: u16 },
    UnsupportedBar { slot: usize, value: u32 },
    InvalidBarSize { slot: usize, base: u64, mask: u64 },
    InvalidRom { original: u32, mask: u32 },
    UnsizedHeader(u8),
    BridgeRequiresContinuousDecode,
    AliasUnavailable,
    RestoreCommand,
    RestoreBar(usize),
    RestoreRom,
}

fn restore_command(
    command: &mut impl FnMut(Option<u16>) -> u16,
    original: u16,
) -> Result<(), ProbeError> {
    if command(Some(original)) == original {
        return Ok(());
    }
    command(Some(original & !COMMAND_DECODE));
    Err(ProbeError::RestoreCommand)
}

#[derive(Debug, PartialEq, Eq)]
struct BarInventory {
    bars: [Option<MemoryBar>; 6],
    rom: Option<MemoryBar>,
}

fn probe_bars(
    boot: bool,
    slots: usize,
    mut command: impl FnMut(Option<u16>) -> u16,
    mut bar: impl FnMut(usize, Option<u32>) -> u32,
) -> Result<BarInventory, ProbeError> {
    let original = command(None);
    if !boot && original & COMMAND_MASTER != 0 {
        return Err(ProbeError::Unavailable);
    }
    let disabled = original & !COMMAND_DECODE;
    let actual = command(Some(disabled));
    // Only memory BARs and the ROM are sized. A fixed I/O-enable bit
    // can remain set, provided it was already set and memory decode is off.
    if actual != disabled && actual != (disabled | (original & 1)) {
        restore_command(&mut command, original)?;
        return Err(ProbeError::DecodeReadback { requested: disabled, actual });
    }
    let mut bars = [None; 6];
    let mut slot = 0;
    while slot < slots {
        let low = bar(slot, None);
        if low & 1 != 0 {
            slot += 1;
            continue;
        }
        let wide = low & 6 == 4;
        if matches!(low & 6, 2 | 6) || (wide && slot + 1 == slots) {
            restore_command(&mut command, original)?;
            return Err(ProbeError::UnsupportedBar { slot, value: low });
        }
        let high = wide.then(|| bar(slot + 1, None));
        bar(slot, Some(u32::MAX));
        if wide {
            bar(slot + 1, Some(u32::MAX));
        }
        let mask_low = bar(slot, None);
        let mask_high = if wide { bar(slot + 1, None) } else { 0 };
        let high_restored = high.is_none_or(|value| bar(slot + 1, Some(value)) == value);
        let restored = bar(slot, Some(low)) == low && high_restored;
        if !restored {
            // Keep decoding off if the original address cannot be restored.
            return Err(ProbeError::RestoreBar(slot));
        }
        let mask = (u64::from(mask_high) << 32) | u64::from(mask_low & !15);
        let base = (u64::from(high.unwrap_or(0)) << 32) | u64::from(low & !15);
        bars[slot] = memory_bar(low, high, mask);
        if base != 0 && bars[slot].is_none() {
            restore_command(&mut command, original)?;
            return Err(ProbeError::InvalidBarSize { slot, base, mask });
        }
        slot += if wide { 2 } else { 1 };
    }
    // The logical slot after the six standard BAR dwords accesses the
    // expansion ROM register. Its enable bit remains clear while sizing.
    let mut rom = None;
    if boot {
        const ROM_MASK: u32 = !0x7ff;
        let old = bar(6, None);
        if old & 1 != 0 {
            bar(6, Some(ROM_MASK));
            let mask = bar(6, None) & ROM_MASK;
            if bar(6, Some(old)) != old {
                return Err(ProbeError::RestoreRom);
            }
            rom = memory_bar(old & ROM_MASK, None, u64::from(mask));
            if rom.is_none() {
                restore_command(&mut command, original)?;
                return Err(ProbeError::InvalidRom { original: old, mask });
            }
        }
    }
    restore_command(&mut command, original)?;
    Ok(BarInventory { bars, rom })
}

fn exclusion_pages(range: MsixRange, bars: &[Option<MemoryBar>; 6]) -> Option<(u64, u64)> {
    let bar = bars.get(usize::from(range.bar)).copied().flatten()?;
    let interval = bar.interval(range.start, range.end.checked_sub(range.start)?)?;
    let start = interval.start & !(PAGE_SIZE - 1);
    let end = interval.end.checked_next_multiple_of(PAGE_SIZE)?;
    Some((start, end))
}

#[derive(Clone, Copy)]
enum AliasAccess {
    Immediate,
    Wait(u64),
}

impl AliasAccess {
    /// While a function is made ready for its driver. The driver of another one can be starting
    /// meanwhile, and nobody tries again after `Busy`: the disk would be missing (DOS-260).
    const START: Self = Self::Wait(RETIRE_ALIAS_TIMEOUT_NS);

    fn deadline(self, now: impl FnOnce() -> u64) -> Option<u64> {
        match self {
            Self::Immediate => None,
            Self::Wait(timeout) => Some(now().saturating_add(timeout)),
        }
    }
}

#[cfg(feature = "selftest")]
static ALIAS_CONTENDED: core::sync::atomic::AtomicBool =
    core::sync::atomic::AtomicBool::new(false);

fn probe_slot(access: AliasAccess) -> Result<crate::sync::Guard<'static, ()>, ClaimError> {
    // A controller may sleep between MMIO accesses. Only time spent
    // acquiring the alias for this access counts against its lock budget.
    let deadline = access.deadline(super::monotonic_ns);
    loop {
        if let Some(probe) = PROBE_SLOT.try_lock() {
            return Ok(probe);
        }
        let Some(deadline) = deadline else { return Err(ClaimError::Busy) };
        if super::monotonic_ns() >= deadline {
            return Err(ClaimError::Busy);
        }
        #[cfg(feature = "selftest")]
        ALIAS_CONTENDED.store(true, core::sync::atomic::Ordering::Release);
        // Retirement can run in a fault handler with interrupts disabled.
        super::smp_poll();
        core::hint::spin_loop();
    }
}

fn with_pci_alias<T>(
    phys: u64, access: AliasAccess, operation: impl FnOnce() -> T,
) -> Result<T, ClaimError> {
    let probe = open_pci_alias(phys, access)?;
    let result = operation();
    close_pci_alias(phys, probe);
    Ok(result)
}

/// The part of [`with_pci_alias`] before the operation, once in the kernel and not once per caller.
#[inline(never)]
fn open_pci_alias(phys: u64, access: AliasAccess) -> Result<crate::sync::Guard<'static, ()>, ClaimError> {
    let probe = probe_slot(access)?;
    // A configuration page in memory is also read through the kernel's mapping of all memory.
    let flags = if is_fixed(phys) { MapFlags::RW } else { MapFlags::MMIO };
    crate::arch::paging::map(PROBE_VA, phys, PAGE_SIZE, flags)
        .map_err(|error| {
            crate::println!("PCI: temporary PCI mapping failed: {:?}", error);
            ClaimError::ProbeMapping
        })?;
    Ok(probe)
}

/// The part after it. Keeps ownership through TLB invalidation, including the interval after the
/// leaf is gone but before every CPU has dropped it.
#[inline(never)]
fn close_pci_alias(phys: u64, probe: crate::sync::Guard<'static, ()>) {
    assert_eq!(crate::arch::paging::unmap(PROBE_VA), Some(phys));
    drop(probe);
}

fn probe_command(write: Option<u16>) -> u16 {
    probe_config_halfword(4, write)
}

fn probe_config_halfword(offset: usize, write: Option<u16>) -> u16 {
    debug_assert!(offset.is_multiple_of(2) && offset < PAGE_SIZE as usize);
    let register = core::ptr::without_provenance_mut::<u16>(PROBE_VA as usize + offset);
    // SAFETY: callers hold the alias for this function. Access is confined
    // to the chosen control halfword, leaving adjacent status bits untouched.
    unsafe {
        if let Some(value) = write {
            register.write_volatile(value.to_le());
        }
        u16::from_le(register.read_volatile())
    }
}

#[cfg(target_arch = "x86_64")]
fn probe_config_byte(offset: usize, value: u8) {
    debug_assert!(offset < PAGE_SIZE as usize);
    let register = core::ptr::without_provenance_mut::<u8>(PROBE_VA as usize + offset);
    // SAFETY: as in `probe_config_dword`.
    unsafe { register.write_volatile(value) };
}

fn probe_config_dword(offset: usize, value: u32) {
    debug_assert!(offset.is_multiple_of(4) && offset < PAGE_SIZE as usize);
    let register = core::ptr::without_provenance_mut::<u32>(PROBE_VA as usize + offset);
    // SAFETY: the caller holds the temporary writable alias for this function.
    unsafe { register.write_volatile(value.to_le()) };
}

const MSI_ENABLE: u16 = 1;
const MSI_MULTIPLE_ENABLE: u16 = 7 << 4;
const MSI_ADDRESS_64: u16 = 1 << 7;
const MSI_PER_VECTOR_MASK: u16 = 1 << 8;
const MSI_EXTENDED_DATA_ENABLE: u16 = 1 << 10;
const MSIX_ENABLE: u32 = 1 << 31;
/// MSI-X Message Control, as the halfword at capability offset 2.
const MSIX_CONTROL_ENABLE: u16 = 1 << 15;
const MSIX_FUNCTION_MASK: u16 = 1 << 14;
/// MSI-X table entry: address low, address high, data, vector control.
const MSIX_ENTRY_SIZE: u64 = 16;
const MSIX_VECTOR_MASKED: u32 = 1;

/// The two halves of a message address, as the capability holds them.
fn halves(address: u64) -> (u32, u32) {
    (address as u32, (address >> 32) as u32)
}

fn disable_intx(mut access: impl FnMut(Option<u16>) -> u16) -> bool {
    let command = access(None);
    if command == u16::MAX {
        return false;
    }
    let expected = command | COMMAND_INTX_DISABLE;
    command == expected || access(Some(expected)) == expected
}

/// Set the MSI-X Function Mask and clear MSI-X Enable through the config
/// alias; true when the readback confirms both.
fn msix_off(control: usize) -> bool {
    let value = probe_config_halfword(control, None);
    if value == u16::MAX {
        return false;
    }
    let off = (value | MSIX_FUNCTION_MASK) & !MSIX_CONTROL_ENABLE;
    let readback = probe_config_halfword(control, Some(off));
    readback != u16::MAX && readback & (MSIX_FUNCTION_MASK | MSIX_CONTROL_ENABLE) == MSIX_FUNCTION_MASK
}

/// One MSI-X table entry in the alias page.
struct MsixEntry(usize);

impl MsixEntry {
    fn read(&self, dword: usize) -> u32 {
        // SAFETY: `msix_entries` maps the page holding this whole entry at
        // the alias for the duration of the callback; dword < 4.
        unsafe { u32::from_le(core::ptr::without_provenance::<u32>(self.0 + 4 * dword).read_volatile()) }
    }

    fn write(&self, dword: usize, value: u32) {
        // SAFETY: as in `read`.
        unsafe { core::ptr::without_provenance_mut::<u32>(self.0 + 4 * dword).write_volatile(value.to_le()) }
    }
}

/// Visit MSI-X table entries `entries` of the table at physical `table`
/// (16-byte aligned, so no entry crosses a page), one alias per page.
/// Stops at the first entry whose callback returns false.
fn msix_entries(
    table: u64, entries: core::ops::Range<u16>, access: AliasAccess,
    mut visit: impl FnMut(u16, &MsixEntry) -> bool,
) -> Result<bool, ClaimError> {
    debug_assert!(table.is_multiple_of(MSIX_ENTRY_SIZE));
    let mut index = entries.start;
    while index < entries.end {
        let page = (table + MSIX_ENTRY_SIZE * u64::from(index)) & !(PAGE_SIZE - 1);
        let ok = with_pci_alias(page, access, || {
            while index < entries.end {
                let address = table + MSIX_ENTRY_SIZE * u64::from(index);
                if address & !(PAGE_SIZE - 1) != page {
                    break;
                }
                if !visit(index, &MsixEntry((PROBE_VA + (address - page)) as usize)) {
                    return false;
                }
                index += 1;
            }
            true
        })?;
        if !ok {
            return Ok(false);
        }
    }
    Ok(true)
}

fn read_ecam(config: u64, offset: u64) -> u32 {
    let address = config + mm::hhdm_offset() + offset;
    // SAFETY: callers use aligned dwords within a validated ECAM function.
    unsafe { u32::from_le(core::ptr::without_provenance::<u32>(address as usize).read_volatile()) }
}

fn bar_layout(header: u8) -> Option<(usize, usize)> {
    match header & 0x7f {
        0 => Some((6, 0x30)),
        1 => Some((2, 0x38)),
        _ => None,
    }
}

fn probe_layout(class: u32, header: u8) -> Option<(usize, usize)> {
    // Chipset and LPC functions can service firmware accesses during SMI.
    // Leave their Command and BAR registers untouched.
    if matches!(class >> 8, HOST_BRIDGE | ISA_BRIDGE) {
        return None;
    }
    bar_layout(header)
}

/// This check covers conventional PCI BARs and the ROM only. Platform
/// reservations and PCI bridge forwarding are checked independently.
fn no_programmed_bars(header: u8, mut read: impl FnMut(usize) -> u32) -> bool {
    let Some((slots, rom)) = bar_layout(header) else { return false };
    let mut slot = 0;
    while slot < slots {
        let low = read(0x10 + 4 * slot);
        slot += 1;
        if low & 1 != 0 {
            if low != 1 { return false; }
            continue;
        }
        if low & !15 != 0 { return false; }
        match low & 6 {
            0 => {}
            4 if slot < slots => {
                if read(0x10 + 4 * slot) != 0 { return false; }
                slot += 1;
            }
            _ => return false,
        }
    }
    read(rom) & 1 == 0
}

#[derive(Debug, PartialEq, Eq)]
enum BootBarPlan {
    Empty,
    Size { slots: usize, rom_offset: usize },
    ReadOnly(ProbeError),
}

fn boot_bar_plan(class: u32, header: u8, read: impl FnMut(usize) -> u32) -> BootBarPlan {
    if no_programmed_bars(header, read) {
        BootBarPlan::Empty
    } else if let Some((slots, rom_offset)) = probe_layout(class, header) {
        BootBarPlan::Size { slots, rom_offset }
    } else if matches!(class >> 8, HOST_BRIDGE | ISA_BRIDGE) {
        BootBarPlan::ReadOnly(ProbeError::BridgeRequiresContinuousDecode)
    } else {
        BootBarPlan::ReadOnly(ProbeError::UnsizedHeader(header))
    }
}

fn probe_boot_resources(function: &mut Function) -> Result<(), ClaimError> {
    let header = (read_ecam(function.config, 0x0c) >> 16) as u8;
    let (slots, rom_offset) = match boot_bar_plan(function.class, header, |offset| {
        read_ecam(function.config, offset as u64)
    }) {
        BootBarPlan::Empty => {
            function.inventory_complete = true;
            return Ok(());
        }
        BootBarPlan::ReadOnly(error) => {
            function.inventory_error = Some(error);
            return Ok(());
        }
        BootBarPlan::Size { slots, rom_offset } => (slots, rom_offset),
    };
    let bar = |slot, write| {
        let offset = if slot == 6 { rom_offset } else { 0x10 + 4 * slot };
        let register = core::ptr::without_provenance_mut::<u32>(PROBE_VA as usize + offset);
        // SAFETY: probe_bars only accesses BAR dwords for this header layout.
        unsafe {
            if let Some(value) = write {
                register.write_volatile(u32::to_le(value));
            }
            u32::from_le(register.read_volatile())
        }
    };
    let result = with_pci_alias(function.config, AliasAccess::Immediate, || {
        // The framebuffer may sit downstream of a PCI bridge. Prevent
        // drawing during either a display function or a bridge probe.
        let console = (function.class >> 16 == 3 || slots == 2)
            .then(|| crate::console::CONSOLE.lock());
        let result = probe_bars(true, slots, probe_command, bar);
        if console.is_some() && matches!(result, Err(ProbeError::RestoreCommand | ProbeError::RestoreBar(_) | ProbeError::RestoreRom)) {
            crate::console::pause();
        }
        result
    }).inspect_err(|_| {
        function.inventory_error = Some(ProbeError::AliasUnavailable);
    })?;
    match result {
        Ok(BarInventory { bars, rom }) => {
            function.inventory_complete = true;
            function.bars = bars;
            function.rom = rom;
            function.msix_pages = function.msix.ok().flatten().and_then(|[table, pba]| {
                Some([exclusion_pages(table, &bars)?, exclusion_pages(pba, &bars)?])
            });
        }
        Err(error) => {
            function.inventory_error = Some(error);
            if !matches!(error, ProbeError::RestoreCommand | ProbeError::RestoreBar(_) | ProbeError::RestoreRom) {
                return Ok(());
            }
            function.quarantine = Some(Quarantine::BarRestore);
            crate::println!(
                "PCI: {:04x}:{:02x}:{:02x}.{} unusable after BAR probe: {:?}",
                function.segment, function.bus, function.device, function.function, error
            );
        }
    }
    Ok(())
}

fn platform_mmio(base: u64, end: u64) -> bool {
    platform_mmio_denial(base, end).is_none()
}

fn platform_mmio_denial(base: u64, end: u64) -> Option<&'static str> {
    if base < 0x10_0000 || base % PAGE_SIZE != 0 || end % PAGE_SIZE != 0
        || mm::hhdm_offset().checked_add(end)
            .is_none_or(|address| address > mm::slot_base(mm::SLOT_HEAP))
    {
        Some("outside the platform MMIO window")
    } else if ecam_overlaps(base, end) {
        Some("overlaps PCI ECAM")
    } else if super::platform_registers(base, end) {
        Some("overlaps a platform interrupt controller, timer or IOMMU")
    } else if crate::limine::memmap().iter().any(|entry| {
        entry.kind != crate::limine::MEMMAP_RESERVED
            && entry.length != 0
            && entry.base < end
            && base < entry.base.saturating_add(entry.length)
    }) {
        Some("overlaps firmware-owned memory")
    } else if reserved_conflict(base, end, crate::limine::memmap()).is_some() {
        Some("overlaps a firmware-reserved range")
    } else {
        None
    }
}

/// DOS-160: the smallest reserved memory map entry that is read as an address
/// window rather than as a reservation of everything inside it. Firmware often
/// reports a whole PCI host bridge window or ECAM as EfiMemoryMappedIO, and
/// bootloaders turn that into a reserved entry. Linux 6.2 (commit 07eab0901ede,
/// "efi/x86: Remove EfiMemoryMappedIO from E820 map") drops such entries from
/// 256 KiB up and keeps smaller ones, which mark real non-window space on some
/// machines (the ThinkPad X1 Carbon fails suspend if PCI uses it).
const RESERVED_WINDOW_MIN: u64 = 256 * 1024;

/// The reserved memory map entry that `start..end` (a BAR or part of one) may
/// not use, if any (DOS-160). An entry smaller than `RESERVED_WINDOW_MIN`
/// reserves what it covers, so any overlap counts. A larger entry counts as a
/// window only when it holds the whole range: a BAR that crosses its edge,
/// or that covers it, conflicts with what the firmware reserved.
///
/// Known gap: the boot loader may merge a small reservation with an adjacent
/// large one, and ACPI PNP0C02 motherboard resources (`_CRS`) need AML, which
/// the kernel does not run. Both are DOS-220 (#540), follow-up work in `acpi-server`.
fn reserved_conflict(
    start: u64, end: u64, memmap: &[crate::limine::MemmapEntry],
) -> Option<&crate::limine::MemmapEntry> {
    memmap.iter().find(|entry| {
        let stop = entry.base.saturating_add(entry.length);
        entry.kind == crate::limine::MEMMAP_RESERVED
            && entry.length != 0
            && entry.base < end
            && start < stop
            && !(entry.length >= RESERVED_WINDOW_MIN && entry.base <= start && end <= stop)
    })
}

/// Name, at boot, each driver-class BAR that overlaps a firmware-reserved
/// range (DOS-160): a driver is denied that BAR, and the log says why.
fn log_reserved_bars(found: &[Function]) {
    for f in found.iter().filter(|f| driver_class(f).is_some()) {
        for (slot, bar) in f.bars.iter().enumerate() {
            let Some(span) = bar.and_then(register_span) else { continue };
            if let Some(entry) = reserved_conflict(span.start, span.end, crate::limine::memmap()) {
                crate::println!(
                    "PCI: {:04x}:{:02x}:{:02x}.{} {} {:#x}..{:#x} overlaps firmware-reserved {:#x}..{:#x}: no driver gets it",
                    f.segment, f.bus, f.device, f.function, BAR_NAMES[slot], span.start, span.end,
                    entry.base, entry.base.saturating_add(entry.length)
                );
            }
        }
    }
}

fn bridge_memory_window(
    word: u32, upper_base: u32, upper_limit: u32, prefetchable: bool,
) -> Option<core::ops::Range<u64>> {
    let base_kind = word & 0xf;
    let limit_kind = (word >> 16) & 0xf;
    if base_kind != limit_kind || base_kind > u32::from(prefetchable) {
        return None;
    }
    let mut base = u64::from(word & 0xfff0) << 16;
    let mut limit = u64::from(word & 0xfff0_0000);
    if base_kind == 1 {
        base |= u64::from(upper_base) << 32;
        limit |= u64::from(upper_limit) << 32;
    }
    (base <= limit).then_some(base..limit.checked_add(0x10_0000)?)
}

fn bridge_forwards(
    mut read: impl FnMut(u64) -> u32, bar: MemoryBar, start: u64, end: u64,
) -> bool {
    if read(4) & 2 == 0 {
        return false;
    }
    let covers = |window: Option<core::ops::Range<u64>>| {
        window.is_some_and(|window| window.start <= start && end <= window.end)
    };
    covers(bridge_memory_window(read(0x20), 0, 0, false))
        || (bar.prefetchable
            && covers(bridge_memory_window(read(0x24), read(0x28), read(0x2c), true)))
}

fn bridge_path_contains(functions: &[Function], endpoint: &Function, bar: MemoryBar) -> bool {
    let Some(end) = bar.base.checked_add(bar.size) else { return false };
    let mut bus = endpoint.bus;
    while bus != endpoint.root_bus {
        let mut parents = functions.iter().filter(|bridge| {
            if bridge.segment != endpoint.segment || bridge.root_bus != endpoint.root_bus
                || bridge.bus >= bus || bridge.class >> 8 != PCI_BRIDGE
                || (read_ecam(bridge.config, 0x0c) >> 16) & 0x7f != 1
            {
                return false;
            }
            let numbers = read_ecam(bridge.config, 0x18);
            numbers as u8 == bridge.bus && (numbers >> 8) as u8 == bus
                && (numbers >> 16) as u8 >= endpoint.bus
        });
        let Some(parent) = parents.next() else { return false };
        if parents.next().is_some()
            || !bridge_forwards(|reg| read_ecam(parent.config, reg), bar, bar.base, end)
        {
            return false;
        }
        bus = parent.bus;
    }
    true
}

#[derive(Clone, Copy)]
enum XhciWrite {
    ReadBack,
    NoReadBack,
}

fn xhci_registers(
    function: &Function,
    alias_access: AliasAccess,
    write_mode: XhciWrite,
    operation: impl FnOnce(
        u64, &mut dyn FnMut(u64, Option<u32>) -> Option<u32>,
    ) -> Result<(), super::pci_xhci::Error>,
) -> Result<(), ClaimError> {
    bar_registers(function, 0, alias_access, write_mode, operation)
}

/// 32-bit register access to a validated controller BAR (`slot`), through
/// a temporary alias per access.
fn bar_registers<E: core::fmt::Debug>(
    function: &Function,
    slot: usize,
    alias_access: AliasAccess,
    write_mode: XhciWrite,
    operation: impl FnOnce(u64, &mut dyn FnMut(u64, Option<u32>) -> Option<u32>) -> Result<(), E>,
) -> Result<(), ClaimError> {
    let bar = function.bars[slot].ok_or(ClaimError::Handoff)?;
    let span = register_span(bar).ok_or(ClaimError::Handoff)?;
    let denial = platform_mmio_denial(span.start, span.end).or_else(|| {
        (!bridge_path_contains(&FUNCTIONS.lock(), function, bar)).then_some("outside an upstream bridge window")
    });
    if let Some(reason) = denial {
        crate::println!(
            "PCI: {:04x}:{:02x}:{:02x}.{} BAR{} {:#x}..{:#x} refused for kernel register access: {}",
            function.segment, function.bus, function.device, function.function, slot, span.start, span.end, reason
        );
        return Err(ClaimError::Handoff);
    }

    // Each register access owns a temporary alias through its shootdown.
    // Firmware and controller waits therefore run without a mapping or lock.
    let mut mapping_error = None;
    let mut access = |offset: u64, write: Option<u32>| {
        let register = xhci_register(bar, slot as u8, function.msix, offset)?;
        let page = register & !(PAGE_SIZE - 1);
        if crate::arch::paging::mapping(page + mm::hhdm_offset()).is_some() {
            return None;
        }
        let result = with_pci_alias(page, alias_access, || {
            let register = core::ptr::without_provenance_mut::<u32>(
                (PROBE_VA + (register - page)) as usize,
            );
            // SAFETY: the aligned dword lies inside the one mapped page and
            // the validated controller aperture. The device lease is exclusive.
            unsafe {
                if let Some(value) = write {
                    register.write_volatile(value.to_le());
                    if matches!(write_mode, XhciWrite::NoReadBack) {
                        return Some(value);
                    }
                }
                let value = u32::from_le(register.read_volatile());
                (value != u32::MAX).then_some(value)
            }
        });
        match result {
            Ok(value) => value,
            Err(error) => {
                mapping_error = Some(error);
                None
            }
        }
    };
    let result = operation(bar.size, &mut access);
    if let Some(error) = mapping_error {
        return Err(error);
    }
    if let Err(error) = result {
        crate::println!(
            "PCI: {:04x}:{:02x}:{:02x}.{} controller register operation failed: {:?}",
            function.segment, function.bus, function.device, function.function, error
        );
        return Err(ClaimError::Handoff);
    }
    Ok(())
}

const ENABLE_NO_SNOOP: u16 = 1 << 11;

fn no_snoop_disabled(control: u16) -> bool {
    control != u16::MAX && control & ENABLE_NO_SNOOP == 0
}

fn clear_no_snoop(mut access: impl FnMut(Option<u16>) -> u16) -> bool {
    let control = access(None);
    if control == u16::MAX {
        return false;
    }
    no_snoop_disabled(if control & ENABLE_NO_SNOOP != 0 {
        access(Some(control & !ENABLE_NO_SNOOP))
    } else {
        control
    })
}

#[derive(Debug, PartialEq, Eq)]
enum BusMasterError {
    Preconditions,
    Readback,
}

fn arm_bus_master(
    command: u16, control: Option<u16>, has_backing: bool, write: impl FnOnce(u16) -> u16,
) -> Result<(), BusMasterError> {
    if command == u16::MAX || command & COMMAND_MEMORY == 0
        || !has_backing || control.is_some_and(|control| !no_snoop_disabled(control))
    {
        return Err(BusMasterError::Preconditions);
    }
    if command & COMMAND_MASTER == 0 {
        let readback = write(command | COMMAND_MASTER);
        if readback == u16::MAX || readback & COMMAND_MASTER == 0 {
            return Err(BusMasterError::Readback);
        }
    }
    Ok(())
}

/// Where a function has an extended capability. `Err`: the list goes in a circle.
fn extended_capability(config: u64, id: u16) -> Result<Option<usize>, ()> {
    let mut at = 0x100;
    // Without extended capabilities the first one reads as 0, or as all ones.
    for _ in 0..(PAGE_SIZE as usize - 0x100) / 8 {
        let header = read_ecam(config, at as u64);
        if header == u32::MAX {
            return Ok(None);
        }
        if header as u16 == id {
            return Ok(Some(at));
        }
        at = (header >> 20) as usize & !3;
        if at < 0x100 {
            return Ok(None);
        }
    }
    Err(())
}

/// Turn off address translation in the device (ATS), which would let it name physical addresses. For
/// a caller that holds the alias of the function.
fn ats_off(config: u64) -> bool {
    const ENABLE: u16 = 1 << 15;
    match extended_capability(config, 0x000f) {
        Ok(Some(at)) => {
            let control = probe_config_halfword(at + 6, None);
            control & ENABLE == 0 || probe_config_halfword(at + 6, Some(control & !ENABLE)) & ENABLE == 0
        }
        Ok(None) => true,
        Err(()) => false,
    }
}

/// Access Control Services: what the function can do and what is on.
const ACS: u16 = 0x000d;
/// Requests with the number of a device that is not behind the port are refused (bit 0), and
/// requests (2) and answers (3) that could turn go up.
#[cfg(target_arch = "x86_64")]
const ACS_UP: u16 = 1 | 1 << 2 | 1 << 3;
/// So does what comes from below a port for below the same port.
#[cfg(target_arch = "x86_64")]
const ACS_FORWARD: u16 = 1 << 4;

/// Where the function has its Access Control Services: what it can do, and what is on.
#[cfg(target_arch = "x86_64")]
fn acs_registers(config: u64) -> Option<(usize, usize)> {
    let at = extended_capability(config, ACS).ok()??;
    // Each register of these ports is four bytes long, not two: Intel's 100 series specification update, erratum 23,
    // and datasheets 332691 (section 12.1.49) and 335193 (13.1.49); 7th generation I/O for U and Y, erratum 22.
    // The 6th generation's U and Y have the same numbers. Those are in the first volumes: 332690, 335192, 332995.
    let wide = matches!(
        read_ecam(config, 0),
        0x9d10_8086..=0x9d1b_8086 // U and Y processors.
            | 0xa110_8086..=0xa11f_8086 | 0xa167_8086..=0xa16a_8086 // 100 series.
            | 0xa290_8086..=0xa29f_8086 | 0xa2e7_8086..=0xa2ee_8086 // 200 series and Z370.
    );
    Some((at + 4, at + if wide { 8 } else { 6 }))
}

/// Let ports and chips with several functions send everything up to the IOMMU, those that can.
#[cfg(target_arch = "x86_64")]
pub(super) fn guard() {
    // No lock is held while the registers are written, and nobody changes the list this early.
    let count = FUNCTIONS.lock().len();
    for index in 0..count {
        let config = FUNCTIONS.lock()[index].config;
        if !matches!(pcie_device_control(|reg| read_ecam(config, reg as u64)), Ok(Some(_))) {
            continue;
        }
        let Some((can, on)) = acs_registers(config) else { continue };
        let _ = with_pci_alias(config, AliasAccess::START, || {
            let wanted = probe_config_halfword(can, None) & (ACS_UP | ACS_FORWARD);
            let already = probe_config_halfword(on, None);
            // `places` reads what came of it.
            probe_config_halfword(on, Some(already | wanted))
        });
    }
}

/// Does all that comes through the function go up to the IOMMU, and does a port send up also what is for below itself?
/// `port`: one that leads down, which must be able to. Another function lacks only what it has no use for.
#[cfg(target_arch = "x86_64")]
fn guards(config: u64, port: bool) -> (bool, bool) {
    let Some((can, on)) = acs_registers(config) else { return (false, false) };
    let read = |at: usize| (read_ecam(config, at as u64 & !3) >> (at % 4 * 8)) as u16;
    let (can, on) = (read(can), read(on));
    let all = ACS_UP | ACS_FORWARD;
    if on == u16::MAX {
        (false, false)
    } else if port {
        (on & ACS_UP == ACS_UP, on & all == all)
    } else {
        (can & all & !on == 0, true)
    }
}

fn prepare_coherent_dma(config: u64) -> Result<(), ClaimError> {
    let Some(offset) = pcie_device_control(|reg| read_ecam(config, reg as u64))
        .map_err(|_| ClaimError::Handoff)?
    else {
        // Conventional PCI has no PCIe No Snoop bit.
        return Ok(());
    };
    if no_snoop_disabled(read_ecam(config, offset as u64) as u16) {
        return Ok(());
    }
    let verified = with_pci_alias(config, AliasAccess::START, || {
        clear_no_snoop(|write| probe_config_halfword(offset, write))
    })?;
    if !verified {
        return Err(ClaimError::Handoff);
    }
    Ok(())
}

const EHCI_CLASS: u32 = 0x0c0320;

fn route_shared_xhci_ports(function: &Function, to_xhci: bool, access: AliasAccess) -> Result<(), ClaimError> {
    let config = function.config;
    if !super::pci_xhci::intel_shared_ports(function.vendor, function.product, read_ecam(config, 0x2c))
        || !FUNCTIONS.lock().iter().any(|companion| {
            companion.segment == function.segment && companion.class == EHCI_CLASS
                && companion.vendor == function.vendor
        })
    {
        return Ok(());
    }

    let routed = with_pci_alias(config, access, || {
        super::pci_xhci::route_intel_ports(to_xhci, |offset, value| {
            if let Some(value) = value {
                probe_config_dword(offset as usize, value);
            }
            read_ecam(config, offset)
        })
    })?;
    if !routed {
        crate::println!(
            "PCI warning: {:04x}:{:02x}:{:02x}.{} Intel USB port routing to {} could not be verified",
            function.segment, function.bus, function.device, function.function,
            if to_xhci { "xHCI" } else { "EHCI" }
        );
    }
    Ok(())
}

/// Take a USB controller from the firmware before the IOMMU closes its memory. The firmware runs it with
/// code that no kernel sees (SMM), and that code can wait for an answer which then never comes: the HP
/// laptop stood still for 5.5 seconds (DOS-382).
#[cfg(target_arch = "x86_64")]
pub(super) fn take_from_firmware(address: super::pci_dma::Address) {
    // A lock is not held while the firmware lets go, which can take a second.
    let Some(function) = FUNCTIONS.lock().iter().find(|function| function.address() == address).copied() else { return };
    let started = super::monotonic_ns();
    let place = format_args!("{:04x}:{:02x}:{:02x}.{}", function.segment, function.bus, function.device, function.function);
    let ms = || (super::monotonic_ns() - started) / 1_000_000;
    if function.class != EHCI_CLASS {
        // `prepare_xhci` does this again, and the rest, when a driver is to have it.
        let result = take_xhci(&function);
        match result {
            Ok(()) => crate::println!("USB: {place} xHCI taken from the firmware in {} ms", ms()),
            Err(error) => crate::println!("USB: {place} xHCI not taken from the firmware after {} ms: {error:?}", ms()),
        }
        return;
    }
    let mut left = None;
    let config = function.config;
    let result = bar_registers(&function, 0, AliasAccess::START, XhciWrite::ReadBack, |size, access| {
        let configure = |offset: u64, write| {
            if let Some(write) = write {
                let _ = with_pci_alias(config, AliasAccess::START, || match write {
                    super::pci_ehci::Write::Byte(value) => probe_config_byte(offset as usize, value),
                    super::pci_ehci::Write::Dword(value) => probe_config_dword(offset as usize, value),
                });
            }
            read_ecam(config, offset & !3)
        };
        super::pci_ehci::take(size, access, configure, super::monotonic_ns, || crate::sched::sleep_ms(1))
            .map(|found| left = Some(found))
    });
    // Also when it did not stop: then it reaches nothing.
    match (disable_bus_master(config, AliasAccess::START).and(result), left) {
        (Ok(()), Some(super::pci_ehci::Left { owned, forced, running })) => crate::println!(
            "USB: {place} EHCI taken from the firmware in {} ms, owned={owned} forced={forced} running={running}", ms()
        ),
        (result, _) => crate::println!("USB: {place} EHCI not taken from the firmware after {} ms: {result:?}", ms()),
    }
}

/// Let the firmware hand over an xHCI controller, and stop it.
fn take_xhci(function: &Function) -> Result<(), ClaimError> {
    xhci_registers(function, AliasAccess::START, XhciWrite::ReadBack, |size, access| {
        super::pci_xhci::handoff(
            size,
            access,
            super::monotonic_ns,
            || crate::sched::sleep_ms(1),
            || crate::println!(
                "PCI warning: {:04x}:{:02x}:{:02x}.{} xHCI BIOS ownership timed out; forcing handoff",
                function.segment, function.bus, function.device, function.function
            ),
        )
    })
}

fn prepare_xhci(function: &Function) -> Result<(), ClaimError> {
    take_xhci(function)?;
    disable_bus_master(function.config, AliasAccess::START)?;
    // Give the driver a clean controller before it programs any rings.
    if let Some(offset) = pcie_device_control(|reg| read_ecam(function.config, reg as u64))
        .map_err(|_| ClaimError::Handoff)?
        && transactions_pending(read_ecam(function.config, offset as u64)) != Ok(false)
    {
        return Err(ClaimError::Handoff);
    }
    // Also without PCIe, where there is no drain status to wait for: Intel's chipsets have their
    // controller there (DOS-301). It is halted, and the reset ends what may be left.
    xhci_registers(function, AliasAccess::START, XhciWrite::NoReadBack, |size, access| {
        super::pci_xhci::reset(size, access, super::monotonic_ns, || crate::sched::sleep_ms(1))
    })?;
    prepare_coherent_dma(function.config)
}

/// Firmware may have left a virtio device running with live queues and
/// bus mastering on. Stop it, turn bus mastering off, wait for no pending
/// transactions, and reset again so the driver starts from a clean device
/// (the same steps as `prepare_xhci`).
fn prepare_virtio(device: &Device, function: &Function) -> Result<(), ClaimError> {
    // Leave MSI-X off with the function masked until a driver binds its
    // one vector (DOS-168); firmware may have left it enabled.
    let mut read = |reg| read_ecam(function.config, reg as u64);
    let header = (read(0x0c) >> 16) as u8;
    if let Some(cap) = conventional_capability(&mut read, header, 0x11).map_err(|_| ClaimError::Handoff)?
        && !with_pci_alias(function.config, AliasAccess::START, || msix_off(cap + 2))?
    {
        return Err(ClaimError::Handoff);
    }
    reset_virtio(Some(device), function, AliasAccess::START)?;
    disable_bus_master(function.config, AliasAccess::START)?;
    if let Some(offset) = pcie_device_control(|reg| read_ecam(function.config, reg as u64))
        .map_err(|_| ClaimError::Handoff)?
    {
        if transactions_pending(read_ecam(function.config, offset as u64)) != Ok(false) {
            return Err(ClaimError::Handoff);
        }
        reset_virtio(Some(device), function, AliasAccess::START)?;
    }
    prepare_coherent_dma(function.config)
}

/// Take an AHCI controller from the firmware: BIOS/OS handoff, bus
/// mastering off, then an HBA reset, which stops every port and all DMA
/// (the same steps as `prepare_xhci`). MSI-X stays off until a driver binds.
#[cold]
#[inline(never)]
fn prepare_step_failed(function: &Function, kind: &str, step: &'static str, error: ClaimError) -> ClaimError {
    let read = |reg: u64| read_ecam(function.config, reg);
    crate::println!(
        "PCI: {:04x}:{:02x}:{:02x}.{} {} preparation failed at {} (command/status {:#010x}, BAR0 {:#010x})",
        function.segment, function.bus, function.device, function.function, kind, step, read(4), read(0x10)
    );
    error
}

fn prepare_ahci(device: &Device, function: &Function) -> Result<(), ClaimError> {
    // Name the step that refused the controller, so a real-hardware log
    // says more than "Handoff" (DOS-181).
    let step = |name, error| prepare_step_failed(function, "AHCI", name, error);
    let slot = super::pci_ahci::ABAR;
    let bar = function.bars[slot].ok_or_else(|| step("ABAR inventory", ClaimError::Handoff))?;
    if !device.bar_matches(slot, bar) {
        return Err(step("ABAR changed since boot", ClaimError::Handoff));
    }
    let mut read = |reg| read_ecam(function.config, reg as u64);
    let header = (read(0x0c) >> 16) as u8;
    let msix = conventional_capability(&mut read, header, 0x11)
        .map_err(|_| step("capability list", ClaimError::Handoff))?;
    if let Some(cap) = msix
        && !with_pci_alias(function.config, AliasAccess::START, || msix_off(cap + 2))
            .map_err(|error| step("MSI-X off", error))?
    {
        return Err(step("MSI-X off", ClaimError::Handoff));
    }
    bar_registers(function, slot, AliasAccess::START, XhciWrite::ReadBack, |size, access| {
        super::pci_ahci::handoff(size, access, &mut super::monotonic_ns, &mut || crate::sched::sleep_ms(1), |bohc, elapsed| {
            crate::println!(
                "PCI warning: {:04x}:{:02x}:{:02x}.{} AHCI BIOS ownership timed out (BOHC {:#x} after {} ms); forcing handoff",
                function.segment, function.bus, function.device, function.function, bohc, elapsed / 1_000_000
            )
        })
    }).map_err(|error| step("BIOS/OS handoff", error))?;
    disable_bus_master(function.config, AliasAccess::START)?;
    if let Some(offset) = pcie_device_control(|reg| read_ecam(function.config, reg as u64))
        .map_err(|_| step("PCIe capability", ClaimError::Handoff))?
        && transactions_pending(read_ecam(function.config, offset as u64)) != Ok(false)
    {
        return Err(step("PCIe transactions pending", ClaimError::Handoff));
    }
    reset_ahci(function, AliasAccess::START, &mut || crate::sched::sleep_ms(1))
        .map_err(|error| step("HBA reset", error))?;
    if !device.bar_matches(slot, bar) {
        return Err(step("ABAR changed by reset", ClaimError::Handoff));
    }
    prepare_coherent_dma(function.config).map_err(|error| step("No Snoop off", error))
}

fn reset_ahci(function: &Function, access: AliasAccess, wait: &mut dyn FnMut()) -> Result<(), ClaimError> {
    bar_registers(function, super::pci_ahci::ABAR, access, XhciWrite::NoReadBack, |size, access| {
        super::pci_ahci::reset(size, access, &mut super::monotonic_ns, wait)
    })
}

/// Turn on a function that the firmware or another system left asleep (D1 to D3hot), before
/// anything else is asked of it: asleep, its registers do not answer. A function may forget its
/// addresses when it wakes, and is then refused.
#[inline(never)]
fn wake(device: &Device, function: &Function) -> Result<(), ClaimError> {
    let step = |name, error| prepare_step_failed(function, "power", name, error);
    let mut read = |reg| read_ecam(function.config, reg as u64);
    let header = (read(0x0c) >> 16) as u8;
    let Some(pm) = conventional_capability(&mut read, header, 0x01)
        .map_err(|_| step("capability list", ClaimError::Handoff))?
    else {
        return Ok(());
    };
    let pmcsr = read(pm + 4) as u16;
    if pmcsr & 3 == 0 {
        return Ok(());
    }
    let state = with_pci_alias(function.config, AliasAccess::START, || {
        probe_config_halfword(pm + 4, Some(pmcsr & !3))
    })?;
    // PCI PM 1.2, 5.6.1: 10 ms from D3hot to D0 before the next access.
    crate::sched::sleep_ms(10);
    crate::println!(
        "PCI: {:04x}:{:02x}:{:02x}.{} was left in power state D{}, turned on",
        function.segment, function.bus, function.device, function.function, pmcsr & 3
    );
    if state & 3 != 0 {
        return Err(step("power state D0", ClaimError::Handoff));
    }
    if function.bars.iter().enumerate().any(|(slot, bar)| bar.is_some_and(|bar| !device.bar_matches(slot, bar))) {
        return Err(step("addresses lost while asleep", ClaimError::Handoff));
    }
    Ok(())
}

/// Take an Intel LPSS I2C controller from the firmware: bus mastering off, memory decoding on
/// (firmware often leaves it off), through the LPSS reset, a DesignWare core answering, and the
/// controller disabled.
fn prepare_lpss(device: &Device, function: &Function) -> Result<(), ClaimError> {
    // Name the step that refused the controller, so a real-hardware log says more than
    // "Handoff" (as DOS-181 did for AHCI).
    let step = |name, error| prepare_step_failed(function, "I2C", name, error);
    let slot = super::pci_lpss::BAR;
    let assigned;
    let function = match function.bars[slot] {
        Some(_) => function,
        None => {
            assigned = assign_lpss_bar(device, function).map_err(|error| step("BAR0 assignment", error))?;
            &assigned
        }
    };
    let bar = function.bars[slot].ok_or_else(|| step("BAR0 inventory", ClaimError::Handoff))?;
    if !device.bar_matches(slot, bar) {
        return Err(step("BAR0 changed since boot", ClaimError::Handoff));
    }
    disable_bus_master(function.config, AliasAccess::START)?;
    if read_ecam(function.config, 4) as u16 & COMMAND_MEMORY == 0
        && !with_pci_alias(function.config, AliasAccess::START, || {
            let command = probe_command(None);
            probe_command(Some(command | COMMAND_MEMORY)) & COMMAND_MEMORY != 0
        })?
    {
        return Err(step("memory decode on", ClaimError::Handoff));
    }
    stop_lpss(true, function, AliasAccess::START, &mut || crate::sched::sleep_ms(1))
        .map_err(|error| step("controller registers", error))
}

/// Serialises kernel BAR assignment, so two assignments never pick the same range.
static BAR_ASSIGN: Mutex<()> = Mutex::new(());

/// Give an Intel LPSS I2C controller the memory BAR0 its firmware left unassigned (base 0,
/// memory decode off: Asus GL504GV), as Linux and Windows do from the host bridge window.
/// The kernel has no ACPI `_CRS` (AML runs in user space), so the window is the Intel
/// host bridge's TOLUD up to 0xfc00_0000, and the range must miss every memory map entry
/// of any type, PCI ECAM, every inventoried BAR and ROM, every bridge window and the
/// platform interrupt controllers. First fit from TOLUD, where firmware `_CRS` windows
/// start. Only for this class, only with a complete inventory of every function.
#[cold]
#[inline(never)]
fn assign_lpss_bar(device: &Device, function: &Function) -> Result<Function, ClaimError> {
    const WINDOW_END: u64 = 0xfc00_0000;
    let _serial = BAR_ASSIGN.try_lock().ok_or(ClaimError::Busy)?;
    let reg = 0x10 + 4 * super::pci_lpss::BAR;
    let config = function.config;
    let low = read_ecam(config, reg as u64);
    let wide = low & 6 == 4;
    // Only an unassigned memory BAR below 4 GiB, with memory decode off.
    if low & 1 != 0 || matches!(low & 6, 2 | 6) || low & !15 != 0
        || (wide && read_ecam(config, reg as u64 + 4) != 0)
        || read_ecam(config, 4) as u16 & COMMAND_MEMORY != 0
    {
        return Err(ClaimError::Handoff);
    }
    // Write a BAR (both dwords when 64-bit) and read it back, through one alias.
    let probe = |value_low: u32, value_high: u32| lpss_bar_write(config, reg, wide, value_low, value_high);
    let (mask_low, mask_high) = probe(u32::MAX, u32::MAX)?;
    if probe(low, 0)? != (low, 0) {
        return Err(ClaimError::Handoff);
    }
    let mask = u64::from(mask_high) << 32 | u64::from(mask_low & !15);
    let width = if wide { u64::MAX } else { u64::from(u32::MAX) };
    let size = (width ^ mask).wrapping_add(1);
    if mask == 0 || !size.is_power_of_two() || size > 0x1_0000 {
        return Err(ClaimError::Handoff);
    }
    let align = size.max(PAGE_SIZE);

    let mut tolud = None;
    for other in FUNCTIONS.lock().iter() {
        if !other.inventory_complete || other.inventory_error.is_some() {
            return Err(ClaimError::Handoff);
        }
        if other.segment == 0 && other.bus == 0 && other.device == 0 && other.function == 0
            && other.vendor == 0x8086 && other.class >> 8 == 0x0600
        {
            tolud = Some(u64::from(read_ecam(other.config, 0xbc) & 0xfff0_0000));
        }
    }
    let tolud = tolud.filter(|&tolud| (0x1000_0000..WINDOW_END).contains(&tolud)).ok_or(ClaimError::Handoff)?;
    // The end of an occupied range that overlaps `start..end`: a BAR, ROM or bridge window
    // of any function, or a memory map entry of any type.
    let mut busy = |start: u64, end: u64| {
        let mut found: Option<u64> = None;
        let mut take = |base: u64, stop: u64| {
            if base < end && start < stop {
                found = Some(found.map_or(stop, |found| found.max(stop)));
            }
        };
        for other in FUNCTIONS.lock().iter() {
            for bar in other.bars.iter().chain(core::iter::once(&other.rom)).flatten() {
                take(bar.base, bar.base.saturating_add(bar.size));
            }
            let read = |offset| read_ecam(other.config, offset);
            if other.class >> 8 == PCI_BRIDGE && (read(0x0c) >> 16) & 0x7f == 1 {
                let windows = [
                    bridge_memory_window(read(0x20), 0, 0, false),
                    bridge_memory_window(read(0x24), read(0x28), read(0x2c), true),
                ];
                for window in windows.into_iter().flatten() {
                    take(window.start, window.end);
                }
            }
        }
        for entry in crate::limine::memmap().iter().filter(|entry| entry.length != 0) {
            take(entry.base, entry.base.saturating_add(entry.length));
        }
        found
    };
    let base = super::pci_lpss::first_fit(&mut busy, tolud, size, align, WINDOW_END).ok_or(ClaimError::Handoff)?;
    let end = base + size;
    if ecam_overlaps(base, end) || platform_mmio_denial(base, end.next_multiple_of(PAGE_SIZE)).is_some() {
        return Err(ClaimError::Handoff);
    }
    let value = base as u32 | (low & 15);
    let written = probe(value, 0)? == (value, 0);
    let bar = MemoryBar { base, size, prefetchable: low & 8 != 0 };
    if !written || !device.bar_matches(super::pci_lpss::BAR, bar) {
        let _ = probe(low, 0);
        return Err(ClaimError::Handoff);
    }
    crate::println!(
        "PCI: {:04x}:{:02x}:{:02x}.{} BAR0 was unassigned; assigned {:#x}..{:#x} (window from TOLUD {:#x})",
        function.segment, function.bus, function.device, function.function, base, end, tolud
    );
    let mut functions = FUNCTIONS.lock();
    functions[device.index].bars[super::pci_lpss::BAR] = Some(bar);
    Ok(functions[device.index])
}

#[inline(never)]
fn lpss_bar_write(config: u64, reg: usize, wide: bool, low: u32, high: u32) -> Result<(u32, u32), ClaimError> {
    let dword = |offset: usize| {
        u32::from(probe_config_halfword(offset, None)) | u32::from(probe_config_halfword(offset + 2, None)) << 16
    };
    with_pci_alias(config, AliasAccess::START, || {
        probe_config_dword(reg, low);
        if wide {
            probe_config_dword(reg + 4, high);
        }
        (dword(reg), if wide { dword(reg + 4) } else { 0 })
    })
}

/// `pci_lpss::stop` through the kernel's register window: one instantiation for the grant
/// (`take`) and for retirement.
#[inline(never)]
fn stop_lpss(take: bool, function: &Function, access: AliasAccess, wait: &mut dyn FnMut()) -> Result<(), ClaimError> {
    bar_registers(function, super::pci_lpss::BAR, access, XhciWrite::NoReadBack, |size, access| {
        super::pci_lpss::stop(take, size, access, &mut super::monotonic_ns, wait)
    })
}

/// Take an NVMe controller from the firmware: MSI-X off, controller
/// disabled (which deletes its queues and stops its DMA), bus mastering off,
/// no transactions pending, then disabled again in case a late command
/// re-armed it. NVMe has no BIOS/OS handoff register.
fn prepare_nvme(device: &Device, function: &Function) -> Result<(), ClaimError> {
    let slot = super::pci_nvme::BAR;
    let bar = function.bars[slot].ok_or(ClaimError::Handoff)?;
    if !device.bar_matches(slot, bar) {
        return Err(ClaimError::Handoff);
    }
    let mut read = |reg| read_ecam(function.config, reg as u64);
    let header = (read(0x0c) >> 16) as u8;
    if let Some(cap) = conventional_capability(&mut read, header, 0x11).map_err(|_| ClaimError::Handoff)?
        && !with_pci_alias(function.config, AliasAccess::START, || msix_off(cap + 2))?
    {
        return Err(ClaimError::Handoff);
    }
    disable_nvme(function, AliasAccess::START, &mut || crate::sched::sleep_ms(1), false)?;
    disable_bus_master(function.config, AliasAccess::START)?;
    if let Some(offset) = pcie_device_control(|reg| read_ecam(function.config, reg as u64))
        .map_err(|_| ClaimError::Handoff)?
        && transactions_pending(read_ecam(function.config, offset as u64)) != Ok(false)
    {
        return Err(ClaimError::Handoff);
    }
    disable_nvme(function, AliasAccess::START, &mut || crate::sched::sleep_ms(1), false)?;
    if !device.bar_matches(slot, bar) {
        return Err(ClaimError::Handoff);
    }
    prepare_coherent_dma(function.config)
}

/// Take an SD host controller from the firmware: a software reset, bus mastering off, and a reset
/// again, so that the driver starts from a controller at rest.
fn prepare_sdhci(device: &Device, function: &Function) -> Result<(), ClaimError> {
    let step = |name, error| prepare_step_failed(function, "SD", name, error);
    let slot = super::pci_sdhci::BAR;
    let bar = function.bars[slot].ok_or_else(|| step("BAR0 inventory", ClaimError::Handoff))?;
    if !device.bar_matches(slot, bar) {
        return Err(step("BAR0 changed since boot", ClaimError::Handoff));
    }
    let mut wait = || crate::sched::sleep_ms(1);
    reset_sdhci(function, AliasAccess::START, &mut wait).map_err(|error| step("reset", error))?;
    disable_bus_master(function.config, AliasAccess::START)?;
    if let Some(offset) = pcie_device_control(|reg| read_ecam(function.config, reg as u64))
        .map_err(|_| step("PCIe capability", ClaimError::Handoff))?
        && transactions_pending(read_ecam(function.config, offset as u64)) != Ok(false)
    {
        return Err(step("PCIe transactions pending", ClaimError::Handoff));
    }
    reset_sdhci(function, AliasAccess::START, &mut wait).map_err(|error| step("second reset", error))?;
    prepare_coherent_dma(function.config).map_err(|error| step("No Snoop off", error))
}

fn reset_sdhci(function: &Function, access: AliasAccess, wait: &mut dyn FnMut()) -> Result<(), ClaimError> {
    bar_registers(function, super::pci_sdhci::BAR, access, XhciWrite::NoReadBack, |size, access| {
        super::pci_sdhci::reset(size, access, &mut super::monotonic_ns, wait)
    })
}

fn prepare_gem(device: &Device, function: &Function) -> Result<(), ClaimError> {
    let step = |name, error| prepare_step_failed(function, "Ethernet", name, error);
    let slot = super::pci_gem::BAR;
    let bar = function.bars[slot].ok_or_else(|| step("BAR0 inventory", ClaimError::Handoff))?;
    if !device.bar_matches(slot, bar) {
        return Err(step("BAR0 changed since boot", ClaimError::Handoff));
    }
    let mut wait = || crate::sched::sleep_ms(1);
    stop_gem(function, AliasAccess::START, &mut wait).map_err(|error| step("stop", error))?;
    disable_bus_master(function.config, AliasAccess::START)?;
    if let Some(offset) = pcie_device_control(|reg| read_ecam(function.config, reg as u64))
        .map_err(|_| step("PCIe capability", ClaimError::Handoff))?
        && transactions_pending(read_ecam(function.config, offset as u64)) != Ok(false)
    {
        return Err(step("PCIe transactions pending", ClaimError::Handoff));
    }
    stop_gem(function, AliasAccess::START, &mut wait).map_err(|error| step("second stop", error))?;
    prepare_coherent_dma(function.config).map_err(|error| step("No Snoop off", error))
}

fn stop_gem(function: &Function, access: AliasAccess, wait: &mut dyn FnMut()) -> Result<(), ClaimError> {
    bar_registers(function, super::pci_gem::BAR, access, XhciWrite::NoReadBack, |size, access| {
        super::pci_gem::stop(size, access, &mut super::monotonic_ns, wait)
    })
}

/// `shutdown`: a normal shutdown notification first (retirement only).
fn disable_nvme(
    function: &Function, access: AliasAccess, wait: &mut dyn FnMut(), shutdown: bool,
) -> Result<(), ClaimError> {
    bar_registers(function, super::pci_nvme::BAR, access, XhciWrite::NoReadBack, |size, access| {
        super::pci_nvme::disable(size, access, &mut super::monotonic_ns, wait, shutdown)
    })
}

fn disable_bus_master(config: u64, access: AliasAccess) -> Result<(), ClaimError> {
    if read_ecam(config, 4) as u16 & COMMAND_MASTER == 0 {
        return Ok(());
    }
    let disabled = with_pci_alias(config, access, || {
        let command = probe_command(None);
        probe_command(Some(command & !COMMAND_MASTER)) & COMMAND_MASTER == 0
    })?;
    if !disabled {
        return Err(ClaimError::Handoff);
    }
    Ok(())
}

fn stop_assigned_xhci(
    device: &Device, function: &Function, access: AliasAccess,
) -> Result<(), ClaimError> {
    let bar = function.bars[0].ok_or(ClaimError::Handoff)?;
    if !device.bar_matches(0, bar) {
        return Err(ClaimError::Handoff);
    }
    xhci_registers(function, access, XhciWrite::ReadBack, |size, access| {
        super::pci_xhci::stop(size, access, super::monotonic_ns, || {
            // Service broadcasts even when this teardown came from a fault.
            super::smp_poll();
            core::hint::spin_loop();
        }, XHCI_RETIRE_TIMEOUT_NS)
    })
}

/// Reset a modern virtio function through `device_status` in its common
/// configuration structure (8-bit access, as virtio requires). The register
/// must lie in a decoded memory BAR outside any MSI-X table or PBA.
fn reset_virtio(device: Option<&Device>, function: &Function, access: AliasAccess) -> Result<(), ClaimError> {
    let mut read = |reg| read_ecam(function.config, reg as u64);
    let header = (read(0x0c) >> 16) as u8;
    let mut offsets = [0usize; 8];
    let mut found = 0;
    walk_capabilities(&mut read, header, &mut |offset, id| {
        if id == super::pci_virtio::VENDOR_CAPABILITY && found < offsets.len() {
            offsets[found] = offset;
            found += 1;
        }
        Ok(())
    }).map_err(|_| ClaimError::Handoff)?;
    let caps = offsets[..found].iter().filter(|&&offset| offset <= 0xf0).map(|&offset| {
        [0, 4, 8, 12].map(|delta| read(offset + delta))
    });
    let (slot, offset) = super::pci_virtio::status_register(caps).ok_or(ClaimError::Handoff)?;
    let bar = function.bars[slot].ok_or(ClaimError::Handoff)?;
    if device.is_some_and(|device| !device.bar_matches(slot, bar)) {
        return Err(ClaimError::Handoff);
    }
    let span = register_span(bar).ok_or(ClaimError::Handoff)?;
    let register = bar.interval(offset, 1).ok_or(ClaimError::Handoff)?;
    let protected = function.msix.map_err(|_| ClaimError::Handoff)?;
    let overlaps_msix = protected.into_iter().flatten().filter(|range| usize::from(range.bar) == slot).any(|range| {
        range.end.checked_sub(range.start).and_then(|length| bar.interval(range.start, length))
            .is_none_or(|range| register.start < range.end && range.start < register.end)
    });
    if overlaps_msix || !platform_mmio(span.start, span.end) || !bridge_path_contains(&FUNCTIONS.lock(), function, bar) {
        return Err(ClaimError::Handoff);
    }
    let page = register.start & !(PAGE_SIZE - 1);
    if crate::arch::paging::mapping(page + mm::hhdm_offset()).is_some() {
        return Err(ClaimError::Handoff);
    }
    let mut mapping_error = None;
    let status = |write: Option<u8>| {
        let result = with_pci_alias(page, access, || {
            let register = core::ptr::without_provenance_mut::<u8>((PROBE_VA + (register.start - page)) as usize);
            // SAFETY: the byte lies inside the one mapped page of a validated
            // BAR, outside MSI-X structures. The device lease is exclusive.
            unsafe {
                if let Some(value) = write {
                    register.write_volatile(value);
                }
                register.read_volatile()
            }
        });
        result.map_err(|error| mapping_error = Some(error)).ok()
    };
    let result = super::pci_virtio::reset(status, super::monotonic_ns, || {
        super::smp_poll();
        core::hint::spin_loop();
    }, super::pci_virtio::RESET_TIMEOUT_NS);
    if let Some(error) = mapping_error {
        return Err(error);
    }
    result.map_err(|error| {
        crate::println!(
            "PCI: {:04x}:{:02x}:{:02x}.{} virtio reset failed: {:?}",
            function.segment, function.bus, function.device, function.function, error
        );
        ClaimError::Handoff
    })?;
    if device.is_none() {
        return Ok(());
    }
    // Before the driver gets addresses: does an IOMMU stand between this device and memory?
    // A device that does not say so gets physical ones, and stays blocked if there is one after all.
    let common = register.start - super::pci_virtio::DEVICE_STATUS;
    let uses_iommu = common >= page && common.is_multiple_of(4) && with_pci_alias(page, access, || {
        let common = core::ptr::without_provenance_mut::<u32>((PROBE_VA + (common - page)) as usize);
        // SAFETY: the two registers lie before `device_status` in the same structure and page.
        unsafe {
            common.write_volatile(super::pci_virtio::SECOND_HALF);
            super::pci_virtio::uses_iommu(common.add(1).read_volatile())
        }
    })?;
    super::dma_passes(function.address(), !uses_iommu);
    Ok(())
}

pub fn init(trace: bool) {
    let mcfg = super::pci_host();
    if mcfg.count == 0 {
        // No table, or one `parse_mcfg` refuses: no disk, USB or network controller at all.
        match super::no_pci_host() {
            Ok(()) => SCAN_COMPLETE.store(true, core::sync::atomic::Ordering::Release),
            Err(why) => crate::skipped::note("PCI (every device)", 1, 0, why),
        }
        return;
    }
    let mut dropped = 0;
    let mut found = Vec::new();
    let mut complete = true;
    let mut bridges = Bridges::default();
    let mut reason = "";
    for &region in &mcfg.regions[..mcfg.count] {
        let start = found.len();
        if trace {
            let (base, _) = region.extent();
            crate::println!("PCI trace: MCFG segment={:04x} bus={:02x}-{:02x} base={base:#x}",
                region.segment, region.first_bus, region.last_bus);
        }
        match scan(region, &mut found, trace) {
            Ok(more) => {
                bridges.seen += more.seen;
                bridges.unset += more.unset;
                bridges.refused += more.refused;
            }
            // Not even what was found: a driver may start only if nothing else can sit in its
            // device's memory.
            Err(why) => {
                crate::println!("PCI: segment {:04x} buses {:02x}-{:02x} skipped after {} functions: {why}",
                    region.segment, region.first_bus, region.last_bus, found.len() - start);
                found.truncate(start);
                dropped += 1;
                complete = false;
                reason = why;
            }
        }
    }
    if trace {
        crate::println!("PCI trace: enumeration done functions={} complete={complete}", found.len());
    }
    #[cfg(target_arch = "x86_64")]
    find_guests(&mut found);
    for function in &mut found {
        if trace {
            crate::println!("PCI trace: BAR probe {:04x}:{:02x}:{:02x}.{} class={:06x}",
                function.segment, function.bus, function.device, function.function, function.class);
        }
        if let Err(error) = probe_boot_resources(function) {
            crate::println!(
                "PCI: {:04x}:{:02x}:{:02x}.{} BAR inventory unavailable: {:?}",
                function.segment, function.bus, function.device, function.function, error
            );
        }
    }
    crate::skipped::note("PCI segments", mcfg.count as u64, mcfg.count as u64 - dropped, reason);
    crate::skipped::note("PCI bridges", bridges.seen, bridges.seen - bridges.refused, "bus numbers not usable");
    crate::skipped::note("PCI bridges set up by firmware", bridges.seen, bridges.seen - bridges.unset, "no bus numbers");
    BRIDGE_SKIPPED.store(bridges.refused > 0, core::sync::atomic::Ordering::Relaxed);
    log_subpage_bars(&found);
    log_reserved_bars(&found);
    let xhci = found.iter().filter(|f| f.class == 0x0c0330).count();
    crate::println!(
        "PCI: ECAM functions={} xhci={} complete={}",
        found.len(),
        xhci,
        complete && bridges.refused == 0
    );
    *FUNCTIONS.lock() = found;
    SCAN_COMPLETE.store(complete, core::sync::atomic::Ordering::Release);
}

/// A controller at a fixed address, without a PCI function of its own.
#[cfg(target_arch = "aarch64")]
pub(super) struct Fixed {
    /// Its device number on bus 0.
    pub device: u8,
    pub vendor: u16,
    pub product: u16,
    pub class: u32,
    pub base: u64,
    pub size: u64,
    /// What it adds to a memory address: where its bus shows it memory.
    pub dma_offset: u64,
    /// Its line to the interrupt controller, or 0.
    pub irq: u32,
}

/// How a fixed network port presents itself.
#[cfg(target_arch = "aarch64")]
pub(super) use super::pci_gem::{CLASS as NET_CLASS, PRODUCT as NET_PRODUCT, VENDOR as NET_VENDOR};

/// What `add_fixed` keeps of a controller. `config`, its configuration page, is written last.
#[cfg(target_arch = "aarch64")]
struct FixedSlot {
    config: core::sync::atomic::AtomicU64,
    device: core::sync::atomic::AtomicU64,
    dma_offset: core::sync::atomic::AtomicU64,
    irq: core::sync::atomic::AtomicU32,
}

#[cfg(target_arch = "aarch64")]
static FIXED: [FixedSlot; 4] = [const {
    use core::sync::atomic::{AtomicU32, AtomicU64};
    FixedSlot { config: AtomicU64::new(0), device: AtomicU64::new(0), dma_offset: AtomicU64::new(0), irq: AtomicU32::new(0) }
}; 4];

/// Are there fixed controllers? None of them sees the CPU's caches.
#[cfg(target_arch = "aarch64")]
pub(super) fn has_fixed() -> bool {
    FIXED[0].config.load(core::sync::atomic::Ordering::Acquire) != 0
}

/// The interrupt line of a fixed controller.
#[cfg(target_arch = "aarch64")]
pub(super) fn fixed_irq(config: u64) -> Option<u32> {
    use core::sync::atomic::Ordering::{Acquire, Relaxed};
    let slot = FIXED.iter().find(|slot| slot.config.load(Acquire) == config)?;
    Some(slot.irq.load(Relaxed)).filter(|&irq| irq != 0)
}

/// What the device at `address` adds to a memory address.
#[cfg(target_arch = "aarch64")]
pub(super) fn fixed_dma_offset((segment, bus, device, function): super::pci_dma::Address) -> u64 {
    use core::sync::atomic::Ordering::{Acquire, Relaxed};
    FIXED.iter()
        .find(|slot| slot.config.load(Acquire) != 0
            && (segment, bus, function) == (0, 0, 0) && slot.device.load(Relaxed) == u64::from(device))
        .map_or(0, |slot| slot.dma_offset.load(Relaxed))
}

/// Is this the configuration page of a fixed controller?
#[cfg(target_arch = "aarch64")]
fn is_fixed(config: u64) -> bool {
    FIXED.iter().any(|slot| slot.config.load(core::sync::atomic::Ordering::Acquire) == config)
}

#[cfg(target_arch = "x86_64")]
#[inline]
fn is_fixed(_config: u64) -> bool {
    false
}

/// Give a fixed controller a PCI function: a page of memory stands in for its configuration
/// space, with one BAR and the MSI capability. What the kernel writes there stays there and
/// reaches no device, so the caller must have turned on the bus that the controller sits on.
#[cfg(target_arch = "aarch64")]
pub(super) fn add_fixed(fixed: Fixed) -> Option<()> {
    const CAPABILITIES: u32 = 1 << 20;
    const MSI: usize = 0x40;
    let slot = FIXED.iter().find(|slot| slot.config.load(core::sync::atomic::Ordering::Relaxed) == 0)?;
    // For good, so that it can never be memory for anything else.
    let config = mm::frame::alloc()?.into_raw();
    let mut functions = FUNCTIONS.lock();
    functions.try_reserve(1).ok()?;
    let bar = [fixed.base as u32 | 4, (fixed.base >> 32) as u32]; // 64-bit memory
    for (at, value) in [
        (0x00, u32::from(fixed.product) << 16 | u32::from(fixed.vendor)),
        (0x04, CAPABILITIES | u32::from(COMMAND_MEMORY)),
        (0x08, fixed.class << 8),
        (0x10, bar[0]),
        (0x14, bar[1]),
        (0x34, MSI as u32),
        (MSI, 0x05 | u32::from(MSI_ADDRESS_64) << 16),
    ] {
        // SAFETY: inside the new page, which nothing else has.
        unsafe { mm::phys_to_virt(config).cast::<u32>().add(at / 4).write_volatile(value.to_le()) };
    }
    slot.device.store(u64::from(fixed.device), core::sync::atomic::Ordering::Relaxed);
    slot.dma_offset.store(fixed.dma_offset, core::sync::atomic::Ordering::Relaxed);
    slot.irq.store(fixed.irq, core::sync::atomic::Ordering::Relaxed);
    slot.config.store(config, core::sync::atomic::Ordering::Release);
    let mut bars = [None; 6];
    bars[0] = Some(MemoryBar { base: fixed.base, size: fixed.size, prefetchable: false });
    functions.push(Function {
        segment: 0,
        bus: 0,
        device: fixed.device,
        function: 0,
        vendor: fixed.vendor,
        product: fixed.product,
        class: fixed.class,
        config,
        root_bus: 0,
        msix: Ok(None),
        msix_pages: None,
        bars,
        rom: None,
        inventory_complete: true,
        logged_no_pcie: false,
        inventory_error: None,
        quarantine: None,
        assigned: false,
        returning_usb_ports: false,
        note: None,
        guest: None,
        package: None,
        root: None,
        owner: 0,
    });
    Some(())
}

/// Read registers of a device before any driver has it, without leaving a mapping behind.
pub(super) fn peek<const N: usize>(base: u64, registers: [u64; N]) -> Option<[u32; N]> {
    let mut values = [0; N];
    for (value, at) in values.iter_mut().zip(registers) {
        let page = (base + at) & !(PAGE_SIZE - 1);
        *value = with_pci_alias(page, AliasAccess::Immediate, || {
            // SAFETY: a register in the page that is mapped at the alias.
            unsafe { u32::from_le(core::ptr::without_provenance::<u32>((PROBE_VA + (base + at - page)) as usize).read_volatile()) }
        }).ok()?;
    }
    Some(values)
}

/// Write one register of a device before any driver has it.
#[cfg(target_arch = "aarch64")]
pub(super) fn poke(base: u64, at: u64, value: u32) -> Option<()> {
    let page = (base + at) & !(PAGE_SIZE - 1);
    with_pci_alias(page, AliasAccess::Immediate, || {
        // SAFETY: a register in the page that is mapped at the alias.
        unsafe { core::ptr::without_provenance_mut::<u32>((PROBE_VA + (base + at - page)) as usize).write_volatile(value.to_le()) }
    }).ok()
}

/// Keep the entire firmware-advertised ECAM aperture out of writable
/// physical mappings, including buses the scanner did not visit.
pub(crate) fn ecam_overlaps(start: u64, end: u64) -> bool {
    let mcfg = super::pci_host();
    mcfg.regions[..mcfg.count].iter().any(|region| {
        let (base, limit) = region.extent();
        start < limit && base < end
    })
}

/// Exclusive owner of an enumerated function. Retained by every derived
/// capability and by any operation holding an object reference.
pub struct Device {
    index: usize,
    config: u64,
    dma_pages: TryArc<core::sync::atomic::AtomicU64>,
}

/// Functions a user-space driver may be assigned with MMIO, DMA and bus
/// mastering: the kernel knows how to stop and reset each of them.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum DriverClass {
    Xhci,
    VirtioBlock,
    Ahci,
    Nvme,
    Sdhci,
    /// The Raspberry Pi 5's network port.
    Gem,
    /// Intel LPSS I2C (touchpads, issue #334): registers only, never DMA.
    LpssI2c,
    /// A wired network card that only a virtual machine can use (ADR-0067). The guest has no firmware for Wi-Fi
    /// cards on PCI yet.
    #[cfg(target_arch = "x86_64")]
    Lent,
    /// A built-in sound controller, for a virtual machine of its own (ADR-0071).
    #[cfg(target_arch = "x86_64")]
    Sound,
    /// A graphics card beside the unit that shows Toren's picture, for a virtual machine of its own (ADR-0071).
    #[cfg(target_arch = "x86_64")]
    Graphics,
}

fn driver_class(function: &Function) -> Option<DriverClass> {
    if function.class == XHCI_CLASS {
        Some(DriverClass::Xhci)
    } else if super::pci_virtio::is_block(function.vendor, function.product) {
        Some(DriverClass::VirtioBlock)
    } else if function.class == super::pci_ahci::CLASS {
        Some(DriverClass::Ahci)
    } else if function.class == super::pci_nvme::CLASS {
        Some(DriverClass::Nvme)
    } else if super::pci_sdhci::is_controller(function.class) {
        Some(DriverClass::Sdhci)
    } else if super::pci_gem::is_controller(function.vendor, function.class) {
        Some(DriverClass::Gem)
    } else if super::pci_lpss::i2c_clock(function.vendor, function.product).is_some() {
        Some(DriverClass::LpssI2c)
    } else {
        #[cfg(target_arch = "x86_64")]
        match function.guest {
            Some(DriverClass::Sound) if !can_stop_sound(function) => None,
            Some(DriverClass::Graphics) if !is_second_graphics(function, has_picture(function)) => None,
            guest => guest,
        }
        #[cfg(not(target_arch = "x86_64"))]
        None
    }
}

/// The kinds of cards that a guest can have, and what `driver-list` calls their guests.
#[cfg(target_arch = "x86_64")]
fn guest_for(class: u32) -> Option<(DriverClass, &'static str)> {
    match class >> 8 {
        0x0200 | 0x0280 => Some((DriverClass::Lent, "network")),
        0x0401 | 0x0403 => Some((DriverClass::Sound, "sound")),
        0x0300 | 0x0302 => Some((DriverClass::Graphics, "graphics")),
        _ => None,
    }
}

/// Which cards has a guest a driver for? The boot module `driver-list` says it, which is made from the tables of the guests' own Linux
/// (tools/driver-vm/device-list.py): the kernel has no list of its own, only what it has to know to lend a card safely ([`driver_class`]).
/// Without a list that can be read no card goes to a guest.
#[cfg(target_arch = "x86_64")]
fn find_guests(found: &mut [Function]) {
    let file = |name| crate::limine::modules().iter().find(move |module| module.name == name);
    // The installer without a window has no guest, but asks about the card that the system it writes will lend ([`exposed_card`]).
    if file("vm-host").is_none() && (!crate::fs::install_boot() || crate::fs::update_boot()) {
        return;
    }
    #[cfg(feature = "hypervisor")]
    let packages = crate::virtual_guest::packages::list();
    #[cfg(feature = "hypervisor")]
    if packages.is_none() && file("vm-host").is_some() {
        crate::println!("PCI: driver-packages is missing or damaged, so no driver can be fetched");
    }
    let list = file("driver-list")
        .and_then(|module| core::str::from_utf8(module.bytes()).ok())
        .filter(|list| toren_drivers::is_list(list));
    let Some(list) = list else {
        crate::println!("PCI: driver-list is missing or damaged, so no virtual machine gets a card");
        return;
    };
    for function in found {
        let Some((guest, name)) = guest_for(function.class) else { continue };
        let card = read_ecam(function.config, 0x2c);
        let device = toren_drivers::Device {
            vendor: function.vendor,
            product: function.product,
            subvendor: card as u16,
            subproduct: (card >> 16) as u16,
            class: function.class,
        };
        function.guest = toren_drivers::driver(list, name, &device).map(|_| guest);
        // A guest that is in the system comes first.
        #[cfg(feature = "hypervisor")]
        if let Some(packages) = packages
            && !(function.guest.is_some() && crate::virtual_guest::host::is_built_in(name))
        {
            function.package = crate::virtual_guest::packages::for_card(packages, name, &device);
            if function.package.is_some() {
                function.guest = Some(guest);
            }
        }
    }
}

/// Broadcom's Wi-Fi cards that `brcmfmac` drives.
#[cfg(target_arch = "x86_64")]
fn is_broadcom_wifi(function: &Function) -> bool {
    function.class >> 8 == 0x0280 && function.vendor == 0x14e4 && function.guest == Some(DriverClass::Lent)
}

/// What the driver of such a card writes to its real configuration (ADR-0067): which 4 KiB of the card's inside the first page of its
/// registers shows, and the bell that tells its processor of a message. Neither is a register of the PCI standard's.
#[cfg(all(feature = "hypervisor", target_arch = "x86_64"))]
fn broadcom_may_write(offset: u64, value: u32) -> bool {
    match offset {
        0x80 => value.is_multiple_of(0x1000),
        0x98 => value == 1,
        _ => false,
    }
}

/// Can Toren stop this sound controller itself before anybody else gets its memory ([`stop_sound`])? It knows how for Intel's, except
/// device 3, which is sound over HDMI and needs the graphics driver, and for those of AMD's whose switch for the caches Linux's driver
/// knows. This is a limit of safety, whatever `driver-list` says.
#[cfg(target_arch = "x86_64")]
fn can_stop_sound(function: &Function) -> bool {
    match function.vendor {
        0x8086 => function.device != 3,
        0x1022 => matches!(function.product, 0x780d | 0x157a | 0x1457 | 0x1487 | 0x15e3),
        _ => false,
    }
}

/// A graphics card that can go to a guest safely, whatever `driver-list` says. Never the card with the firmware's picture, which Toren
/// draws in, and none when nobody knows where that is.
///
/// Up to Ada (RTX 40): these show their configuration at 0x88000 in their registers, which no guest may map ([`kept_registers`]). On those
/// after them it is in another place. To let them in, find out where from their driver, and keep those pages too.
#[cfg(target_arch = "x86_64")]
fn is_second_graphics(function: &Function, has_picture: bool) -> bool {
    function.vendor == 0x10de && function.product <= 0x2aff && !has_picture && crate::display::firmware_picture().is_some()
}

/// Registers in a BAR that no guest maps: `vm-host` answers there, as for the table of MSI-X. NVIDIA's cards show their real configuration
/// at 0x88000 and that of their sound function at 0x8a000. A guest could move the card's windows or change its interrupts there. The pages
/// between and after them, up to the link's registers at 0x8c000, are kept as well: the driver uses nothing there.
#[cfg(target_arch = "x86_64")]
fn kept_registers(function: &Function, slot: usize) -> Option<core::ops::Range<u64>> {
    (slot == 0 && driver_class(function) == Some(DriverClass::Graphics)).then_some(0x8_8000..0x8_c000)
}

/// What the driver of an NVIDIA card writes to its real configuration after every interrupt, so that the next one comes. It is a register of
/// the maker's own.
#[cfg(all(feature = "hypervisor", target_arch = "x86_64"))]
fn graphics_may_write(offset: u64, value: u32) -> bool {
    (offset, value) == (0x704, 0)
}

/// Can only a virtual machine have it?
#[cfg(target_arch = "x86_64")]
fn is_lent(function: &Function) -> bool {
    matches!(driver_class(function), Some(DriverClass::Lent | DriverClass::Sound | DriverClass::Graphics))
}

#[cfg(target_arch = "x86_64")]
fn is_sound(function: &Function) -> bool {
    driver_class(function) == Some(DriverClass::Sound)
}

/// Is the function lent only if everything shields it? That is what lending sound controllers and graphics cards was accepted for (ADR-0071).
#[cfg(target_arch = "x86_64")]
fn only_shielded(function: &Function) -> bool {
    matches!(driver_class(function), Some(DriverClass::Sound | DriverClass::Graphics)) || ONLY_SHIELDED.load(core::sync::atomic::Ordering::Relaxed)
}

/// Maximum pinned backing per assignment, selected by device class.
fn dma_page_limit(function: &Function) -> u64 {
    match driver_class(function) {
        Some(DriverClass::Xhci) => (2 * 1024 * 1024) / PAGE_SIZE,
        Some(DriverClass::VirtioBlock | DriverClass::Ahci | DriverClass::Nvme | DriverClass::Sdhci | DriverClass::Gem) => (1024 * 1024) / PAGE_SIZE,
        // A card that is lent out has the guest's memory instead.
        #[cfg(target_arch = "x86_64")]
        Some(DriverClass::Lent | DriverClass::Sound | DriverClass::Graphics) => 0,
        // No DMA backing means `pci_enable_bus_master` always refuses.
        Some(DriverClass::LpssI2c) | None => 0,
    }
}

impl Device {
    pub fn id(&self) -> u64 {
        self.index as u64 + 1
    }

    /// A line about this device in the hardware log.
    pub fn log_step(&self, what: core::fmt::Arguments) {
        if crate::syslog::hardware_on() {
            let address = FUNCTIONS.lock()[self.index].address();
            hardware_step(address, what);
        }
    }

    pub fn bind(&self, pid: u64) {
        FUNCTIONS.lock()[self.index].owner = pid;
    }

    pub(crate) fn driver_rights(&self) -> u32 {
        // Driver classes write their registers (WRITE, DOS-199) and use DMA
        // and interrupts (MAP); any other assignment only reads.
        rights::READ
            | if driver_class(&FUNCTIONS.lock()[self.index]).is_some() { rights::WRITE | rights::MAP } else { 0 }
    }

    pub(crate) fn stage_dma(
        &self, pid: u64, order: usize, space: &mm::addrspace::AddressSpace,
    ) -> Result<super::pci_dma::Staged, crate::cap::CapError> {
        use crate::cap::CapError;
        let function = self.dma_function(pid)?;
        let (used, charge) = space.object_charge();
        let limit = crate::process::TRUSTED_PAGES.saturating_sub(used);
        super::pci_dma::stage(
            (function.segment, function.bus, function.device, function.function), order, charge, limit,
            Some((&self.dma_pages, dma_page_limit(&function))),
        ).ok_or(CapError::NoMemory)
    }

    fn check_dma_function(&self, function: &Function, pid: u64) -> Result<(), crate::cap::CapError> {
        use crate::cap::CapError;
        if function.root.is_none() || function.owner != pid {
            return Err(CapError::Revoked);
        }
        if driver_class(function).is_none() || function.quarantine.is_some()
            || self.read_config(4).is_none_or(|command| command as u16 & COMMAND_MASTER != 0)
            || !match pcie_device_control(|reg| read_ecam(self.config, reg as u64)) {
                Ok(Some(offset)) => no_snoop_disabled(read_ecam(self.config, offset as u64) as u16),
                Ok(None) => true,
                Err(_) => false,
            }
        {
            return Err(CapError::Denied);
        }
        Ok(())
    }

    fn dma_function(&self, pid: u64) -> Result<Function, crate::cap::CapError> {
        let function = FUNCTIONS.lock()[self.index];
        self.check_dma_function(&function, pid)?;
        Ok(function)
    }

    pub(crate) fn commit_dma(
        &self, pid: u64, staged: super::pci_dma::Staged,
    ) -> Result<u64, (crate::cap::CapError, super::pci_dma::Staged)> {
        // Serialize publication with root removal. Once retirement takes
        // the root it will see every committed record and reject new ones.
        let functions = FUNCTIONS.lock();
        if let Err(error) = self.check_dma_function(&functions[self.index], pid) {
            return Err((error, staged));
        }
        super::pci_dma::commit(staged).map_err(|staged| (crate::cap::CapError::NoMemory, staged))
    }

    /// Can only a virtual machine have it? Then nobody maps its registers.
    pub(crate) fn only_for_guests(&self) -> bool {
        #[cfg(target_arch = "x86_64")]
        return is_lent(&FUNCTIONS.lock()[self.index]);
        #[cfg(not(target_arch = "x86_64"))]
        false
    }

    /// Let the card reach a guest's memory at the guest's addresses, once for each assignment. It starts
    /// with [`Self::enable_bus_master`].
    #[cfg(all(feature = "hypervisor", target_arch = "x86_64"))]
    pub(crate) fn lend(&self, pid: u64, guest: u64, memory: &[super::pci_dma::GuestMemory]) -> Result<(), crate::cap::CapError> {
        // As in `commit_dma`: retirement sees the loan, or there is none.
        let functions = FUNCTIONS.lock();
        let function = &functions[self.index];
        self.check_dma_function(function, pid)?;
        if !is_lent(function) {
            return Err(crate::cap::CapError::Denied);
        }
        super::pci_dma::lend(function.address(), guest, memory)
    }

    /// Write to the real configuration of a card that a guest has: two registers of Broadcom's Wi-Fi, and one of a graphics card.
    #[cfg(all(feature = "hypervisor", target_arch = "x86_64"))]
    pub(crate) fn write_config(&self, pid: u64, offset: u64, value: u32) -> Result<(), crate::cap::CapError> {
        use crate::cap::CapError;
        with_pci_alias(self.config, AliasAccess::Immediate, || {
            // As in `enable_bus_master`: retirement cannot take the card between the check and the write.
            let function = &FUNCTIONS.lock()[self.index];
            if function.owner != pid || function.root.is_none() {
                return Err(CapError::Revoked);
            }
            let allowed = is_broadcom_wifi(function) && broadcom_may_write(offset, value)
                || driver_class(function) == Some(DriverClass::Graphics) && graphics_may_write(offset, value);
            if function.quarantine.is_some() || !allowed {
                return Err(CapError::Denied);
            }
            probe_config_dword(offset as usize, value);
            // The write has arrived when the answer has: the guest's next access goes to the new place.
            let _ = read_ecam(self.config, offset);
            Ok(())
        })
        .map_err(|error| if matches!(error, ClaimError::Busy) { CapError::Busy } else { CapError::NoMemory })?
    }

    /// The size of a BAR in memory, or 0.
    #[cfg(all(feature = "hypervisor", target_arch = "x86_64"))]
    pub(crate) fn bar_size(&self, slot: usize) -> u64 {
        FUNCTIONS.lock()[self.index].bars[slot].map_or(0, |bar| bar.size)
    }

    pub(crate) fn enable_bus_master(&self, pid: u64) -> Result<(), crate::cap::CapError> {
        use crate::cap::CapError;
        let mut unverified_write = false;
        let mut log_no_pcie = None;
        let result = with_pci_alias(self.config, AliasAccess::Immediate, || {
            // Alias lock precedes FUNCTIONS, matching the BAR mapping path.
            // Retirement cannot take the root between the check and the write.
            let mut functions = FUNCTIONS.lock();
            let function = &mut functions[self.index];
            if function.owner != pid || function.root.is_none() {
                return Err(CapError::Revoked);
            }
            if driver_class(function).is_none() || function.quarantine.is_some() {
                return Err(CapError::Denied);
            }
            let address = (function.segment, function.bus, function.device, function.function);
            let reg = pcie_device_control(|reg| read_ecam(self.config, reg as u64))
                .map_err(|_| CapError::Denied)?;
            if reg.is_none() && !function.logged_no_pcie {
                function.logged_no_pcie = true;
                log_no_pcie = Some(address);
            }
            // From here on the device reaches its buffers, if an IOMMU stands before it.
            if !ats_off(self.config) || !super::dma_attach(address) {
                return Err(CapError::Denied);
            }
            let result = arm_bus_master(
                probe_command(None),
                reg.map(|reg| probe_config_halfword(reg, None)),
                super::pci_dma::needs_reset(address),
                |command| probe_command(Some(command)),
            );
            if result == Err(BusMasterError::Readback) {
                function.quarantine = Some(Quarantine::Retirement);
                unverified_write = true;
            }
            result.map_err(|_| CapError::Denied)
        }).map_err(|error| match error {
            ClaimError::Busy => CapError::Busy,
            ClaimError::ProbeMapping => CapError::NoMemory,
            _ => CapError::Denied,
        })?;
        if let Some((segment, bus, device, function)) = log_no_pcie {
            crate::println!(
                "PCI: {segment:04x}:{bus:02x}:{device:02x}.{function} PCIe capability absent; no No Snoop control"
            );
        }
        if unverified_write {
            // A write with uncertain readback must take the retirement path.
            // That path disables mastering or quarantines the function.
            retire(|function| function.config == self.config && function.owner == pid);
        }
        result
    }

    pub(crate) fn bind_irq(
        &self, pid: u64, notification: TryArc<crate::ipc::Notification>, bits: u64,
    ) -> Result<(), crate::cap::CapError> {
        use crate::cap::CapError;
        super::pci_irq::ensure_worker()?;
        // Prefer MSI where the function has it (xHCI). Functions with only
        // MSI-X, such as virtio-pci, get a single MSI-X vector.
        let mut read = |reg| read_ecam(self.config, reg as u64);
        let header = (read(0x0c) >> 16) as u8;
        if conventional_capability(&mut read, header, 0x05).map_err(|_| CapError::Denied)?.is_none() {
            return self.bind_msix(pid, notification, bits);
        }
        let mut unverified = false;
        let result = with_pci_alias(self.config, AliasAccess::Immediate, || {
            let mut functions = FUNCTIONS.lock();
            let function = &mut functions[self.index];
            if function.owner != pid || function.root.is_none() {
                return Err(CapError::Revoked);
            }
            if driver_class(function).is_none() || function.quarantine.is_some() {
                return Err(CapError::Denied);
            }
            let mut read = |reg| read_ecam(self.config, reg as u64);
            let header = (read(0x0c) >> 16) as u8;
            let cap = conventional_capability(&mut read, header, 0x05)
                .map_err(|_| CapError::Denied)?.ok_or(CapError::Denied)?;
            if conventional_capability(&mut read, header, 0x11)
                .map_err(|_| CapError::Denied)?.is_some_and(|offset| read(offset) & MSIX_ENABLE != 0)
            {
                return Err(CapError::Denied);
            }
            let control = probe_config_halfword(cap + 2, None);
            let wide = control & MSI_ADDRESS_64 != 0;
            let data = cap + if wide { 12 } else { 8 };
            let masked = control & MSI_PER_VECTOR_MASK != 0;
            if data + if masked { 12 } else { 4 } > 0x100
                || control == u16::MAX || control & MSI_ENABLE != 0
            {
                return Err(CapError::Denied);
            }
            let result = super::pci_irq::bind(self.config, pid, super::pci_irq::Control::Msi(cap + 2), notification, bits, |message| {
                let Some((address, message)) = super::irq_message(function.address(), message) else {
                    return false;
                };
                let (address, high) = halves(address);
                if high != 0 && !wide {
                    return false;
                }
                if !disable_intx(probe_command) {
                    unverified = true;
                    return false;
                }
                probe_config_dword(cap + 4, address);
                if wide {
                    probe_config_dword(cap + 8, high);
                }
                if probe_config_halfword(data, Some(message)) != message
                    || read(cap + 4) != address || (wide && read(cap + 8) != high)
                {
                    unverified = true;
                    return false;
                }
                if masked {
                    probe_config_dword(data + 4, read(data + 4) & !1);
                    if read(data + 4) & 1 != 0 {
                        unverified = true;
                        return false;
                    }
                }
                let enable = (control & !(MSI_MULTIPLE_ENABLE | MSI_EXTENDED_DATA_ENABLE)) | MSI_ENABLE;
                let readback = probe_config_halfword(cap + 2, Some(enable));
                unverified = readback == u16::MAX
                    || readback & (MSI_MULTIPLE_ENABLE | MSI_EXTENDED_DATA_ENABLE | MSI_ENABLE) != MSI_ENABLE;
                !unverified
            });
            if unverified {
                function.quarantine = Some(Quarantine::Retirement);
            }
            result
        }).map_err(|error| match error {
            ClaimError::Busy => CapError::Busy,
            ClaimError::ProbeMapping => CapError::NoMemory,
            _ => CapError::Denied,
        })?;
        if unverified {
            retire(|function| function.config == self.config && function.owner == pid);
        }
        result
    }

    /// `irq_line` (syscall 45): bind (`Some`) a firmware-described interrupt line of a
    /// device behind this controller, or ack (`None`, `ack` true) or unbind it. Only
    /// classes whose devices interrupt through such lines (Intel LPSS I2C) may bind.
    #[cfg(target_arch = "x86_64")]
    pub(crate) fn irq_line(
        &self, pid: u64, bind: Option<(u32, u64, TryArc<crate::ipc::Notification>, u64)>, ack: bool,
    ) -> Result<(), crate::cap::CapError> {
        use crate::cap::CapError;
        // The function lock is held through the binding, so retirement (which clears the
        // owner under it, then unbinds) cannot leave a line behind.
        let functions = FUNCTIONS.lock();
        let function = &functions[self.index];
        if function.owner != pid || function.root.is_none() {
            return Err(CapError::Revoked);
        }
        if driver_class(function) != Some(DriverClass::LpssI2c) || function.quarantine.is_some() {
            return Err(CapError::Denied);
        }
        match bind {
            Some((gsi, mode, notification, bits)) => super::irq_line::bind(self.config, gsi, mode, notification, bits),
            None if ack => super::irq_line::ack(self.config),
            None => super::irq_line::unbind(self.config).then_some(()).ok_or(CapError::Denied),
        }
    }

    /// Bind table entry 0 of the function's MSI-X table (DOS-168). Every
    /// other entry is masked and stays masked: the driver cannot map the
    /// table, so only the kernel chooses where the function's messages go.
    /// Three steps, each under its own alias: mask the function and reserve
    /// the vector, program the table, then enable. Retirement between steps
    /// removes the reservation, and the last step then refuses to enable.
    fn bind_msix(
        &self, pid: u64, notification: TryArc<crate::ipc::Notification>, bits: u64,
    ) -> Result<(), crate::cap::CapError> {
        use crate::cap::CapError;
        use super::pci_irq::{Control, activate, reserve, unbind};
        let mut unverified = false;
        let mut no_msi = None;
        let reserved = with_pci_alias(self.config, AliasAccess::Immediate, || {
            let mut functions = FUNCTIONS.lock();
            let function = functions[self.index];
            if function.owner != pid || function.root.is_none() {
                return Err(CapError::Revoked);
            }
            if driver_class(&function).is_none() || function.quarantine.is_some() {
                return Err(CapError::Denied);
            }
            let mut read = |reg| read_ecam(self.config, reg as u64);
            let header = (read(0x0c) >> 16) as u8;
            let Some(cap) = conventional_capability(&mut read, header, 0x11).map_err(|_| CapError::Denied)? else {
                // Said after the lock: why a driver polls (the HP 17-ak0xx AHCI).
                no_msi = Some((function.segment, function.bus, function.device, function.function));
                return Err(CapError::Denied);
            };
            let (table, entries) = self.msix_table(&functions, &function).ok_or(CapError::Denied)?;
            let control = probe_config_halfword(cap + 2, None);
            if control == u16::MAX || control & MSIX_CONTROL_ENABLE != 0 {
                return Err(CapError::Denied);
            }
            if !disable_intx(probe_command) || !msix_off(cap + 2) {
                unverified = true;
                functions[self.index].quarantine = Some(Quarantine::Retirement);
                return Err(CapError::Denied);
            }
            let message = reserve(self.config, pid, Control::MsiX { control: cap + 2, entry: table },
                notification, bits)?;
            let message = super::irq_message(function.address(), message).ok_or(CapError::Denied)?;
            Ok((cap + 2, table, entries, message))
        }).map_err(|error| match error {
            ClaimError::Busy => CapError::Busy,
            ClaimError::ProbeMapping => CapError::NoMemory,
            _ => CapError::Denied,
        }).and_then(|result| result);
        let (control, table, entries, (address, data)) = match reserved {
            Ok(reserved) => reserved,
            Err(error) => {
                if unverified {
                    retire(|function| function.config == self.config && function.owner == pid);
                }
                if let Some((segment, bus, device, function)) = no_msi {
                    crate::println!("PCI: {segment:04x}:{bus:02x}:{device:02x}.{function} has no MSI or MSI-X capability (legacy interrupts only)");
                }
                return Err(error);
            }
        };
        // Program entry 0 while it and the function are masked, then
        // mask every other entry. Writes are checked by reading back.
        let (address, high) = halves(address);
        let programmed = msix_entries(table, 0..entries, AliasAccess::Immediate, |index, entry| {
            if index != 0 {
                entry.write(3, entry.read(3) | MSIX_VECTOR_MASKED);
                return entry.read(3) & MSIX_VECTOR_MASKED != 0;
            }
            entry.write(3, entry.read(3) | MSIX_VECTOR_MASKED);
            entry.write(0, address);
            entry.write(1, high);
            entry.write(2, u32::from(data));
            if entry.read(0) != address || entry.read(1) != high || entry.read(2) != u32::from(data) {
                return false;
            }
            entry.write(3, entry.read(3) & !MSIX_VECTOR_MASKED);
            entry.read(3) & MSIX_VECTOR_MASKED == 0
        });
        let enabled = programmed.and_then(|programmed| {
            with_pci_alias(self.config, AliasAccess::Immediate, || {
                let mut functions = FUNCTIONS.lock();
                let function = &mut functions[self.index];
                if function.owner != pid || function.root.is_none() || !activate(self.config) {
                    return Err(CapError::Revoked);
                }
                if !programmed {
                    unverified = true;
                } else {
                    let value = probe_config_halfword(control, None);
                    let enable = (value & !MSIX_FUNCTION_MASK) | MSIX_CONTROL_ENABLE;
                    let readback = probe_config_halfword(control, Some(enable));
                    unverified = readback == u16::MAX
                        || readback & (MSIX_CONTROL_ENABLE | MSIX_FUNCTION_MASK) != MSIX_CONTROL_ENABLE;
                }
                if unverified {
                    function.quarantine = Some(Quarantine::Retirement);
                    return Err(CapError::Denied);
                }
                Ok(())
            })
        });
        match enabled {
            Ok(Ok(())) => Ok(()),
            Ok(Err(error)) if !unverified => Err(error),
            Ok(Err(error)) => {
                retire(|function| function.config == self.config && function.owner == pid);
                Err(error)
            }
            Err(error) => {
                // The alias was busy: nothing was enabled. The function
                // stays masked with MSI-X off; free the vector for a retry.
                let _ = unbind(self.config);
                Err(match error {
                    ClaimError::Busy => CapError::Busy,
                    ClaimError::ProbeMapping => CapError::NoMemory,
                    _ => CapError::Denied,
                })
            }
        }
    }

    /// The physical address and entry count of the function's MSI-X table,
    /// checked like a register the kernel resets: inside a verified,
    /// decoded platform BAR on the bridge path, entries within one page each.
    fn msix_table(&self, functions: &[Function], function: &Function) -> Option<(u64, u16)> {
        let [table, _] = function.msix.ok().flatten()?;
        function.msix_pages?;
        let slot = usize::from(table.bar);
        let bar = function.bars.get(slot).copied().flatten()?;
        let length = table.end.checked_sub(table.start)?;
        let interval = bar.interval(table.start, length)?;
        let span = register_span(bar)?;
        if !interval.start.is_multiple_of(MSIX_ENTRY_SIZE) || !self.bar_matches(slot, bar)
            || !platform_mmio(span.start, span.end) || !bridge_path_contains(functions, function, bar)
        {
            return None;
        }
        let mut page = interval.start & !(PAGE_SIZE - 1);
        while page < interval.end {
            if crate::arch::paging::mapping(page + mm::hhdm_offset()).is_some() {
                return None;
            }
            page += PAGE_SIZE;
        }
        Some((interval.start, u16::try_from(length / MSIX_ENTRY_SIZE).ok()?))
    }

    pub fn read_config(&self, offset: u64) -> Option<u32> {
        if offset >= PAGE_SIZE || offset % 4 != 0 {
            return None;
        }
        let address = self.config + mm::hhdm_offset() + offset;
        // SAFETY: scan validated and mapped this entire function page
        // read-only and uncached. The offset is aligned and fits a dword.
        Some(u32::from_le(unsafe {
            core::ptr::without_provenance::<u32>(address as usize).read_volatile()
        }))
    }
}

/// The boot probe records exact sizes. An enabled function whose
/// resources could not be established prevents granting an ambiguous BAR.
#[cold]
#[inline(never)]
fn log_subpage_bars(found: &[Function]) {
    for f in found.iter().filter(|f| driver_class(f).is_some()) {
        for (slot, bar) in f.bars.iter().enumerate() {
            if let Some(bar) = bar.filter(|bar| bar.size < PAGE_SIZE) {
                crate::println!(
                    "PCI: {:04x}:{:02x}:{:02x}.{} BAR{slot} is {} bytes at {:#x}: a driver gets its whole page only if nothing else is in it",
                    f.segment, f.bus, f.device, f.function, bar.size, bar.base
                );
            }
        }
    }
}

/// DOS-176: the checks for a sub-page BAR's whole-page grant (see
/// `mmio_range_checked`). Not inlined: it is rare and cold.
#[inline(never)]
fn subpage_grant(
    functions: &[Function], function: &Function, slot: usize, bar: MemoryBar, offset: u64, len: u64,
) -> Result<core::ops::Range<u64>, (&'static str, Option<DenialDetail>)> {
    if offset != 0 || len != PAGE_SIZE {
        return Err(("a sub-page BAR is mapped only as its whole page", None));
    }
    let page = subpage_page(bar);
    let mut own = [function.bars[0], function.bars[1], function.bars[2], function.bars[3],
        function.bars[4], function.bars[5], function.rom];
    own[slot] = None;
    let whole = MemoryBar { base: page.start, size: PAGE_SIZE, prefetchable: bar.prefetchable };
    subpage_check(&page, &own, crate::limine::memmap(), || bridge_path_contains(functions, function, whole))
        .map_err(|(reason, detail)| (reason, Some(detail)))?;
    Ok(page)
}

/// The rules of `subpage_grant` without the platform lookups, so a test can
/// feed them a synthetic memory map. `own` is BAR0..BAR5 and the ROM (slot 6)
/// of the function, without the BAR being granted. The error names the rule
/// and what lies in the page (#308).
#[inline(never)]
fn subpage_check(
    page: &core::ops::Range<u64>, own: &[Option<MemoryBar>; 7], memmap: &[crate::limine::MemmapEntry],
    bridge_ok: impl FnOnce() -> bool,
) -> Result<(), (&'static str, DenialDetail)> {
    if let Some((slot, bar)) = own.iter().enumerate().find_map(|(slot, bar)| {
        bar.filter(|bar| bar.base < page.end && page.start < bar.base.saturating_add(bar.size)).map(|bar| (slot, bar))
    }) {
        return Err(("sub-page BAR shares its page with another BAR of this function",
            DenialDetail::bar(slot, bar)));
    }
    if let Some(entry) = memmap.iter().find(|entry| {
        entry.length != 0 && entry.base < page.end && page.start < entry.base.saturating_add(entry.length)
    }) {
        return Err(("sub-page BAR shares its page with firmware-described memory",
            DenialDetail::memmap(entry)));
    }
    if !bridge_ok() {
        return Err(("sub-page BAR's page is outside an upstream bridge window",
            DenialDetail { what: "page", start: page.start, end: page.end }));
    }
    Ok(())
}

/// What a denied MMIO page holds (DOS-176 follow-up, #308), so a boot log
/// from real hardware names the cause: a BAR or ROM (of this function, or of
/// the conflicting one), a firmware memory map entry, an MSI-X page, or the
/// page an upstream bridge does not forward.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct DenialDetail {
    what: &'static str,
    start: u64,
    end: u64,
}

const BAR_NAMES: [&str; 7] = ["BAR0", "BAR1", "BAR2", "BAR3", "BAR4", "BAR5", "ROM"];

impl DenialDetail {
    fn bar(slot: usize, bar: MemoryBar) -> Self {
        Self { what: BAR_NAMES[slot], start: bar.base, end: bar.base.saturating_add(bar.size) }
    }

    fn memmap(entry: &crate::limine::MemmapEntry) -> Self {
        const KINDS: [&str; 8] = ["memmap usable", "memmap reserved", "memmap ACPI reclaimable",
            "memmap ACPI NVS", "memmap bad memory", "memmap bootloader reclaimable",
            "memmap kernel and modules", "memmap framebuffer"];
        let what = KINDS.get(entry.kind as usize).copied().unwrap_or("memmap other");
        Self { what, start: entry.base, end: entry.base.saturating_add(entry.length) }
    }
}

/// A sub-page BAR a driver asked to map, for the log (#308).
#[derive(Clone, Copy)]
pub(crate) struct SubpageBar {
    address: (u16, u8, u8, u8),
    slot: u8,
    base: u64,
    size: u64,
}

/// The denial as one line of text: the rule, the conflicting function,
/// then what lies in the page.
struct DenialText<'a>(&'a MmioDenial);

impl core::fmt::Display for DenialText<'_> {
    fn fmt(&self, f: &mut core::fmt::Formatter<'_>) -> core::fmt::Result {
        f.write_str(self.0.reason)?;
        if let Some(MmioConflict { address: (s, b, d, func), .. }) = &self.0.conflict {
            write!(f, " {s:04x}:{b:02x}:{d:02x}.{func}")?;
        }
        if let Some(DenialDetail { what, start, end }) = self.0.detail {
            write!(f, " [{what} {start:#x}..{end:#x}]")?;
        }
        Ok(())
    }
}

/// Log a sub-page BAR's grant or denial (#308). Called by the map syscall
/// after it has released the capability and PCI locks.
#[cold]
#[inline(never)]
pub(crate) fn log_subpage(bar: &SubpageBar, denial: Option<&MmioDenial>) {
    let (s, b, d, f) = bar.address;
    let page = bar.base & !(PAGE_SIZE - 1);
    let slot = BAR_NAMES[bar.slot as usize];
    match denial {
        None => crate::println!(
            "PCI: {s:04x}:{b:02x}:{d:02x}.{f} {slot} ({} bytes at {:#x}) granted as page {page:#x}",
            bar.size, bar.base
        ),
        Some(denial) => crate::println!(
            "PCI: {s:04x}:{b:02x}:{d:02x}.{f} {slot} ({} bytes at {:#x}) page {page:#x} denied: {}",
            bar.size, bar.base, DenialText(denial)
        ),
    }
}

/// The boot USB probe's trace of a denied mapping.
#[cold]
#[inline(never)]
pub(crate) fn log_usb_denial(bar: u64, offset: u64, detail: &MmioDenial) {
    crate::println!("USB probe: BAR{bar} offset={offset:#x}: {}", DenialText(detail));
    if let Some(conflict) = &detail.conflict {
        let (segment, bus, device, function) = conflict.address;
        crate::println!(
            "USB probe: conflicting PCI function {segment:04x}:{bus:02x}:{device:02x}.{function} id={:04x}:{:04x} class={:06x}",
            conflict.vendor, conflict.product, conflict.class
        );
        if let Some(error) = conflict.inventory_error {
            crate::println!("USB probe: conflicting BAR inventory: {error:?}");
        }
    }
}

/// The page that holds a BAR smaller than a page (DOS-176). A BAR is
/// aligned to its power-of-two size, so it never crosses a page boundary.
/// The physical pages behind the kernel's own register accesses to `bar`
/// (handoff and reset). A BAR smaller than a page (a 2 KiB AHCI ABAR) lies
/// inside one page, since a BAR is aligned to its size; the platform checks
/// then apply to that whole page, while `xhci_register` still keeps every
/// access inside the BAR itself (DOS-181).
fn register_span(bar: MemoryBar) -> Option<core::ops::Range<u64>> {
    if bar.size < PAGE_SIZE {
        Some(subpage_page(bar))
    } else {
        Some(bar.base..bar.base.checked_add(bar.size)?)
    }
}

fn subpage_page(bar: MemoryBar) -> core::ops::Range<u64> {
    let start = bar.base & !(PAGE_SIZE - 1);
    start..start + PAGE_SIZE
}

#[cfg(feature = "selftest")]
fn shares_page(page: &core::ops::Range<u64>, mut bars: impl Iterator<Item = MemoryBar>) -> bool {
    bars.any(|bar| bar.base < page.end && page.start < bar.base.saturating_add(bar.size))
}

fn bar_conflicts(function: &Function, start: u64, end: u64) -> bool {
    if !function.inventory_complete {
        let address = function.config + mm::hhdm_offset() + 4;
        // SAFETY: enumeration validated this aligned ECAM command register.
        let command = unsafe {
            u16::from_le(core::ptr::without_provenance::<u16>(address as usize).read_volatile())
        };
        return command & 2 != 0;
    }
    conflicting_bar(function, start, end).is_some()
}

/// The first BAR (slot 6: ROM) of `function` inside `start..end`.
#[inline(never)]
fn conflicting_bar(function: &Function, start: u64, end: u64) -> Option<(usize, MemoryBar)> {
    function.bars.iter().chain(core::iter::once(&function.rom)).enumerate().find_map(|(slot, bar)| {
        bar.filter(|bar| start < bar.base + bar.size && bar.base < end).map(|bar| (slot, bar))
    })
}

pub(crate) struct MmioConflict {
    pub(crate) address: (u16, u8, u8, u8),
    pub(crate) vendor: u16,
    pub(crate) product: u16,
    pub(crate) class: u32,
    pub(crate) inventory_error: Option<ProbeError>,
}

pub(crate) struct MmioDenial {
    pub(crate) reason: &'static str,
    pub(crate) conflict: Option<MmioConflict>,
    /// What lies in the denied page, when a rule names it (#308).
    pub(crate) detail: Option<DenialDetail>,
    /// Set when the BAR is smaller than a page: the syscall logs the denial.
    pub(crate) subpage: Option<SubpageBar>,
}

pub(crate) static BOOT_USB_MMIO_TRACE: core::sync::atomic::AtomicBool =
    core::sync::atomic::AtomicBool::new(false);

impl Device {
    fn bar_matches(&self, slot: usize, measured: MemoryBar) -> bool {
        let reg = 0x10 + 4 * slot as u64;
        let Some(low) = self.read_config(reg) else { return false };
        if low & 1 != 0 || matches!(low & 6, 2 | 6) {
            return false;
        }
        let high = if low & 6 == 4 {
            if slot == 5 {
                return false;
            }
            let Some(high) = self.read_config(reg + 4) else { return false };
            u64::from(high) << 32
        } else {
            0
        };
        (high | u64::from(low & !15)) == measured.base
            && (low & 8 != 0) == measured.prefetchable
    }

    #[cfg(feature = "selftest")]
    fn mmio_range(
        &self, bar: u64, offset: u64, len: u64,
    ) -> Result<core::ops::Range<u64>, crate::cap::CapError> {
        self.mmio_range_checked(bar, offset, len).map(|(interval, _)| interval).map_err(|(error, _)| error)
    }

    /// The physical interval of a BAR mapping, and the BAR when it is
    /// smaller than a page (the caller logs that grant, #308).
    pub(crate) fn mmio_range_checked(
        &self, bar: u64, offset: u64, len: u64,
    ) -> Result<(core::ops::Range<u64>, Option<SubpageBar>), (crate::cap::CapError, MmioDenial)> {
        use crate::cap::CapError;
        let failure = |error, reason| (error, MmioDenial { reason, conflict: None, detail: None, subpage: None });
        if offset % PAGE_SIZE != 0 || len % PAGE_SIZE != 0
            || len / PAGE_SIZE > crate::process::TRUSTED_PAGES
        {
            return Err(failure(CapError::InvalidArgument, "invalid mapping alignment or length"));
        }
        // A BAR sizing transaction temporarily changes decode and BAR
        // contents. Never use that transient state to authorize a mapping.
        let _probe = PROBE_SLOT.try_lock().ok_or_else(|| failure(CapError::Busy, "BAR probe lock busy"))?;
        let functions = FUNCTIONS.lock();
        let function = &functions[self.index];
        // Only classes whose stop and reset the kernel performs itself
        // (`DriverClass`) get MMIO. The ABI is shared by future drivers.
        let deny = |reason| failure(CapError::Denied, reason);
        if !SCAN_COMPLETE.load(core::sync::atomic::Ordering::Acquire) {
            return Err(deny("PCI enumeration incomplete"));
        }
        if driver_class(function).is_none() || function.quarantine.is_some() {
            return Err(deny("controller class unsupported or quarantined"));
        }
        if !function.inventory_complete {
            return Err(deny("controller BAR inventory incomplete"));
        }
        if self.read_config(4).is_none_or(|command| command as u16 & COMMAND_MASTER != 0) {
            return Err(deny("bus mastering is enabled or command register unavailable"));
        }
        let slot = usize::try_from(bar)
            .map_err(|_| failure(CapError::InvalidArgument, "invalid BAR number"))?;
        let bar = function.bars.get(slot).copied().flatten()
            .ok_or_else(|| failure(CapError::InvalidArgument, "no measured memory BAR at this index"))?;
        // From here on a denial of a sub-page BAR carries the BAR for the log.
        let subpage = (bar.size < PAGE_SIZE).then_some(SubpageBar {
            address: (function.segment, function.bus, function.device, function.function),
            slot: slot as u8, base: bar.base, size: bar.size,
        });
        let deny_in = |reason, detail| (CapError::Denied, MmioDenial { reason, conflict: None, detail, subpage });
        let deny = |reason| deny_in(reason, None);
        if !self.bar_matches(slot, bar) {
            return Err(deny("BAR changed since boot inventory"));
        }
        if !bridge_path_contains(&functions, function, bar) {
            return Err(deny("BAR outside an upstream bridge window"));
        }
        let interval = if subpage.is_some() {
            // DOS-176: a BAR smaller than a page (a 2 KiB AHCI ABAR) is granted
            // as the one page that holds it, and only when nothing else lies in
            // the rest of that page: no other BAR or ROM of this function (other
            // functions are checked below for every mapping), no memory the
            // firmware describes, and the whole page inside the bridge windows.
            subpage_grant(&functions, function, slot, bar, offset, len)
                .map_err(|(reason, detail)| deny_in(reason, detail))?
        } else {
            bar.mmio_interval(offset, len)
                .map_err(|error| failure(error, "request outside the measured BAR"))?
        };
        let msix = match function.msix {
            Ok(None) => None,
            Ok(Some(_)) => Some(function.msix_pages.ok_or_else(|| deny("MSI-X page inventory unavailable"))?),
            Err(()) => return Err(deny("malformed MSI-X capability")),
        };
        // DOS-160: the whole BAR, not only the pages asked for, must stay
        // clear of what the firmware reserved.
        let span = register_span(bar).ok_or_else(|| deny("BAR end overflows"))?;
        if let Some(entry) = reserved_conflict(span.start, span.end, crate::limine::memmap()) {
            return Err(deny_in("BAR overlaps a firmware-reserved range", Some(DenialDetail::memmap(entry))));
        }
        if let Some(reason) = platform_mmio_denial(interval.start, interval.end) {
            return Err(deny(reason));
        }
        #[cfg(target_arch = "x86_64")]
        if kept_registers(function, slot).is_some_and(|kept| offset < kept.end && kept.start < offset + len) {
            return Err(deny("page shows the card's configuration"));
        }
        if let Some((start, end)) = msix.into_iter().flatten()
            .find(|&(start, end)| interval.start < end && start < interval.end)
        {
            return Err(deny_in("page contains MSI-X table or pending bits", Some(DenialDetail { what: "MSI-X page", start, end })));
        }
        if let Some((_, other)) = functions.iter().enumerate().find(|(index, other)|
            *index != self.index && bar_conflicts(other, interval.start, interval.end)
        ) {
            let address = (other.segment, other.bus, other.device, other.function);
            let (reason, detail) = if other.inventory_complete {
                ("overlaps another PCI function's BAR",
                    conflicting_bar(other, interval.start, interval.end)
                        .map(|(slot, bar)| DenialDetail::bar(slot, bar)))
            } else {
                ("another function has memory decode enabled and incomplete BAR inventory", None)
            };
            return Err((CapError::Denied, MmioDenial {
                reason, detail, subpage, conflict: Some(MmioConflict {
                    address, vendor: other.vendor, product: other.product, class: other.class,
                    inventory_error: other.inventory_error,
                }),
            }));
        }
        drop(functions);
        if interval.clone().step_by(PAGE_SIZE as usize).any(|phys| {
            crate::arch::paging::mapping(phys + mm::hhdm_offset()).is_some()
        }) {
            return Err(deny("physical page already mapped in the direct map"));
        }
        Ok((interval, subpage))
    }
}

impl Drop for Device {
    fn drop(&mut self) {
        FUNCTIONS.lock()[self.index].assigned = false;
    }
}

/// Values are stable: `sys_info` reports them (+ 1) in docs/ABI.md.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Quarantine {
    BarRestore = 0,
    Retirement = 1,
    IrqStorm = 2,
    PcieDrain = 3,
    DmaRetained = 4,
}

/// Values are stable: `sys_info` reports them (docs/ABI.md).
#[derive(Clone, Copy, Debug)]
pub enum ClaimError {
    NotFound = 0,
    Busy = 1,
    Unusable = 2,
    ProbeMapping = 3,
    Handoff = 4,
    NoMemory = 5,
}

/// What is missing in the protection of a card that a guest has, and the device in use that it can reach. Other lent cards of
/// its kind do not count: they all go to the one guest, which may let them reach each other.
#[cfg(target_arch = "x86_64")]
fn exposed(functions: &[Function], function: &Function) -> Option<(NotLent, Option<super::pci_dma::Address>)> {
    let neighbour = || functions.iter()
        .filter(|other| other.assigned && !(is_lent(other) && driver_class(other) == driver_class(function)))
        .map(Function::address)
        .find(|&other| super::iommu::together(function.address(), other));
    match super::iommu::shielded(function.address()) {
        Err(why) if why.reaches_all() => Some((why, None)),
        checked => neighbour().map(|other| (NotLent::Neighbour, Some(other))).or(checked.err().map(|why| (why, None))),
    }
}

/// The user wants no network card that is not fully shielded (`cards = "shielded"` in `toren/boot.conf`, `cards=shielded` on the boot line).
#[cfg(target_arch = "x86_64")]
pub static ONLY_SHIELDED: core::sync::atomic::AtomicBool = core::sync::atomic::AtomicBool::new(false);

/// With [`ONLY_SHIELDED`] a lent card and a device that it can reach are not in use at the same time: a function in use that
/// stands in the way of `function`.
#[cfg(target_arch = "x86_64")]
fn group_taken(functions: &[Function], function: &Function) -> Option<super::pci_dma::Address> {
    // A driver of Toren's own has another part of the card, which would be reset with it.
    if let Some(part) = functions.iter().find(|other| other.assigned && is_part_of(other, function)) {
        return Some(part.address());
    }
    if !only_shielded(function) {
        return None;
    }
    if is_lent(function) {
        // What else is missing is refused later.
        return exposed(functions, function)?.1;
    }
    functions.iter()
        .filter(|other| other.assigned && is_lent(other))
        .map(Function::address)
        .find(|&other| super::iommu::together(function.address(), other))
}

/// Are they two functions of one card, of which `card` is the one that draws? They are reset together, and reach each other.
#[cfg(target_arch = "x86_64")]
fn is_part_of(function: &Function, card: &Function) -> bool {
    (card.segment, card.bus, card.device) == (function.segment, function.bus, function.device)
        && card.function != function.function
        && driver_class(card) == Some(DriverClass::Graphics)
}

/// A graphics card that a guest may have, of which `function` is another part: its sound over HDMI or its USB-C. With a guest for the card
/// in the system they stay unused, also before the card is lent, if it can be lent. With a driver package only from the time that its
/// guest starts until it has failed: nobody knows whether the package is ever fetched.
#[cfg(target_arch = "x86_64")]
fn part_of_graphics(functions: &[Function], function: &Function) -> Option<super::pci_dma::Address> {
    #[cfg(feature = "hypervisor")]
    return functions.iter().filter(|card| is_part_of(function, card)).find(|card| match card.package {
        _ if card.assigned || card.quarantine.is_some() => true,
        // Also while its next guest is about to start.
        Some(package) => crate::virtual_guest::packages::runs(package),
        None => crate::virtual_guest::host::lends_graphics() && resets_itself(card.config).is_some() && super::iommu::shielded(card.address()).is_ok(),
    }).map(Function::address);
    #[cfg(not(feature = "hypervisor"))]
    {
        let _ = (functions, function);
        None
    }
}

pub fn claim(address: (u16, u8, u8, u8)) -> Result<TryArc<Device>, ClaimError> {
    let dma_pages = TryArc::new(core::sync::atomic::AtomicU64::new(0))
        .map_err(|_| ClaimError::NoMemory)?;
    let device = {
        let mut functions = FUNCTIONS.lock();
        let (index, function) = functions
            .iter_mut()
            .enumerate()
            .find(|(_, f)| (f.segment, f.bus, f.device, f.function) == address)
            .ok_or(ClaimError::NotFound)?;
        if function.quarantine.is_some() {
            return Err(ClaimError::Unusable);
        }
        if function.assigned {
            return Err(ClaimError::Busy);
        }
        #[cfg(target_arch = "x86_64")]
        let function = {
            let function = *function;
            if let Some(card) = part_of_graphics(&functions, &function) {
                drop(functions);
                let (s, b, d, f) = address;
                crate::println!("PCI: {s:04x}:{b:02x}:{d:02x}.{f} is not used: it is part of the graphics card at function {}", card.3);
                return Err(ClaimError::Unusable);
            }
            if let Some(other) = group_taken(&functions, &function) {
                drop(functions);
                let (s, b, d, f) = address;
                let (s2, b2, d2, f2) = other;
                crate::println!("PCI: {s:04x}:{b:02x}:{d:02x}.{f} is not given out: it can reach {s2:04x}:{b2:02x}:{d2:02x}.{f2}, which is in use");
                if is_lent(&function) {
                    note_driver(address, DriverNote::NotLent(NotLent::Neighbour, Some(other), None));
                }
                return Err(ClaimError::Unusable);
            }
            &mut functions[index]
        };
        function.assigned = true;
        Device {
            index,
            config: function.config,
            dma_pages,
        }
    };
    TryArc::new(device).map_err(|_| ClaimError::NoMemory)
}

/// Record a driver start result for `hwinfo`.
pub fn note_driver(address: (u16, u8, u8, u8), note: DriverNote) {
    if let Some(f) = FUNCTIONS.lock().iter_mut()
        .find(|f| (f.segment, f.bus, f.device, f.function) == address)
    {
        // It says more than that the assignment was refused.
        #[cfg(target_arch = "x86_64")]
        if matches!((f.note, note), (Some(DriverNote::NotLent(..)), DriverNote::Denied(_))) {
            return;
        }
        f.note = Some(note);
    }
}

/// A line about one function in the hardware log. Not under the registry's lock.
#[inline(never)]
fn hardware_step((segment, bus, device, function): (u16, u8, u8, u8), what: core::fmt::Arguments) {
    crate::hwlog!("PCI {segment:04x}:{bus:02x}:{device:02x}.{function}: {what}");
}

/// Mint a supervisor-owned root. Drivers only receive a derived grant.
pub fn assign(
    address: (u16, u8, u8, u8),
) -> Result<(TryArc<Device>, &'static Table, u32), ClaimError> {
    let start = super::monotonic_ns();
    #[cfg(target_arch = "x86_64")]
    if let Some(f) = FUNCTIONS.lock().iter_mut().find(|f| f.address() == address)
        && matches!(f.note, Some(DriverNote::NotLent(..)))
    {
        f.note = None;
    }
    let result = assign_root(address);
    let us = super::monotonic_ns().saturating_sub(start) / 1000;
    match &result {
        Ok(_) => hardware_step(address, format_args!("made ready for a driver in {us} us")),
        Err(error) => hardware_step(address, format_args!("not ready for a driver after {us} us: {error:?}")),
    }
    match &result {
        // A second request for a function in use says nothing about its driver.
        Err(ClaimError::Busy) => {}
        Err(error) => note_driver(address, DriverNote::Denied(*error)),
        Ok(_) => note_driver(address, DriverNote::Started),
    }
    result
}

/// UEFI on Arm (EDK2) gives every function its BARs, but turns off those it does not use
/// itself. Turn the function on, if each of its memory BARs is where one may be.
#[cfg(target_arch = "aarch64")]
fn memory_decode_on(function: &Function) -> Result<(), ClaimError> {
    if read_ecam(function.config, 4) as u16 & COMMAND_MEMORY != 0 {
        return Ok(());
    }
    let functions = FUNCTIONS.lock().clone();
    let sound = function.bars.iter().flatten().all(|&bar| {
        register_span(bar).is_some_and(|span| platform_mmio(span.start, span.end)) && bridge_path_contains(&functions, function, bar)
    });
    let on = sound
        && with_pci_alias(function.config, AliasAccess::START, || {
            let command = probe_command(None);
            command != u16::MAX && probe_command(Some(command | COMMAND_MEMORY)) & COMMAND_MEMORY != 0
        })?;
    if !on {
        crate::println!(
            "PCI: {:04x}:{:02x}:{:02x}.{} is off, and {}",
            function.segment, function.bus, function.device, function.function,
            if sound { "does not turn on" } else { "a BAR is not at a usable address" }
        );
        return Err(ClaimError::Handoff);
    }
    Ok(())
}

fn assign_root(
    address: (u16, u8, u8, u8),
) -> Result<(TryArc<Device>, &'static Table, u32), ClaimError> {
    let device = claim(address)?;
    let table = supervisor()?;
    let function = {
        let _probe = probe_slot(AliasAccess::START)?;
        FUNCTIONS.lock()[device.index]
    };
    if driver_class(&function).is_some() {
        wake(&device, &function)?;
        #[cfg(target_arch = "aarch64")]
        memory_decode_on(&function)?;
    }
    if function.class == XHCI_CLASS {
        let prepared = function.bars[0].filter(|&bar| device.bar_matches(0, bar))
            .ok_or(ClaimError::Handoff)
            .and_then(|bar| {
                prepare_xhci(&function)?;
                if device.bar_matches(0, bar) { Ok(()) } else { Err(ClaimError::Handoff) }
            });
        if let Err(error) = prepared {
            crate::println!(
                "PCI: {:04x}:{:02x}:{:02x}.{} xHCI assignment denied: {:?}",
                function.segment, function.bus, function.device, function.function, error
            );
            return Err(error);
        }
    }
    if driver_class(&function) == Some(DriverClass::VirtioBlock)
        && let Err(error) = prepare_virtio(&device, &function)
    {
        crate::println!(
            "PCI: {:04x}:{:02x}:{:02x}.{} virtio assignment denied: {:?}",
            function.segment, function.bus, function.device, function.function, error
        );
        return Err(error);
    }
    if driver_class(&function) == Some(DriverClass::Ahci)
        && let Err(error) = prepare_ahci(&device, &function)
    {
        crate::println!(
            "PCI: {:04x}:{:02x}:{:02x}.{} AHCI assignment denied: {:?}",
            function.segment, function.bus, function.device, function.function, error
        );
        return Err(error);
    }
    if driver_class(&function) == Some(DriverClass::Sdhci)
        && let Err(error) = prepare_sdhci(&device, &function)
    {
        crate::println!(
            "PCI: {:04x}:{:02x}:{:02x}.{} SD assignment denied: {:?}",
            function.segment, function.bus, function.device, function.function, error
        );
        return Err(error);
    }
    if driver_class(&function) == Some(DriverClass::Gem)
        && let Err(error) = prepare_gem(&device, &function)
    {
        crate::println!(
            "PCI: {:04x}:{:02x}:{:02x}.{} Ethernet assignment denied: {:?}",
            function.segment, function.bus, function.device, function.function, error
        );
        return Err(error);
    }
    if driver_class(&function) == Some(DriverClass::LpssI2c)
        && let Err(error) = prepare_lpss(&device, &function)
    {
        crate::println!(
            "PCI: {:04x}:{:02x}:{:02x}.{} I2C assignment denied: {:?}",
            function.segment, function.bus, function.device, function.function, error
        );
        return Err(error);
    }
    if driver_class(&function) == Some(DriverClass::Nvme)
        && let Err(error) = prepare_nvme(&device, &function)
    {
        crate::println!(
            "PCI: {:04x}:{:02x}:{:02x}.{} NVMe assignment denied: {:?}",
            function.segment, function.bus, function.device, function.function, error
        );
        return Err(error);
    }
    #[cfg(target_arch = "x86_64")]
    if is_lent(&function)
        && let Err((reason, step, why)) = prepare_lent(&function)
    {
        note_driver(address, DriverNote::NotLent(reason, None, step));
        hardware_step(address, format_args!("not lent to a virtual machine: {why}"));
        crate::println!(
            "PCI: {:04x}:{:02x}:{:02x}.{} not lent to a virtual machine: {why}",
            function.segment, function.bus, function.device, function.function
        );
        return Err(ClaimError::Handoff);
    }
    let root = table
        .insert_root(
            Object::PciDevice(device.clone()),
            device.driver_rights() | rights::REVOKE,
            0,
        )
        .map_err(|_| ClaimError::NoMemory)?;
    // Route only once a supervisor root exists. Before publishing the root,
    // no driver can access the controller and the assignment is exclusive.
    if function.class == XHCI_CLASS
        && let Err(error) = route_shared_xhci_ports(&function, true, AliasAccess::START)
    {
        let _ = table.close(root);
        return Err(error);
    }
    FUNCTIONS.lock()[device.index].root = Some(root);
    Ok((device, table, root))
}

/// The registers that a reset changes: the function's command and status, cache line, base addresses and ROM, both
/// PCI Express controls, its MSI-X, and then the port's bridge control and link.
#[cfg(target_arch = "x86_64")]
fn lent_registers(function: &Function, reset: Reset) -> [u32; 14] {
    let read = |config: u64, at: usize| read_ecam(config, at as u64);
    let capability = |config, header: u8, id, at| {
        conventional_capability(&mut |at| read(config, at), header, id).ok().flatten().map_or(0, |cap| read(config, cap + at))
    };
    let own = [4, 0x0c, 0x10, 0x14, 0x18, 0x1c, 0x20, 0x24, 0x30, reset.control, reset.control + 8].map(|at| read(function.config, at));
    let mut all = [0; 14];
    all[..11].copy_from_slice(&own);
    all[11] = capability(function.config, (own[1] >> 16) as u8, 0x11, 0);
    if let Some(port) = reset.port {
        all[12] = read(port, 0x3c);
        all[13] = capability(port, 1, 0x10, 0x10);
    }
    all
}

/// A network card for a virtual machine, which gets it reset and quiet.
#[cfg(target_arch = "x86_64")]
#[inline(never)]
fn prepare_lent(function: &Function) -> Result<(), (NotLent, Option<Step>, &'static str)> {
    let failed = |step: Step| (NotLent::Failed, Some(step), step.text());
    if only_shielded(function) {
        super::iommu::shielded(function.address()).map_err(|why| (why, None, why.text()))?;
    }
    let mut read = |reg| read_ecam(function.config, reg as u64);
    let header = (read(0x0c) >> 16) as u8;
    let mut has = |id| conventional_capability(&mut read, header, id).is_ok_and(|at| at.is_some());
    // What Linux sees is MSI. A driver sets a card up in another way for MSI-X.
    if !has(0x05) {
        return Err((NotLent::NoMessages, None, "it has no MSI"));
    }
    if is_sound(function) {
        stop_sound(function).map_err(failed)?;
        return prepare_coherent_dma(function.config).map_err(|_| failed(Step::NoSnoop));
    }
    let reset = way_to_reset(function).ok_or((NotLent::NoReset, None, "it is not a PCI Express card"))?;
    disable_bus_master(function.config, AliasAccess::START).map_err(|_| failed(Step::Stop))?;
    let before = lent_registers(function, reset);
    // What a report from a real computer has to tell: the same registers, before and after, and with the times of the two
    // lines how long the reset took.
    hardware_step(function.address(), format_args!("before the reset: {before:08x?}"));
    let result = reset_function(function.config, reset);
    let after = lent_registers(function, reset);
    hardware_step(function.address(), format_args!("after the reset: {after:08x?}"));
    result.map_err(failed)?;
    prepare_coherent_dma(function.config).map_err(|_| failed(Step::NoSnoop))?;
    let on = with_pci_alias(function.config, AliasAccess::START, || {
        // The link's power saving (ASPM) goes off: the driver restarts the card's inside, which must not happen while the link
        // sleeps, and cannot reach this register itself.
        if is_broadcom_wifi(function) {
            let link = reset.control + 8;
            probe_config_halfword(link, Some(probe_config_halfword(link, None) & !3));
        }
        probe_command(Some(probe_command(None) | COMMAND_MEMORY)) & COMMAND_MEMORY != 0
    });
    if matches!(on, Ok(true)) { Ok(()) } else { Err(failed(Step::MemoryOff)) }
}

/// What is missing in the protection of a card that a guest has, and a device in use that it can reach.
#[cfg(all(feature = "hypervisor", target_arch = "x86_64"))]
pub(crate) fn exposure(address: (u16, u8, u8, u8)) -> Option<(NotLent, Option<(u16, u8, u8, u8)>)> {
    let functions = FUNCTIONS.lock();
    exposed(&functions, functions.iter().find(|function| function.address() == address)?)
}

/// The network cards that a guest has or could have.
#[cfg(all(feature = "hypervisor", target_arch = "x86_64"))]
#[derive(Clone, Copy)]
pub(crate) struct NetworkCards {
    /// A guest has one that is not fully shielded, or had it and nothing confirmed that it let go of the guest's memory.
    pub exposed: bool,
    /// One is not lent only because it is not fully shielded.
    pub left_out: bool,
}

#[cfg(all(feature = "hypervisor", target_arch = "x86_64"))]
pub(crate) fn network_cards() -> NetworkCards {
    let functions = FUNCTIONS.lock();
    let cards = || functions.iter().filter(|function| driver_class(function) == Some(DriverClass::Lent));
    NetworkCards {
        exposed: cards().any(|card| (card.assigned || card.quarantine.is_some()) && exposed(&functions, card).is_some()),
        left_out: cards().any(|card| {
            !card.assigned && card.quarantine.is_none()
                && matches!(card.note, Some(DriverNote::NotLent(NotLent::NoIommu | NotLent::PastIommu | NotLent::InterruptsUnchecked | NotLent::Neighbour, ..)))
        }),
    }
}

/// What the installer has to tell the user: is there a network card that a guest can have, without everything that should
/// shield it? `true`: it then reaches all memory.
#[cfg(all(feature = "hypervisor", target_arch = "x86_64"))]
pub(crate) fn exposed_card() -> Option<bool> {
    let functions = FUNCTIONS.lock();
    functions.iter().filter(|function| driver_class(function) == Some(DriverClass::Lent))
        .filter_map(|function| exposed(&functions, function))
        .map(|(why, _)| why.reaches_all())
        .max()
}

/// What a guest is for.
#[cfg(all(feature = "hypervisor", target_arch = "x86_64"))]
#[derive(Clone, Copy, PartialEq, Eq)]
pub(crate) enum Purpose {
    Network,
    Sound,
    Graphics,
}

/// The cards that could be lent to the virtual machine for `purpose`: to that of the system, or to that of a driver package.
#[cfg(all(feature = "hypervisor", target_arch = "x86_64"))]
pub(crate) fn cards_for_guests(purpose: Purpose, package: Option<u8>) -> Vec<(u16, u8, u8, u8)> {
    let class = match purpose {
        Purpose::Network => DriverClass::Lent,
        Purpose::Sound => DriverClass::Sound,
        Purpose::Graphics => DriverClass::Graphics,
    };
    FUNCTIONS.lock().iter().filter(|function| driver_class(function) == Some(class) && function.package == package).map(Function::address).collect()
}

/// The case `driver_vm_refused`: is a wired card there, and why did no guest get it?
#[cfg(all(feature = "hypervisor", feature = "test-cases", target_arch = "x86_64"))]
pub(crate) fn refusal() -> Option<(NotLent, Option<(u16, u8, u8, u8)>)> {
    FUNCTIONS.lock().iter().filter(|function| is_lent(function)).find_map(|function| match function.note {
        Some(DriverNote::NotLent(why, other, _)) if !function.assigned => Some((why, other)),
        _ => None,
    })
}

/// The USB controller, for the same case: a device with a driver of Toren's own.
#[cfg(all(feature = "hypervisor", feature = "test-cases", target_arch = "x86_64"))]
pub(crate) fn usb_controller() -> Option<(u16, u8, u8, u8)> {
    FUNCTIONS.lock().iter().find(|function| function.class == XHCI_CLASS).map(Function::address)
}

/// A lent card may reach its guest's memory.
#[cfg(all(feature = "hypervisor", feature = "test-cases", target_arch = "x86_64"))]
pub(crate) fn lent_card_runs() -> bool {
    FUNCTIONS.lock().iter().any(|function| is_lent(function) && function.root.is_some() && read_ecam(function.config, 4) as u16 & COMMAND_MASTER != 0)
}

fn returns_usb_ports(function: &Function) -> bool {
    function.class == XHCI_CLASS
        && super::pci_xhci::intel_ports_return_to_ehci(function.vendor, function.product)
}

fn usb_port_returns_pending() -> bool {
    FUNCTIONS.lock().iter().any(|function| function.returning_usb_ports)
}

fn wait_for_usb_port_returns(
    mut pending: impl FnMut() -> bool,
    mut now: impl FnMut() -> u64,
    mut wait: impl FnMut(),
) -> bool {
    const TIMEOUT_NS: u64 = 3_000_000_000;
    let deadline = now().saturating_add(TIMEOUT_NS);
    while pending() {
        if now() >= deadline {
            return false;
        }
        wait();
    }
    true
}

/// Retirement workers (`pci-drain`) that have not finished yet.
static RETIRE_WORKERS: core::sync::atomic::AtomicUsize = core::sync::atomic::AtomicUsize::new(0);

/// A retirement worker is still resetting a controller or reclaiming its DMA
/// (DOS-201). With the ended driver's last thread gone (its synchronous part of
/// `retire` runs in that thread, `process_gone`), false means that retirement is
/// finished and the PCI register window is free of it.
pub fn retirement_pending() -> bool {
    RETIRE_WORKERS.load(core::sync::atomic::Ordering::Acquire) != 0
}

/// Before power-off or restart: retire every live driver assignment, so no
/// device does DMA or raises interrupts any more, and wait for the
/// retirement workers. On controllers affected by the Intel reboot erratum
/// this also returns the USB ports to EHCI (DOS-124). The driver processes
/// keep running without their device; their next access faults.
pub(super) fn stop_drivers() {
    assert!(crate::sched::started() && super::interrupts_enabled(),
        "driver shutdown requires scheduler thread context with interrupts enabled");
    crate::sync::assert_may_schedule();
    let mut stopped = 0;
    while retire(|_| true) {
        stopped += 1;
    }
    crate::println!("Drivers: {stopped} device(s) stopped");
    let pending = || usb_port_returns_pending() || RETIRE_WORKERS.load(core::sync::atomic::Ordering::Acquire) != 0;
    if !wait_for_usb_port_returns(pending, super::monotonic_ns, || crate::sched::sleep_ms(1)) {
        crate::println!("PCI warning: timed out waiting for drivers to stop before power-off");
    }
}

/// Stop an assigned controller during retirement. Not inlined: `retire` is
/// instantiated once per caller.
#[inline(never)]
fn halt_assigned(class: DriverClass, device: &Device, function: &Function, access: AliasAccess) -> bool {
    match class {
        DriverClass::Xhci => stop_assigned_xhci(device, function, access).is_ok(),
        DriverClass::VirtioBlock => reset_virtio(Some(device), function, access).is_ok(),
        DriverClass::Ahci => function.bars[super::pci_ahci::ABAR]
            .is_some_and(|bar| device.bar_matches(super::pci_ahci::ABAR, bar))
            && reset_ahci(function, access, &mut || {
                // Service broadcasts even when this teardown came from a fault.
                super::smp_poll();
                core::hint::spin_loop();
            }).is_ok(),
        DriverClass::Nvme => function.bars[super::pci_nvme::BAR]
            .is_some_and(|bar| device.bar_matches(super::pci_nvme::BAR, bar))
            && disable_nvme(function, access, &mut || {
                super::smp_poll();
                core::hint::spin_loop();
            }, true).is_ok(),
        DriverClass::Sdhci => function.bars[super::pci_sdhci::BAR]
            .is_some_and(|bar| device.bar_matches(super::pci_sdhci::BAR, bar))
            && reset_sdhci(function, access, &mut || {
                super::smp_poll();
                core::hint::spin_loop();
            }).is_ok(),
        DriverClass::Gem => function.bars[super::pci_gem::BAR]
            .is_some_and(|bar| device.bar_matches(super::pci_gem::BAR, bar))
            && stop_gem(function, access, &mut || {
                super::smp_poll();
                core::hint::spin_loop();
            }).is_ok(),
        DriverClass::LpssI2c => function.bars[super::pci_lpss::BAR]
            .is_some_and(|bar| device.bar_matches(super::pci_lpss::BAR, bar))
            && stop_lpss(false, function, access, &mut || {
                super::smp_poll();
                core::hint::spin_loop();
            }).is_ok(),
        // The kernel does not know how. It is always reset, once its accesses have been turned off.
        #[cfg(target_arch = "x86_64")]
        DriverClass::Lent | DriverClass::Graphics => true,
        // Its reset comes afterwards, and is what decides.
        #[cfg(target_arch = "x86_64")]
        DriverClass::Sound => {
            if let Some(span) = function.bars[0].and_then(register_span) {
                quiet_streams(span.start);
            }
            true
        }
    }
}

/// The PCI Express Device Control register of a function that can reset itself (Function Level Reset).
fn resets_itself(config: u64) -> Option<usize> {
    const CAPABLE: u32 = 1 << 28;
    let control = pcie_device_control(|reg| read_ecam(config, reg as u64)).ok()??;
    let can = read_ecam(config, control as u64 - 4);
    (can != u32::MAX && can & CAPABLE != 0).then_some(control)
}

/// How a function can be reset: by itself with its Device Control register, or by the port above. A card for a virtual
/// machine may ignore its port, or have none of its own. It is then only stopped ([`stop_card`]). `chip` is what
/// it can do itself.
#[derive(Clone, Copy)]
struct Reset {
    control: usize,
    itself: bool,
    port: Option<u64>,
    chip: Option<Chip>,
}

/// A page of registers with which a card can be restarted by its own rules.
#[cfg_attr(not(target_arch = "x86_64"), allow(dead_code))]
#[derive(Clone, Copy)]
enum Chip {
    Realtek(u64),
    Sound(u64),
}

/// A card for a virtual machine that cannot reset itself is reset through its port, if nothing else is behind that.
/// The caller does not hold the lock on [`FUNCTIONS`].
fn way_to_reset(function: &Function) -> Option<Reset> {
    if let Some(control) = resets_itself(function.config) {
        return Some(Reset { control, itself: true, port: None, chip: None });
    }
    #[cfg(target_arch = "x86_64")]
    if driver_class(function) == Some(DriverClass::Lent) {
        let control = pcie_device_control(|reg| read_ecam(function.config, reg as u64)).ok()??;
        return Some(Reset { control, itself: false, port: port_alone(function), chip: realtek_registers(function) });
    }
    None
}

/// The page of registers of the Realtek cards that [`restart_chip`] knows.
#[cfg(target_arch = "x86_64")]
fn realtek_registers(function: &Function) -> Option<Chip> {
    let bar = function.bars[2].filter(|_| (function.vendor, function.product) == (0x10ec, 0x8168))?;
    let span = register_span(bar)?;
    (span.start.is_multiple_of(PAGE_SIZE) && span.end - span.start == PAGE_SIZE).then_some(Chip::Realtek(span.start))
}

/// Leave a sound controller stopped, whatever its driver did, and set it to see what is in the CPU's caches. Few of them have
/// a reset that PCI knows. Its own stops every stream, and stays on until the next driver ends it.
///
/// The guest does not reach the configuration, so the maker's switches for the caches are set here. Where they are is from
/// the behaviour of Linux's driver: Intel's bit 11 at 0x78 lets accesses pass by the caches, AMD's three bits at 0x42 are 2
/// when they do not. The three at Intel's 0x44 choose a
/// traffic class, and only 0 plays cleanly everywhere.
#[cfg(target_arch = "x86_64")]
fn stop_sound(function: &Function) -> Result<(), Step> {
    let config = function.config;
    let registers = function.bars[0].and_then(register_span).map(|span| span.start)
        .filter(|start| start.is_multiple_of(PAGE_SIZE)).ok_or(Step::Damaged)?;
    quiet_streams(registers);
    stop_card(config, Some(Chip::Sound(registers)))?;
    let switches: &[(usize, u16, u16)] = if function.vendor == 0x8086 { &[(0x44, 7, 0), (0x78, 1 << 11, 0)] } else { &[(0x42, 7, 2)] };
    let seen = with_pci_alias(config, AliasAccess::Wait(RETIRE_ALIAS_TIMEOUT_NS), || {
        switches.iter().all(|&(at, bits, value)| {
            let now = probe_config_halfword(at, None);
            probe_config_halfword(at, Some(now & !bits | value)) & bits == value
        })
    });
    if matches!(seen, Ok(true)) { Ok(()) } else { Err(Step::NoSnoop) }
}

/// Stop a card that no reset reaches: no accesses to memory and no interrupts. Everything else in it stays, also what a
/// guest has loaded into it, until the computer is switched off (accepted in ADR-0067). So the IOMMU has to say that the
/// card reaches no memory any more ([`detached`]).
#[cfg(target_arch = "x86_64")]
fn stop_card(config: u64, chip: Option<Chip>) -> Result<(), Step> {
    // Its messages go off here, which a reset does otherwise. MSI-X does later, for every card.
    let header = (read_ecam(config, 0x0c) >> 16) as u8;
    let msi = conventional_capability(&mut |at| read_ecam(config, at as u64), header, 0x05).map_err(|()| Step::Damaged)?;
    let stopped = with_pci_alias(config, AliasAccess::Wait(RETIRE_ALIAS_TIMEOUT_NS), || {
        let quiet = msi.is_none_or(|at| {
            let control = probe_config_halfword(at + 2, None);
            probe_config_halfword(at + 2, Some(control & !MSI_ENABLE)) & MSI_ENABLE == 0
        });
        let command = probe_command(Some(probe_command(None) & !COMMAND_MASTER | COMMAND_INTX_DISABLE | COMMAND_MEMORY));
        quiet && command != u16::MAX && command & (COMMAND_MASTER | COMMAND_MEMORY) == COMMAND_MEMORY
    });
    if !matches!(stopped, Ok(true)) {
        return Err(Step::Unwritable);
    }
    match chip {
        Some(Chip::Realtek(registers)) => restart_chip(registers)?,
        Some(Chip::Sound(registers)) => stop_streams(registers)?,
        None => {}
    }
    #[cfg(feature = "test-cases")]
    ONLY_STOPPED.fetch_add(1, core::sync::atomic::Ordering::AcqRel);
    crate::hwlog!("PCI card {:08x}: no reset reaches it, so it was only stopped", read_ecam(config, 0));
    Ok(())
}

/// A Realtek card's own command, which stops the engines that send and receive. It clears less than a reset.
///
/// RTL8111B/RTL8168B Registers, sections 2.4 (Command, 0x37), 2.6 and 2.7 (Interrupt Mask and Status, 0x3c and 0x3e).
#[cfg(target_arch = "x86_64")]
fn restart_chip(registers: u64) -> Result<(), Step> {
    const COMMAND: usize = 0x37;
    const RESET: u8 = 1 << 4;
    const RECEIVE: u8 = 1 << 3;
    const SEND: u8 = 1 << 2;
    let access = AliasAccess::Wait(RETIRE_ALIAS_TIMEOUT_NS);
    let chip = |write: Option<u8>| {
        with_pci_alias(registers, access, || {
            let register = core::ptr::without_provenance_mut::<u8>(PROBE_VA as usize + COMMAND);
            // SAFETY: the card's page of registers is behind the alias, and nobody else uses the card.
            unsafe {
                if let Some(value) = write {
                    register.write_volatile(value);
                }
                register.read_volatile()
            }
        })
        .map_err(|_| Step::Unwritable)
    };
    with_pci_alias(registers, access, || probe_config_halfword(0x3c, Some(0))).map_err(|_| Step::Unwritable)?;
    chip(Some(RESET))?;
    for _ in 0..10 {
        crate::sched::sleep_ms(10);
        // The card clears the bit when it is done. A card that is gone reads as all ones.
        if chip(None)? & (RESET | RECEIVE | SEND) == 0 {
            with_pci_alias(registers, access, || probe_config_halfword(0x3e, Some(u16::MAX))).map_err(|_| Step::Unwritable)?;
            return Ok(());
        }
    }
    Err(Step::ChipKept)
}

/// Stop a sound controller's streams, command rings and position reports, while it may still read memory. They have to stand
/// still before its reset. An Asus GL753VD whose stream ran into both that and the end of its accesses went on asking for
/// address 0 afterwards, and the IOMMU stopped those reads.
///
/// Intel High Definition Audio Specification 1.0a, chapter 3.3 (registers), and 3.3.7 for the order.
#[cfg(target_arch = "x86_64")]
fn quiet_streams(registers: u64) {
    const CAPABILITIES: usize = 0x00;
    const CONTROL: usize = 0x08;
    const INTERRUPTS: usize = 0x20;
    const COMMANDS: usize = 0x4c;
    const ANSWERS: usize = 0x5c;
    const POSITIONS: usize = 0x70;
    const STREAMS: usize = 0x80;
    const RUNS: u8 = 1 << 1;
    /// The specification gives a stream 40 microseconds.
    const PATIENCE_NS: u64 = 2_000_000;
    let quiet = with_pci_alias(registers, AliasAccess::Wait(RETIRE_ALIAS_TIMEOUT_NS), || {
        let word = |at: usize| core::ptr::without_provenance_mut::<u32>(PROBE_VA as usize + at);
        let byte = |at: usize| core::ptr::without_provenance_mut::<u8>(PROBE_VA as usize + at);
        // SAFETY: the controller's first page of registers is behind the alias, which is held, and nobody else uses the
        // controller. The last of at most 61 streams ends at 0x820.
        unsafe {
            let control = word(CONTROL).read_volatile();
            // In reset already, or gone.
            if control & 1 == 0 || control == u32::MAX {
                return true;
            }
            let has = word(CAPABILITIES).read_volatile() as usize;
            let streams = (has >> 12 & 0xf) + (has >> 8 & 0xf) + (has >> 3 & 0x1f);
            let engines = || [COMMANDS, ANSWERS].into_iter().chain((0..streams).map(|at| STREAMS + at * 0x20));
            word(INTERRUPTS).write_volatile(0);
            for at in engines() {
                byte(at).write_volatile(byte(at).read_volatile() & !RUNS);
            }
            word(POSITIONS).write_volatile(0);
            let deadline = super::monotonic_ns().saturating_add(PATIENCE_NS);
            while engines().any(|at| byte(at).read_volatile() & RUNS != 0) {
                if super::monotonic_ns() >= deadline {
                    return false;
                }
                super::smp_poll();
                core::hint::spin_loop();
            }
            true
        }
    });
    if !matches!(quiet, Ok(true)) {
        crate::hwlog!("PCI: a sound controller's streams did not stop by themselves");
    }
}

/// A sound controller's own reset: Global Control (0x08), bit 0, as 0. Every stream has then stopped.
///
/// Intel High Definition Audio Specification 1.0a, sections 3.3.7 and 4.2.2.
#[cfg(target_arch = "x86_64")]
fn stop_streams(registers: u64) -> Result<(), Step> {
    const CONTROL: usize = 0x08;
    const RUNS: u32 = 1;
    let access = AliasAccess::Wait(RETIRE_ALIAS_TIMEOUT_NS);
    let control = |stop: bool| {
        with_pci_alias(registers, access, || {
            let register = core::ptr::without_provenance_mut::<u32>(PROBE_VA as usize + CONTROL);
            // SAFETY: the controller's first page of registers is behind the alias, and nobody else uses the controller.
            unsafe {
                if stop {
                    register.write_volatile(register.read_volatile() & !RUNS);
                }
                register.read_volatile()
            }
        })
        .map_err(|_| Step::Unwritable)
    };
    control(true)?;
    for _ in 0..10 {
        // A controller that is gone reads as all ones.
        if control(false)? & RUNS == 0 {
            return Ok(());
        }
        crate::sched::sleep_ms(10);
    }
    Err(Step::ChipKept)
}

/// The configuration of the PCI Express port that leads to the function and to nothing else.
#[cfg(target_arch = "x86_64")]
fn port_alone(function: &Function) -> Option<u64> {
    port_to(function, false)
}

/// The same, or with `card` the port that leads to nothing but the function and the others of the same card.
#[cfg(target_arch = "x86_64")]
fn port_to(function: &Function, card: bool) -> Option<u64> {
    let functions = FUNCTIONS.lock();
    let port = functions.iter().find(|port| {
        let read = |at| read_ecam(port.config, at);
        port.segment == function.segment && port.bus < function.bus
            && (read(0x0c) >> 16) & 0x7f == 1 && (read(0x18) >> 8) as u8 == function.bus
    })?;
    let mut read = |at: usize| read_ecam(port.config, at as u64);
    let at = conventional_capability(&mut read, 1, 0x10).ok()??;
    // A root port, or one of a switch that leads down.
    let leads_down = matches!(read(at) >> 20 & 0xf, 4 | 6);
    let last = (read(0x18) >> 16) as u8;
    let others = functions.iter().any(|other| {
        other.segment == function.segment && (function.bus..=last).contains(&other.bus) && other.address() != function.address()
            && !(card && (other.bus, other.device) == (function.bus, function.device))
    });
    (leads_down && last >= function.bus && !others).then_some(port.config)
}

/// The case `driver_vm_lend`: the lent cards' ports reset nothing, as on real computers whose card keeps every register.
#[cfg(all(feature = "test-cases", target_arch = "x86_64"))]
static DEAF_CARDS: core::sync::atomic::AtomicBool = core::sync::atomic::AtomicBool::new(false);
/// How often a card was only stopped, for the same case.
#[cfg(all(feature = "test-cases", target_arch = "x86_64"))]
static ONLY_STOPPED: core::sync::atomic::AtomicUsize = core::sync::atomic::AtomicUsize::new(0);

/// From now on no port resets a lent card. False if none would have.
#[cfg(all(feature = "hypervisor", feature = "test-cases", target_arch = "x86_64"))]
pub(crate) fn make_cards_deaf() -> bool {
    let cards: Vec<Function> = FUNCTIONS.lock().iter().filter(|function| is_lent(function)).copied().collect();
    let by_port = cards.iter().any(|card| way_to_reset(card).is_some_and(|reset| reset.port.is_some()));
    DEAF_CARDS.store(by_port, core::sync::atomic::Ordering::Release);
    by_port
}

#[cfg(all(feature = "hypervisor", feature = "test-cases", target_arch = "x86_64"))]
pub(crate) fn cards_only_stopped() -> usize {
    ONLY_STOPPED.load(core::sync::atomic::Ordering::Acquire)
}

/// Reset what is behind a port and wait until it may be asked something: 100 ms after the link is up.
#[cfg(target_arch = "x86_64")]
fn reset_link(port: u64) -> Result<(), Step> {
    const BRIDGE_CONTROL: usize = 0x3e;
    const BUS_RESET: u16 = 1 << 6;
    #[cfg(feature = "test-cases")]
    if DEAF_CARDS.load(core::sync::atomic::Ordering::Acquire) {
        return Ok(());
    }
    let access = AliasAccess::Wait(RETIRE_ALIAS_TIMEOUT_NS);
    let mut read = |at: usize| read_ecam(port, at as u64);
    let at = conventional_capability(&mut read, 1, 0x10).ok().flatten().ok_or(Step::PortDamaged)?;
    // Link Capabilities and Link Status: whether the port says that the link is up, and that it is. A port that did
    // not say so before is not asked after (as in QEMU).
    let up = || read_ecam(port, at as u64 + 0x10) & 1 << 29 != 0;
    let tells = read(at + 0x0c) & 1 << 20 != 0 && up();
    let set = |on: bool| {
        with_pci_alias(port, access, || {
            let control = probe_config_halfword(BRIDGE_CONTROL, None) & !BUS_RESET;
            let wanted = if on { control | BUS_RESET } else { control };
            probe_config_halfword(BRIDGE_CONTROL, Some(wanted)) == wanted
        })
    };
    let began = set(true);
    // At least 1 ms.
    crate::sched::sleep_ms(2);
    // The port must not stay in reset because someone else had the mapping for a while.
    let ended = (0..3).any(|_| matches!(set(false), Ok(true)));
    if !ended || !matches!(began, Ok(true)) {
        return Err(Step::PortUnwritable);
    }
    let mut waited = 0;
    while tells && !up() {
        if waited == 1_000 {
            return Err(Step::LinkDown);
        }
        crate::sched::sleep_ms(10);
        waited += 10;
    }
    crate::sched::sleep_ms(100);
    Ok(())
}

/// Reset one function, whatever its driver left it doing, and set it up as the firmware had. It then
/// sends no requests and no interrupts. For a function that nobody else uses, in a thread that may sleep.
/// `reset` comes from [`way_to_reset`].
#[inline(never)]
fn reset_function(config: u64, reset: Reset) -> Result<(), Step> {
    let control = reset.control;
    const RESET: u16 = 1 << 15;
    const RETRY: u32 = 0xffff_0001;
    /// Base addresses and the ROM's.
    const BASES: [usize; 7] = [0x10, 0x14, 0x18, 0x1c, 0x20, 0x24, 0x30];
    let access = AliasAccess::Wait(RETIRE_ALIAS_TIMEOUT_NS);
    let read = |at: usize| read_ecam(config, at as u64);
    let second = ((read(control - 8) >> 16) & 0xf >= 2).then_some(control + 0x20);
    // An answer that comes after the reset could be taken for that of a new request. How long one
    // can take is in Device Control 2: up to 210 ms, or seconds. The caller has waited 700 ms.
    let slow = second.is_some_and(|at| read(at) & 0x10 != 0 || read(at) & 0xf > 6);
    if slow && transactions_pending(read(control)) != Ok(false) {
        return Err(Step::OldRequests);
    }
    let acs = extended_capability(config, ACS).ok().flatten().map(|at| at + 6);
    // Cache line, interrupt line, both Device Controls, and Access Control Services.
    let halves = [Some(0x0c), Some(0x3c), Some(control), second, acs];
    let half = |at: usize| (read(at & !3) >> (at % 4 * 8)) as u16;
    // Link Control: that both ends have the same clock, and longer pauses. Its power saving stays off after a reset of
    // the link, since the settings that go with it are gone.
    let link = reset.port.map(|_| (control + 8, half(control + 8) & (1 << 6 | 1 << 7)));
    let kept = halves.map(|at| at.map(|at| (at, half(at))));
    let bases = BASES.map(read);
    let command = read(4) as u16;
    if command == u16::MAX {
        return Err(Step::Silent);
    }
    let quiet = with_pci_alias(config, access, || {
        let quiet = probe_command(Some(command & !COMMAND_MASTER | COMMAND_INTX_DISABLE));
        if reset.itself {
            probe_config_halfword(control, Some(half(control) | RESET));
        }
        quiet
    })
    .map_err(|_| Step::Unwritable)?;
    // It has 100 ms, in which nobody may ask it anything, and can then ask for more.
    #[cfg(target_arch = "x86_64")]
    if let Some(port) = reset.port {
        // What a reset clears must be there before, or it would prove nothing.
        if quiet & COMMAND_INTX_DISABLE == 0 || bases[..6].iter().all(|base| base & !0xf == 0) {
            return Err(Step::NoTrace);
        }
        reset_link(port)?;
    }
    let _ = quiet;
    if reset.itself {
        crate::sched::sleep_ms(100);
    }
    let mut waited = 0;
    while matches!(read(0), u32::MAX | RETRY) {
        if waited == 5_000 {
            return Err(Step::Gone);
        }
        crate::sched::sleep_ms(50);
        waited += 50;
    }
    // Some cards keep every register, even when their link goes down: the RTL8168H of an Asus GL753VD (DOS-296), the
    // RTL8723DE of an HP laptop. The bit was set above.
    #[cfg(target_arch = "x86_64")]
    let mut cleared = if reset.port.is_some() && read(4) as u16 & COMMAND_INTX_DISABLE == 0 {
        true
    } else {
        if !reset.itself {
            stop_card(config, reset.chip)?;
        }
        false
    };
    #[cfg(not(target_arch = "x86_64"))]
    let cleared = false;
    // Command and the addresses are 0 after a reset, apart from the bits that say what kind they are.
    let unclean = |cleared: bool| {
        if transactions_pending(read(control)) != Ok(false) {
            Some(Step::StillAsking)
        } else if read(4) as u16 & COMMAND_MASTER != 0 {
            Some(Step::StillMaster)
        } else if cleared && read(4) as u16 != 0 {
            Some(Step::CommandKept)
        } else if cleared && BASES[..6].iter().any(|&at| read(at) & !0xf != 0) {
            Some(Step::AddressesKept)
        } else {
            None
        }
    };
    // A card can answer before it has set itself up.
    let mut waited = 0;
    while let Some(step) = unclean(cleared) {
        if waited == 1_000 {
            // Only part of it was reset.
            #[cfg(target_arch = "x86_64")]
            if matches!(step, Step::CommandKept | Step::AddressesKept) {
                stop_card(config, reset.chip)?;
                cleared = false;
                waited = 0;
                continue;
            }
            return Err(step);
        }
        crate::sched::sleep_ms(50);
        waited += 50;
    }
    let msix = conventional_capability(&mut |at| read(at), (read(0x0c) >> 16) as u8, 0x11).map_err(|()| Step::Damaged)?;
    let restore = || with_pci_alias(config, access, || {
        for (at, value) in kept.into_iter().flatten().chain(link) {
            probe_config_halfword(at, Some(value));
        }
        for (at, value) in BASES.into_iter().zip(bases) {
            probe_config_dword(at, value);
        }
        probe_command(Some(command & !COMMAND_MASTER | COMMAND_INTX_DISABLE));
        if BASES.map(read) != bases {
            Err(Step::AddressesLost)
        } else if msix.is_none_or(|at| msix_off(at + 2)) {
            Ok(())
        } else {
            Err(Step::MessagesOn)
        }
    });
    // Linux writes the addresses again too when they do not stay.
    for _ in 0..9 {
        if let Ok(Ok(())) = restore() {
            return Ok(());
        }
        crate::sched::sleep_ms(10);
    }
    restore().unwrap_or(Err(Step::Unwritable))
}

fn retire(mut matches: impl FnMut(&Function) -> bool) -> bool {
    let Some(table) = *SUPERVISOR.lock() else {
        return false;
    };
    let (root, function) = {
        let mut functions = FUNCTIONS.lock();
        let Some(function) = functions
            .iter_mut()
            .find(|f| f.root.is_some() && matches(f))
        else {
            return false;
        };
        function.owner = 0;
        function.returning_usb_ports = returns_usb_ports(function);
        #[cfg(feature = "selftest")]
        if DRAIN_FIXTURE_CONFIG.load(Ordering::Acquire) == function.config {
            // Exercise retirement bookkeeping on the emulated controller.
            // Its real PCI identity still excludes Intel register writes.
            function.returning_usb_ports = true;
        }
        (function.root.take().expect("assigned PCI root"), *function)
    };
    // Cut userspace register access first. Keep the supervisor root live
    // while stopping the controller, so the assignment cannot be reused.
    let irq_control = super::pci_irq::unbind(function.config);
    #[cfg(target_arch = "x86_64")]
    super::irq_line::unbind(function.config);
    let _ = table.revoke(root);
    if let Some(class) = driver_class(&function) {
        let access = AliasAccess::Wait(RETIRE_ALIAS_TIMEOUT_NS);
        let irq_off = irq_control.is_none_or(|control| match control {
            super::pci_irq::Control::Msi(offset) => with_pci_alias(function.config, access, || {
                let control = probe_config_halfword(offset, None);
                if control == u16::MAX {
                    return false;
                }
                let readback = probe_config_halfword(offset, Some(control & !MSI_ENABLE));
                readback != u16::MAX && readback & MSI_ENABLE == 0
            }).is_ok_and(|off| off),
            // Mask the function and disable MSI-X, then mask entry 0 too.
            super::pci_irq::Control::MsiX { control, entry } => {
                with_pci_alias(function.config, access, || msix_off(control)).is_ok_and(|off| off)
                    && msix_entries(entry, 0..1, access, |_, entry| {
                        entry.write(3, entry.read(3) | MSIX_VECTOR_MASKED);
                        entry.read(3) & MSIX_VECTOR_MASKED != 0
                    }).is_ok_and(|masked| masked)
            }
        });
        super::irq_silence(function.address());
        let halted = match table.object(root, rights::READ) {
            #[cfg(feature = "selftest")]
            Ok(_) if HALT_FAIL_FIXTURE.compare_exchange(function.config, 0, Ordering::AcqRel, Ordering::Acquire).is_ok() => false,
            Ok(Object::PciDevice(device)) => halt_assigned(class, &device, &function, access),
            _ => false,
        };
        // Even if halting failed, attempt to block new bus-master requests.
        let master_off = disable_bus_master(function.config, access).is_ok();
        hardware_step(
            function.address(),
            format_args!("{class:?} taken back: halted={halted} bus_master_off={master_off} irq_off={irq_off}"),
        );
        let broken = !halted || !master_off || !irq_off;
        let resets = way_to_reset(&function);
        if broken {
            crate::println!(
                "PCI: {:04x}:{:02x}:{:02x}.{} {:?} {}: halted={} bus_master_off={} irq_off={}",
                function.segment, function.bus, function.device, function.function, class,
                if resets.is_some() { "does not stop, so it is reset" } else { "quarantined" },
                halted, master_off, irq_off
            );
        }
        let quarantine = if broken && resets.is_none() {
            Some(Quarantine::Retirement)
        } else {
            let address = (function.segment, function.bus, function.device, function.function);
            let reset_needed = super::pci_dma::needs_reset(address);
            match drain_status(function.config) {
                Ok(status) if broken || status.is_some_and(|(_, pending)| pending) || reset_needed => {
                    // Retirement can start in a fault handler. Sleep in a
                    // kernel thread and keep the root through reset and reuse.
                    RETIRE_WORKERS.fetch_add(1, core::sync::atomic::Ordering::AcqRel);
                    if crate::sched::spawn("pci-drain", move || {
                        let quarantine = if let Some((reg, true)) = status {
                            wait_for_drain(
                                || read_drain_status(function.config, reg),
                                crate::sched::sleep_ms,
                            ).err().map(|error| log_drain_error(&function, format_args!("{:?}", error)))
                        } else {
                            None
                        };
                        let quarantine = if broken { Some(Quarantine::Retirement) } else { quarantine };
                        let quarantine = if quarantine.is_none() && reset_needed {
                            let reset = reset_device_dma(class, &function, status.map(|(reg, _)| reg));
                            let done = if reset.is_ok() { "ok" } else { "failed, its DMA memory is kept" };
                            hardware_step(function.address(), format_args!("reset {done}"));
                            match reset {
                                Ok(reset) if detached(&function) => {
                                    super::pci_dma::reclaim(reset);
                                    None
                                }
                                _ => Some(Quarantine::DmaRetained),
                            }
                        } else {
                            quarantine
                        };
                        let quarantine = match (quarantine, resets) {
                            (Some(_), Some(reset)) => reset_stuck(&function, reset).err().map(|()| Quarantine::DmaRetained),
                            _ => quarantine,
                        };
                        finish_retire(table, root, &function, quarantine);
                        RETIRE_WORKERS.fetch_sub(1, core::sync::atomic::Ordering::AcqRel);
                    }).is_ok() {
                        return true;
                    }
                    RETIRE_WORKERS.fetch_sub(1, core::sync::atomic::Ordering::AcqRel);
                    Some(log_drain_error(&function, format_args!("could not start worker")))
                }
                Ok(_) => None,
                Err(error) => Some(log_drain_error(&function, format_args!("{:?}", error))),
            }
        };
        finish_retire(table, root, &function, quarantine);
    } else {
        finish_retire(table, root, &function, None);
    }
    true
}

/// Is the memory of a device that has been reset free? A lent card may only have been stopped ([`stop_card`]), so
/// for its memory the IOMMU has to say so too.
fn detached(function: &Function) -> bool {
    match super::dma_detach(function.address()) {
        Detach::Confirmed => true,
        // The memory of a guest whose card is not shielded is never given back, only used again.
        Detach::Unprotected => !super::pci_dma::lent(function.address()) || super::pci_dma::lent_directly(function.address()),
        Detach::Failed => false,
    }
}

/// The last way to stop a device: a reset of the whole function, after which its buffers are free and
/// it can have a driver again.
#[inline(never)]
fn reset_stuck(function: &Function, reset: Reset) -> Result<(), ()> {
    let (segment, bus, device, number) = function.address();
    let result = reset_function(function.config, reset);
    match result {
        Ok(()) => crate::println!("PCI: {segment:04x}:{bus:02x}:{device:02x}.{number} was reset and can be used again"),
        Err(why) => crate::println!("PCI: {segment:04x}:{bus:02x}:{device:02x}.{number} quarantined: {}", why.text()),
    }
    if result.is_err() || !detached(function) {
        return Err(());
    }
    super::pci_dma::reclaim(VerifiedDirectDmaReset(function.address()));
    Ok(())
}

fn drain_status(config: u64) -> Result<Option<(usize, bool)>, DrainError> {
    #[cfg(feature = "selftest")]
    if DRAIN_FIXTURE_CONFIG.load(Ordering::Acquire) == config {
        DRAIN_FIXTURE_IRQ_OFF.store(!super::interrupts_enabled(), Ordering::Release);
        return Ok(Some((0x48, true)));
    }

    match pcie_device_control(|reg| read_ecam(config, reg as u64))? {
        Some(reg) => Ok(Some((reg, transactions_pending(read_drain_status(config, reg))?))),
        None => Ok(None),
    }
}

/// What an IOMMU says about a device that is taken from its driver.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
#[cfg_attr(target_arch = "aarch64", allow(dead_code))]
pub(crate) enum Detach {
    /// None stands before it: only a reset stops it.
    Unprotected,
    /// The device reaches none of its buffers any more, and nothing is on its way to them.
    Confirmed,
    /// No confirmation. The buffers may still be written to.
    Failed,
}

/// Proof for this retirement only, while its supervisor root is still live.
pub(super) struct VerifiedDirectDmaReset(super::pci_dma::Address);

impl VerifiedDirectDmaReset {
    pub(super) fn address(&self) -> super::pci_dma::Address {
        self.0
    }
}

fn reset_device_dma(
    class: DriverClass, function: &Function, status_reg: Option<usize>,
) -> Result<VerifiedDirectDmaReset, ()> {
    let alias = AliasAccess::Wait(RETIRE_ALIAS_TIMEOUT_NS);
    verify_dma_reset(
        status_reg,
        || read_ecam(function.config, 4) as u16,
        |reg| read_drain_status(function.config, reg),
        || {
            #[cfg(feature = "selftest")]
            if RESET_FAIL_FIXTURE.compare_exchange(
                function.config, 0, Ordering::AcqRel, Ordering::Acquire,
            ).is_ok() {
                return Err(());
            }
            match class {
                DriverClass::Xhci => xhci_registers(function, alias, XhciWrite::NoReadBack, |size, access| {
                    super::pci_xhci::reset(size, access, super::monotonic_ns, || crate::sched::sleep_ms(1))
                }).map_err(|_| ()),
                DriverClass::VirtioBlock => reset_virtio(None, function, alias).map_err(|_| ()),
                DriverClass::Ahci => reset_ahci(function, alias, &mut || crate::sched::sleep_ms(1)).map_err(|_| ()),
                DriverClass::Nvme => disable_nvme(function, alias, &mut || crate::sched::sleep_ms(1), false).map_err(|_| ()),
                DriverClass::Sdhci => reset_sdhci(function, alias, &mut || crate::sched::sleep_ms(1)).map_err(|_| ()),
                DriverClass::Gem => stop_gem(function, alias, &mut || crate::sched::sleep_ms(1)).map_err(|_| ()),
                DriverClass::LpssI2c => stop_lpss(false, function, alias, &mut || crate::sched::sleep_ms(1)).map_err(|_| ()),
                #[cfg(target_arch = "x86_64")]
                DriverClass::Lent | DriverClass::Graphics => way_to_reset(function).ok_or(())
                    .and_then(|reset| reset_function(function.config, reset).map_err(|_| ())),
                #[cfg(target_arch = "x86_64")]
                DriverClass::Sound => stop_sound(function).map_err(|_| ()),
            }
        },
    )?;

    Ok(VerifiedDirectDmaReset((function.segment, function.bus, function.device, function.function)))
}

fn verify_dma_reset(
    status_reg: Option<usize>,
    mut read_command: impl FnMut() -> u16,
    mut read_status: impl FnMut(usize) -> u32,
    reset: impl FnOnce() -> Result<(), ()>,
) -> Result<(), ()> {
    let mut idle = || {
        read_command() & COMMAND_MASTER == 0
            && status_reg.is_none_or(|reg| transactions_pending(read_status(reg)) == Ok(false))
    };
    if !idle() { return Err(()); }
    reset()?;
    idle().then_some(()).ok_or(())
}

fn read_drain_status(config: u64, reg: usize) -> u32 {
    #[cfg(feature = "selftest")]
    if DRAIN_FIXTURE_CONFIG.load(Ordering::Acquire) == config {
        return if DRAIN_FIXTURE_PENDING.load(Ordering::Acquire) {
            PCIE_TRANSACTIONS_PENDING
        } else {
            0
        };
    }

    read_ecam(config, reg as u64)
}

fn log_drain_error(function: &Function, detail: core::fmt::Arguments<'_>) -> Quarantine {
    crate::println!(
        "PCI: {:04x}:{:02x}:{:02x}.{} PCIe transaction drain failed: {}",
        function.segment, function.bus, function.device, function.function, detail
    );
    Quarantine::PcieDrain
}

fn finish_retire(table: &Table, root: u32, function: &Function, mut quarantine: Option<Quarantine>) {
    let address = (function.segment, function.bus, function.device, function.function);
    use super::pci_dma::RetentionReason;
    let reason = match quarantine {
        Some(Quarantine::PcieDrain) => RetentionReason::Drain,
        Some(Quarantine::Retirement) => RetentionReason::Quiescence,
        _ => RetentionReason::Reset,
    };
    // An IOMMU that confirms that the device reaches nothing is enough to free the pages, also
    // when the device itself did not stop. The device stays in quarantine then.
    if super::dma_detach(address) == Detach::Confirmed
        && super::pci_dma::reclaim_detached(address)
        && quarantine.is_none()
    {
        quarantine = Some(Quarantine::DmaRetained);
    }
    // Allow no restart after a retirement leaves backing pinned. This
    // bounds retention to one assignment per function, including failures
    // after a verified drain.
    if super::pci_dma::retire(address, reason) && quarantine.is_none() {
        quarantine = Some(Quarantine::DmaRetained);
    }
    if function.returning_usb_ports {
        if quarantine.is_none() {
            if let Err(error) = route_shared_xhci_ports(function, false, AliasAccess::Wait(RETIRE_ALIAS_TIMEOUT_NS)) {
                crate::println!(
                    "PCI warning: {:04x}:{:02x}:{:02x}.{} Intel USB port return failed: {:?}",
                    function.segment, function.bus, function.device, function.function, error
                );
            }
        } else {
            crate::println!(
                "PCI warning: {:04x}:{:02x}:{:02x}.{} Intel USB port return skipped after failed retirement",
                function.segment, function.bus, function.device, function.function
            );
        }
    }
    if (function.returning_usb_ports || quarantine.is_some())
        && let Some(entry) = FUNCTIONS.lock().iter_mut().find(|f| f.config == function.config)
    {
        if let Some(reason) = quarantine {
            entry.quarantine = Some(reason);
        }
        entry.returning_usb_ports = false;
    }
    let _ = table.close(root);
}

pub fn cancel_assignment(device: &Device, root: u32) {
    retire(|f| f.config == device.config && f.root == Some(root));
}

/// The process `p` has ended: report it if it drove a function, then take
/// the function back. A driver that dies says so once on the console and
/// in `hwinfo` (DOS-186): on real hardware a photo of the screen is often
/// the only report.
pub fn process_gone(p: &crate::process::Process) {
    use crate::process::ExitStatus;
    let pid = p.id;
    let status = p.status();
    let address = {
        let mut functions = FUNCTIONS.lock();
        let Some(f) = functions.iter_mut().find(|f| f.owner == pid && f.root.is_some()) else {
            return;
        };
        match status {
            Some(ExitStatus::Faulted(vector)) => {
                let fault = p.fault();
                f.note = Some(DriverNote::Faulted {
                    vector,
                    rip: fault.map_or(0, |x| x.rip),
                    address: fault.and_then(|x| x.address).map(|(a, _)| a),
                });
            }
            Some(ExitStatus::BadReturnAddress) => f.note = Some(DriverNote::BadReturn),
            // A storage driver's own result (no disk, not ready) says more.
            Some(ExitStatus::Exited(code)) if matches!(f.note, Some(DriverNote::Started | DriverNote::Serving)) => {
                f.note = Some(DriverNote::Exited(code))
            }
            _ => {}
        }
        (f.segment, f.bus, f.device, f.function)
    };
    let (s, b, d, fun) = address;
    match status {
        Some(ExitStatus::Faulted(vector)) => {
            let fault = p.fault();
            crate::print!("PCI {s:04x}:{b:02x}:{d:02x}.{fun}: {} (pid {pid}) faulted: vector {vector}", p.name());
            if let Some(fault) = fault {
                crate::print!(" rip={:#x}", fault.rip);
                if let Some((addr, reason)) = fault.address {
                    crate::print!(" addr={addr:#x} ({reason})");
                }
            }
            crate::println!();
        }
        Some(ExitStatus::BadReturnAddress) => crate::println!(
            "PCI {s:04x}:{b:02x}:{d:02x}.{fun}: {} (pid {pid}) stopped: bad return address", p.name()),
        _ => {}
    }
    retire(|f| f.owner == pid);
}

pub(super) fn retire_irq_storm(config: u64, owner: u64) {
    let function = {
        let mut functions = FUNCTIONS.lock();
        let Some(function) = functions.iter_mut().find(|f| {
            f.config == config && f.owner == owner && f.root.is_some()
        }) else { return };
        function.quarantine = Some(Quarantine::IrqStorm);
        *function
    };
    crate::println!(
        "PCI: {:04x}:{:02x}:{:02x}.{} quarantined after an MSI storm",
        function.segment, function.bus, function.device, function.function
    );
    retire(|f| f.config == config && f.owner == owner);
}

pub fn revoke_assignment(address: (u16, u8, u8, u8)) -> bool {
    retire(|f| f.owner != 0 && (f.segment, f.bus, f.device, f.function) == address)
}

#[cfg(feature = "selftest")]
fn under_alias_contention(operation: impl FnOnce() -> bool) -> bool {
    use core::sync::atomic::{AtomicBool, Ordering};
    static HELD: AtomicBool = AtomicBool::new(false);
    static FINISHED: AtomicBool = AtomicBool::new(true);
    static ABORT: AtomicBool = AtomicBool::new(false);

    let cpus = super::smp::online_count();
    if cpus < 2 {
        return operation();
    }
    // A helper that missed its scheduling deadline may still run later.
    // Leave its abort signal intact until it has acknowledged completion.
    if FINISHED.compare_exchange(true, false, Ordering::AcqRel, Ordering::Acquire).is_err() {
        crate::println!("TEST: pci_retire_alias previous holder still running");
        return false;
    }
    HELD.store(false, Ordering::Relaxed);
    ABORT.store(false, Ordering::Relaxed);
    ALIAS_CONTENDED.store(false, Ordering::Relaxed);
    // Never the BSP (DOS-218): it alone advances the kernel tick
    // (`time::tick`), and the helper spins with interrupts off while it
    // holds PROBE_SLOT. On the BSP that froze every `sleep_ms` on every
    // CPU, this thread's wait for HELD included, so neither side could
    // move until something else contended the alias. Prefer a CPU other
    // than the current one; with two CPUs this thread moves to the BSP.
    let cpu = 1 + super::cpu_index() % (cpus - 1);
    if crate::sched::spawn_on(cpu, "pci-probe-holder", || {
        if !ABORT.load(Ordering::Acquire) {
            let _guard = PROBE_SLOT.lock();
            HELD.store(true, Ordering::Release);
            // The actual access acknowledges contention. The caller signals
            // ABORT on setup failure or when the operation returns.
            while !ALIAS_CONTENDED.load(Ordering::Acquire) && !ABORT.load(Ordering::Acquire) {
                super::smp_poll();
                core::hint::spin_loop();
            }
        }
        FINISHED.store(true, Ordering::Release);
    }).is_err() {
        FINISHED.store(true, Ordering::Release);
        crate::println!("TEST: pci_retire_alias holder spawn failed");
        return false;
    }
    let deadline = super::monotonic_ns().saturating_add(5_000_000_000);
    while !HELD.load(Ordering::Acquire) && super::monotonic_ns() < deadline {
        crate::sched::sleep_ms(1);
    }
    let held = HELD.load(Ordering::Acquire);
    if !held {
        ABORT.store(true, Ordering::Release);
        crate::println!("TEST: pci_retire_alias holder not scheduled (held=false)");
        return false;
    }
    let completed = operation();
    ABORT.store(true, Ordering::Release);
    let deadline = super::monotonic_ns().saturating_add(500_000_000);
    while !FINISHED.load(Ordering::Acquire) && super::monotonic_ns() < deadline {
        crate::sched::sleep_ms(1);
    }
    let observed = ALIAS_CONTENDED.load(Ordering::Acquire);
    crate::println!("TEST: pci_retire_alias contention={observed} completed={completed} held={held}");
    observed && completed && FINISHED.load(Ordering::Acquire)
}

#[cfg(feature = "selftest")]
fn test_alias_after_controller_wait(config: u64) -> bool {
    let access = AliasAccess::Wait(RETIRE_ALIAS_TIMEOUT_NS);
    if with_pci_alias(config, access, || ()).is_err() {
        return false;
    }
    // A real wait longer than the old shared deadline, followed by
    // contention on another CPU during the next access.
    crate::sched::sleep_ms(150);
    let acquired = under_alias_contention(|| with_pci_alias(config, access, || ()).is_ok());
    crate::println!("TEST: pci_alias_after_controller_wait acquired={}", acquired);
    acquired
}

#[cfg(feature = "selftest")]
static DRAIN_FIXTURE_CONFIG: AtomicU64 = AtomicU64::new(0);
#[cfg(feature = "selftest")]
static DRAIN_FIXTURE_PENDING: AtomicBool = AtomicBool::new(false);
#[cfg(feature = "selftest")]
static DRAIN_FIXTURE_IRQ_OFF: AtomicBool = AtomicBool::new(false);

#[cfg(feature = "selftest")]
fn test_drain_worker(function: Function, module: &'static crate::limine::Module) -> bool {
    use crate::process::ExitStatus;

    let address = (function.segment, function.bus, function.device, function.function);
    DRAIN_FIXTURE_PENDING.store(true, Ordering::Release);
    DRAIN_FIXTURE_IRQ_OFF.store(false, Ordering::Release);
    DRAIN_FIXTURE_CONFIG.store(function.config, Ordering::Release);
    let ok = (|| {
        let Ok(driver) = crate::programs::start_pci_module(module, address, "pci-fault") else {
            return false;
        };
        let faulted = driver.wait(5_000) == Some(ExitStatus::Faulted(super::UNDEFINED_INSTRUCTION as u8));
        let irq_off = DRAIN_FIXTURE_IRQ_OFF.load(Ordering::Acquire);
        let busy = matches!(claim(address), Err(ClaimError::Busy));
        let return_pending = usb_port_returns_pending();
        DRAIN_FIXTURE_PENDING.store(false, Ordering::Release);
        let returned = wait_for_usb_port_returns(usb_port_returns_pending, super::monotonic_ns, || crate::sched::sleep_ms(1));

        let wait_for_release = || {
            let deadline = crate::sched::deadline_after_ms(2_000);
            loop {
                let state = FUNCTIONS.lock().iter().find(|f| f.config == function.config).copied();
                if let Some(state) = state && !state.assigned {
                    return Some(state);
                }
                if crate::time::ticks() >= deadline {
                    return None;
                }
                crate::sched::sleep_ms(1);
            }
        };
        let state = wait_for_release();
        let released = state.is_some_and(|f| f.quarantine.is_none() && f.root.is_none());
        // `hwinfo` must say how the driver died, with where (DOS-186).
        let noted = state.is_some_and(|f| matches!(f.note,
            Some(DriverNote::Faulted { vector, rip, address: None }) if u64::from(vector) == super::UNDEFINED_INSTRUCTION && rip != 0));
        crate::println!("TEST: pci_drain_fault faulted={} irq_off={} busy={} released={} return_pending={} returned={} noted={}",
            faulted, irq_off, busy, released, return_pending, returned, noted);
        if !(faulted && irq_off && busy && released && return_pending && returned && noted) {
            return false;
        }

        for fail_alloc in [false, true] {
            DRAIN_FIXTURE_PENDING.store(true, Ordering::Release);
            let Ok((device, _, root)) = assign(address) else { return false };
            if fail_alloc {
                crate::mm::stack::inject_failure_at(1);
            }
            cancel_assignment(&device, root);
            drop(device);
            // Allocation failure must close the root synchronously. A
            // running worker must retain it until timeout.
            let immediate = if fail_alloc {
                matches!(claim(address), Err(ClaimError::Unusable))
            } else {
                matches!(claim(address), Err(ClaimError::Busy))
            };
            let quarantined = wait_for_release().is_some_and(|f| {
                f.quarantine == Some(Quarantine::PcieDrain) && f.root.is_none() && !f.returning_usb_ports
            });
            crate::println!("TEST: pci_drain_worker fail_alloc={} immediate={} quarantined={}",
                fail_alloc, immediate, quarantined);
            if !(immediate && quarantined) {
                return false;
            }
            if let Some(f) = FUNCTIONS.lock().iter_mut().find(|f| f.config == function.config) {
                f.quarantine = None;
            }
        }
        true
    })();
    DRAIN_FIXTURE_CONFIG.store(0, Ordering::Release);
    ok
}

#[cfg(feature = "selftest")]
fn test_driver_irq(function: Function, module: &'static crate::limine::Module, storm: bool) -> bool {
    let bdf = (function.segment, function.bus, function.device, function.function);
    let args = if storm { "pci-irq-storm" } else { "pci-irq" };
    let Ok(driver) = crate::programs::start_pci_module(module, bdf, args) else { return false };
    let deadline = crate::sched::deadline_after_ms(3_000);
    let delivered = loop {
        if let Some((slot, target)) = super::pci_irq::test_route(function.config) {
            // Exercise the real interrupt entry and notification independently of
            // the controller's transfer ring, which is not yet implemented.
            if storm {
                super::pci_irq::test_dispatch_storm(slot);
            } else {
                super::msi::test_send(slot, target);
            }
            break true;
        }
        if driver.status().is_some() || crate::time::ticks() >= deadline {
            break false;
        }
        crate::sched::sleep_ms(1);
    };
    let exited = driver.wait(5_000) == Some(crate::process::ExitStatus::Exited(0));
    let deadline = crate::sched::deadline_after_ms(3_000);
    let retired = loop {
        if FUNCTIONS.lock().iter().any(|entry| entry.config == function.config && !entry.assigned) {
            break true;
        }
        if crate::time::ticks() >= deadline {
            break false;
        }
        crate::sched::sleep_ms(1);
    };
    let mut read = |reg| read_ecam(function.config, reg as u64);
    let header = (read(0x0c) >> 16) as u8;
    let disabled = conventional_capability(&mut read, header, 0x05)
        .is_ok_and(|reg| reg.is_some_and(|offset| read(offset) >> 16 & u32::from(MSI_ENABLE) == 0));
    let released = super::pci_irq::test_route(function.config).is_none();
    let command = read(4) as u16;
    let intx_off = command != u16::MAX && command & COMMAND_INTX_DISABLE != 0;
    let quarantined = matches!(claim(bdf), Err(ClaimError::Unusable));
    crate::println!("TEST: pci_irq storm={} delivered={} exited={} retired={} disabled={} released={} quarantined={}",
        storm, delivered, exited, retired, disabled, released, quarantined);
    delivered && exited && retired && disabled && released && intx_off && quarantined == storm
}

#[cfg(feature = "selftest")]
fn test_driver_dma_mapping(function: Function, module: &'static crate::limine::Module) -> bool {
    use crate::mm::frame::{PageState, page_state};

    const VA: u64 = 0x3100_0000;
    const SENTINEL: u64 = 0x1234_5678_aabb_ccdd;
    let address = (function.segment, function.bus, function.device, function.function);
    let Ok(driver) = crate::programs::start_pci_module(module, address, "pci-dma") else {
        return false;
    };
    let deadline = crate::sched::deadline_after_ms(5_000);
    let Some((phys, flags)) = (loop {
        let mut bytes = [0; 16];
        if driver.space().copy_from_user(VA, &mut bytes).is_ok()
            && bytes[..8] == SENTINEL.to_le_bytes()
            && let Some((phys, flags)) = driver.space().translate(VA)
            // Behind an IOMMU the driver must not learn where its memory lies.
            && (bytes[8..] == phys.to_le_bytes()) != super::dma_translates(address)
        {
            break Some((phys, flags));
        }
        if driver.status().is_some() || crate::time::ticks() >= deadline {
            break None;
        }
        crate::sched::sleep_ms(1);
    }) else {
        revoke_assignment(address);
        return false;
    };
    let contiguous = driver.space().translate(VA + PAGE_SIZE)
        .is_some_and(|(next, _)| next == phys + PAGE_SIZE);
    let before = flags.user && flags.write && !flags.exec && flags.cache == mm::CacheMode::WriteBack
        && contiguous && driver.space().object_charge().1.load(Ordering::Acquire) == dma_page_limit(&function);
    let master_enabled = read_ecam(function.config, 4) as u16 & COMMAND_MASTER != 0;
    let revoked = revoke_assignment(address);
    let command = read_ecam(function.config, 4);
    let master_disabled = command != u32::MAX && command as u16 & COMMAND_MASTER == 0;
    let cut = driver.space().translate(VA).is_none() && driver.space().translate(VA + PAGE_SIZE).is_none();
    let exited = driver.wait(5_000) == Some(crate::process::ExitStatus::Exited(0));
    let deadline = crate::sched::deadline_after_ms(3_000);
    let reclaimed = loop {
        if !FUNCTIONS.lock().iter().any(|entry| entry.config == function.config && entry.assigned)
            && page_state(phys) == PageState::Free && page_state(phys + PAGE_SIZE) == PageState::Free
        {
            break true;
        }
        if crate::time::ticks() >= deadline {
            break false;
        }
        crate::sched::sleep_ms(1);
    };
    let uncharged = driver.space().object_charge().1.load(Ordering::Acquire) == 0;
    crate::println!(
        "TEST: pci_dma_user mapped={} master_on={} master_off={} revoked={} cut={} exited={} reclaimed={} uncharged={}",
        before, master_enabled, master_disabled, revoked, cut, exited, reclaimed, uncharged
    );
    before && master_enabled && master_disabled && revoked && cut && exited && reclaimed && uncharged
}

#[cfg(feature = "selftest")]
fn test_dma_reset_or_drain_timeout(function: Function, timeout: bool) -> bool {
    use super::pci_dma::{RetentionReason, allocate, for_each_orphan, orphan_pages, publish};
    use crate::mm::frame::{PageState, page_state};
    use alloc::sync::Arc;

    let address = (function.segment, function.bus, function.device, function.function);
    let Ok((device, _, root)) = assign(address) else { return false };
    let charge = Arc::new(AtomicU64::new(0));
    let before = orphan_pages();
    let Some(phys) = allocate(address, 0, false, &charge, 1).and_then(|id| publish(&id)) else {
        cancel_assignment(&device, root);
        return false;
    };

    // The device sees no DMA address. The fixture controls only PCIe
    // pending status. Successful retirement uses real QEMU xHCI MMIO.
    DRAIN_FIXTURE_PENDING.store(true, Ordering::Release);
    DRAIN_FIXTURE_CONFIG.store(function.config, Ordering::Release);
    cancel_assignment(&device, root);
    drop(device);
    let busy = matches!(claim(address), Err(ClaimError::Busy));
    if !timeout {
        DRAIN_FIXTURE_PENDING.store(false, Ordering::Release);
    }

    let deadline = crate::sched::deadline_after_ms(3_000);
    let completed = loop {
        if FUNCTIONS.lock().iter().any(|entry| entry.config == function.config && !entry.assigned) {
            break true;
        }
        if crate::time::ticks() >= deadline {
            break false;
        }
        crate::sched::sleep_ms(1);
    };
    DRAIN_FIXTURE_CONFIG.store(0, Ordering::Release);

    let mut drain_pages = 0;
    for_each_orphan(|bdf, pages, reason| {
        if bdf == address && reason == RetentionReason::Drain {
            drain_pages += pages;
        }
    });
    let pinned = page_state(phys) == PageState::Allocated;
    let freed = page_state(phys) == PageState::Free;
    let uncharged = charge.load(Ordering::Acquire) == 0;
    let orphan_total = orphan_pages();
    let accounted = if timeout {
        pinned && drain_pages == 1 && orphan_total == before + 1
            && matches!(assign(address), Err(ClaimError::Unusable))
            && matches!(assign(address), Err(ClaimError::Unusable))
            && orphan_pages() == orphan_total
    } else {
        freed && drain_pages == 0 && orphan_total == before && claim(address).is_ok()
    };
    crate::println!(
        "TEST: pci_dma_reset timeout={} busy={} completed={} pinned={} freed={} drain_pages={} accounted={}",
        timeout, busy, completed, pinned, freed, drain_pages, accounted
    );
    busy && completed && uncharged && accounted
}

#[cfg(feature = "selftest")]
fn test_retirement_quarantine(address: (u16, u8, u8, u8)) -> bool {
    let Ok((device, _, root)) = assign(address) else { return false };
    // Inject unavailable controller registers after handoff. This tests
    // retirement failure without enabling DMA or writing device registers.
    use crate::mm::frame::{page_state, PageState};
    use alloc::sync::Arc;
    use super::pci_dma::{RetentionReason, allocate, for_each_orphan, orphan_pages, publish, test_phys};

    let charge = Arc::new(AtomicU64::new(0));
    let before = orphan_pages();
    let bus_mastering_or_unknown = device.read_config(4)
        .is_none_or(|command| command as u16 & COMMAND_MASTER != 0);
    let prepared = allocate(address, 0, bus_mastering_or_unknown, &charge, 3);
    let exposed = allocate(address, 1, bus_mastering_or_unknown, &charge, 3)
        .and_then(|id| publish(&id));
    let (Some(prepared), Some(exposed)) = (prepared, exposed) else {
        cancel_assignment(&device, root);
        return false;
    };
    let charged = charge.load(Ordering::Acquire) == 3;
    let quota_denied = allocate(address, 0, false, &charge, 3).is_none();
    let bar = FUNCTIONS.lock()[device.index].bars[0].take();
    cancel_assignment(&device, root);
    let quarantined = {
        let mut functions = FUNCTIONS.lock();
        let entry = &mut functions[device.index];
        entry.bars[0] = bar;
        entry.root.is_none() && entry.quarantine.is_some_and(|reason| {
            reason == Quarantine::Retirement
        })
    };
    drop(device);
    let mut attributed = 0;
    for_each_orphan(|bdf, pages, reason| {
        if bdf == address && reason == RetentionReason::Quiescence {
            attributed += pages;
        }
    });
    let pinned = page_state(exposed) == PageState::Allocated
        && page_state(exposed + PAGE_SIZE) == PageState::Allocated;
    let released = page_state(test_phys(&prepared)) == PageState::Free;
    let uncharged = charge.load(Ordering::Acquire) == 0;
    let transferred = orphan_pages() == before + 2 && attributed == 2;
    crate::println!(
        "TEST: pci_dma quota={} charged={} released={} pinned={} uncharged={} transferred={}",
        quota_denied, charged, released, pinned, uncharged, transferred
    );
    quarantined && matches!(claim(address), Err(ClaimError::Unusable))
        && quota_denied && charged && released && pinned && uncharged && transferred
}

/// One PCI function as `sys_info` reports it (kind PCI, docs/ABI.md): the
/// numbers are stable codes, user space turns them into text.
pub struct FunctionInfo {
    pub address: (u16, u8, u8, u8),
    pub vendor: u16,
    pub product: u16,
    pub class: u32,
    /// 0 no MSI-X, 1 MSI-X with BAR ranges verified, 2 MSI-X with BAR
    /// ranges unavailable, 3 invalid PCI capability list.
    pub msix: u8,
    /// 0 usable, else why the function is unusable (`Quarantine` + 1).
    pub quarantine: u8,
    /// The driver's state (`DRIVER_*` in `crate::sysinfo`).
    pub driver: u8,
    /// The driver's process while it holds the function.
    pub owner: u64,
    /// Exit code, `ClaimError` index or exception vector, by `driver`.
    pub detail: u64,
    pub rip: u64,
    pub fault_address: Option<u64>,
}

/// Visit every function of the snapshot without touching configuration
/// space. Returns the count and whether the scan completed. The visitor
/// must not allocate or call into the PCI registry.
pub fn snapshot(visit: &mut dyn FnMut(&FunctionInfo)) -> (usize, bool) {
    use crate::sysinfo as s;
    let functions = FUNCTIONS.lock();
    for f in functions.iter() {
        let msix = match (f.msix, f.msix_pages) {
            (Ok(Some(_)), Some(_)) => 1,
            (Ok(Some(_)), None) => 2,
            (Ok(None), _) => 0,
            (Err(()), _) => 3,
        };
        let quarantine = f.quarantine.map_or(0, |q| q as u8 + 1);
        let (mut detail, mut rip, mut fault_address) = (0, 0, None);
        let driver = match (f.root, f.note) {
            (Some(_), Some(DriverNote::Serving)) => s::DRIVER_SERVING,
            #[cfg(target_arch = "x86_64")]
            (Some(_), _) if is_lent(f) => {
                if let Some((why, other)) = exposed(&functions, f) {
                    let (segment, bus, device, function) = other.unwrap_or_default();
                    detail = why as u64 | u64::from(segment) << 48 | u64::from(bus) << 40 | u64::from(device) << 35 | u64::from(function) << 32;
                }
                s::DRIVER_RUNNING
            }
            (Some(_), _) => s::DRIVER_RUNNING,
            (None, Some(DriverNote::Denied(e))) => {
                detail = e as u64;
                s::DRIVER_DENIED
            }
            (None, Some(DriverNote::StartFailed)) => s::DRIVER_START_FAILED,
            (None, Some(DriverNote::NoDisk)) => s::DRIVER_NO_DISK,
            (None, Some(DriverNote::Listed)) => s::DRIVER_LISTED,
            (None, Some(DriverNote::NotReady)) => s::DRIVER_NOT_READY,
            (None, Some(DriverNote::Exited(code))) => {
                detail = u64::from(code);
                s::DRIVER_EXITED
            }
            (None, Some(DriverNote::Faulted { vector, rip: r, address })) => {
                (detail, rip, fault_address) = (u64::from(vector), r, address);
                s::DRIVER_FAULTED
            }
            (None, Some(DriverNote::BadReturn)) => s::DRIVER_BAD_RETURN,
            #[cfg(target_arch = "x86_64")]
            (None, Some(DriverNote::NotLent(why, other, step))) => {
                let (segment, bus, device, function) = other.unwrap_or_default();
                detail = why as u64 | step.map_or(0, |step| step as u64) << 32 | u64::from(segment) << 48 | u64::from(bus) << 40 | u64::from(device) << 35 | u64::from(function) << 32;
                s::DRIVER_NOT_LENT
            }
            (None, Some(DriverNote::Started | DriverNote::Serving)) => s::DRIVER_ENDED,
            #[cfg(all(feature = "hypervisor", target_arch = "x86_64"))]
            (None, None) if f.package.is_some() && is_lent(f) && crate::virtual_guest::vm::supported().is_some() => s::DRIVER_TO_FETCH,
            // Without a guest or virtualization nobody has asked for it.
            #[cfg(target_arch = "x86_64")]
            (None, None) if is_lent(f) => s::DRIVER_NONE,
            (None, None) if driver_class(f).is_some() => s::DRIVER_NOT_STARTED,
            (None, None) if f.class >> 16 == 0x03 && has_picture(f) => s::DRIVER_FIRMWARE_FRAMEBUFFER,
            (None, None) => s::DRIVER_NONE,
        };
        visit(&FunctionInfo {
            address: (f.segment, f.bus, f.device, f.function),
            vendor: f.vendor,
            product: f.product,
            class: f.class,
            msix,
            quarantine,
            driver,
            owner: if f.root.is_some() { f.owner } else { 0 },
            detail,
            rip,
            fault_address,
        });
    }
    let complete = SCAN_COMPLETE.load(core::sync::atomic::Ordering::Acquire)
        && !BRIDGE_SKIPPED.load(core::sync::atomic::Ordering::Relaxed);
    (functions.len(), complete)
}

/// What a display or sound controller would take to be lent to a virtual machine (ADR-0071), for `hwinfo`.
pub struct Outlook {
    pub address: (u16, u8, u8, u8),
    /// `OUTLOOK_*`.
    pub bits: u8,
    /// How many other devices reach it without passing the IOMMU, and the first of them.
    pub others: u8,
    pub first: [(u8, u8, u8); 4],
    /// Bytes of each memory BAR, 0 for none.
    pub sizes: [u64; 6],
}
pub const OUTLOOK_MESSAGES: u8 = 1;
pub const OUTLOOK_RESETS_ITSELF: u8 = 1 << 1;
/// The port above resets it and its card's other functions, and nothing else.
pub const OUTLOOK_RESET_BY_PORT: u8 = 1 << 2;
/// The firmware's picture, which Toren draws in, is in its memory.
pub const OUTLOOK_SCREEN: u8 = 1 << 3;
/// An IOMMU is on and `others` is known.
pub const OUTLOOK_GROUP_KNOWN: u8 = 1 << 4;
/// `sizes` is known.
pub const OUTLOOK_SIZES_KNOWN: u8 = 1 << 5;
/// It answered.
pub const OUTLOOK_ANSWERS: u8 = 1 << 6;

/// The picture that the firmware set up is in this function's memory, as far as that is known.
fn has_picture(function: &Function) -> bool {
    crate::display::firmware_picture().is_some_and(|at| {
        function.bars.iter().flatten().any(|bar| at.checked_sub(bar.base).is_some_and(|offset| offset < bar.size))
    })
}

/// Look at every display and sound controller. Only reads. `None` without memory.
pub fn outlook() -> Option<Vec<Outlook>> {
    let interesting = |f: &&Function| matches!(f.class >> 16, 0x03 | 0x04);
    let mut found: Vec<Function> = Vec::new();
    let mut out = Vec::new();
    {
        let functions = FUNCTIONS.lock();
        let count = functions.iter().filter(interesting).count();
        found.try_reserve_exact(count).ok()?;
        found.extend(functions.iter().filter(interesting));
    }
    out.try_reserve_exact(found.len()).ok()?;
    for function in &found {
        let mut read = |at: usize| read_ecam(function.config, at as u64);
        let mut bits = 0;
        let mut set = |bit: u8, on: bool| if on { bits |= bit };
        let header = (read(0x0c) >> 16) as u8;
        set(OUTLOOK_ANSWERS, read(0) != u32::MAX);
        set(OUTLOOK_MESSAGES, matches!(conventional_capability(&mut read, header, 0x05), Ok(Some(_))));
        set(OUTLOOK_RESETS_ITSELF, resets_itself(function.config).is_some());
        set(OUTLOOK_SIZES_KNOWN, function.inventory_complete);
        set(OUTLOOK_SCREEN, has_picture(function));
        #[cfg_attr(target_arch = "aarch64", allow(unused_mut))]
        let (mut others, mut first) = (0u8, [(0, 0, 0); 4]);
        #[cfg(target_arch = "x86_64")]
        {
            set(OUTLOOK_RESET_BY_PORT, port_to(function, true).is_some());
            if super::iommu::knows_group(function.address()) {
                set(OUTLOOK_GROUP_KNOWN, true);
                // Bridges have no group of their own to name, as in the log's list.
                for other in FUNCTIONS.lock().iter().filter(|other| other.class >> 16 != 6 && other.address() != function.address()) {
                    if super::iommu::together(function.address(), other.address()) {
                        if let Some(place) = first.get_mut(usize::from(others)) {
                            *place = (other.bus, other.device, other.function);
                        }
                        others = others.saturating_add(1);
                    }
                }
            }
        }
        let sizes = function.bars.map(|bar| bar.map_or(0, |bar| bar.size));
        out.push(Outlook { address: function.address(), bits, others, first, sizes });
    }
    Some(out)
}

/// Where every function is, for the IOMMU. `None` without memory.
#[cfg(target_arch = "x86_64")]
pub(super) fn places() -> Option<Vec<super::iommu::Place>> {
    use super::iommu::{Bridge, Kind, Place};
    let functions = FUNCTIONS.lock();
    let mut places = Vec::new();
    places.try_reserve_exact(functions.len()).ok()?;
    places.extend(functions.iter().map(|function| {
        let mut read = |register| read_ecam(function.config, register as u64);
        let header = (read(0x0c) >> 16) as u8;
        // PCI Express capability: the kind of port is in bits 7:4 of its flags.
        let port = conventional_capability(&mut read, header, 0x10).ok().flatten().map(|at| read(at) >> 20 & 0xf);
        let bridge = (header & 0x7f == 1).then(|| {
            let numbers = read(0x18);
            Bridge {
                kind: match port {
                    Some(7) => Kind::ToPci,
                    Some(8) | None => Kind::Pci,
                    Some(4) => Kind::Root,
                    Some(5) => Kind::Up,
                    Some(_) => Kind::Down,
                },
                first: (numbers >> 8) as u8,
                last: (numbers >> 16) as u8,
            }
        });
        let down = bridge.is_some_and(|bridge| matches!(bridge.kind, Kind::Root | Kind::Down));
        let (guards, forwards) = if port.is_some() { guards(function.config, down) } else { (false, false) };
        Place { address: function.address(), class: function.class, bridge, guards, forwards }
    }));
    Some(places)
}

/// What was done about a device that goes on trying to reach memory that is not its own.
#[cfg(target_arch = "x86_64")]
pub(super) enum Trespasser {
    /// It was taken back from its driver.
    Retired,
    /// No driver has it: the firmware left it running. It can no longer start an access.
    TurnedOff,
    /// Nothing was to be done, or it did not work. The IOMMU stops its accesses all the same.
    Left,
}

/// Stop a device that has gone on trying to reach memory that is not its own.
#[cfg(target_arch = "x86_64")]
pub(super) fn stop_trespasser(address: super::pci_dma::Address) -> Trespasser {
    const BRIDGE: u32 = 0x06;
    const DISPLAY: u32 = 0x03;
    if retire(|function| function.address() == address) {
        return Trespasser::Retired;
    }
    let Some(config) = FUNCTIONS.lock().iter().find(|function| function.address() == address).map(|function| function.config) else {
        return Trespasser::Left;
    };
    let off = with_pci_alias(config, AliasAccess::START, || {
        // A driver cannot be given the device meanwhile. A bridge also carries the accesses of what
        // is behind it, and the screen may show what the firmware's graphics unit reads.
        let functions = FUNCTIONS.lock();
        let free = functions.iter().any(|function| {
            function.address() == address && !function.assigned && function.root.is_none()
                && !matches!(function.class >> 16, BRIDGE | DISPLAY)
        });
        let command = probe_command(None);
        free && command != u16::MAX && command & COMMAND_MASTER != 0
            && probe_command(Some(command & !COMMAND_MASTER)) & COMMAND_MASTER == 0
    });
    if off.is_ok_and(|off| off) { Trespasser::TurnedOff } else { Trespasser::Left }
}

/// How many functions [`snapshot`] visits.
pub fn function_count() -> usize {
    FUNCTIONS.lock().len()
}

#[cfg(all(feature = "selftest", target_arch = "x86_64"))]
pub(super) fn test_find(id: (u16, u16)) -> Option<super::pci_dma::Address> {
    FUNCTIONS.lock().iter().find(|function| (function.vendor, function.product) == id).map(Function::address)
}

/// Turn a device that no driver takes on or off, and get the address of its registers.
#[cfg(all(feature = "selftest", target_arch = "x86_64"))]
pub(super) fn test_bus_master(address: super::pci_dma::Address, on: bool) -> Option<u64> {
    const MEMORY: u16 = 1 << 1;
    let config = FUNCTIONS.lock().iter().find(|function| function.address() == address)?.config;
    with_pci_alias(config, AliasAccess::START, || {
        let command = probe_command(None) & !COMMAND_MASTER | MEMORY;
        probe_command(Some(if on { command | COMMAND_MASTER } else { command }));
    }).ok()?;
    Some(u64::from(read_ecam(config, 0x10) & !0xf))
}

/// Whether a device can start accesses to memory.
#[cfg(all(feature = "selftest", target_arch = "x86_64"))]
pub(super) fn test_is_bus_master(address: super::pci_dma::Address) -> Option<bool> {
    let config = FUNCTIONS.lock().iter().find(|function| function.address() == address)?.config;
    Some(read_ecam(config, 4) as u16 & COMMAND_MASTER != 0)
}

/// Set the MSI message of a device that no driver takes, and turn it on.
#[cfg(all(feature = "selftest", target_arch = "x86_64"))]
pub(super) fn test_msi(address: super::pci_dma::Address, (message, data): (u64, u16)) -> Option<()> {
    let config = FUNCTIONS.lock().iter().find(|function| function.address() == address)?.config;
    let mut read = |reg| read_ecam(config, reg as u64);
    let header = (read(0x0c) >> 16) as u8;
    let cap = conventional_capability(&mut read, header, 0x05).ok()??;
    with_pci_alias(config, AliasAccess::START, || {
        let control = probe_config_halfword(cap + 2, None);
        let (low, high) = halves(message);
        probe_config_dword(cap + 4, low);
        probe_config_dword(cap + 8, high);
        // The only device that this is for has 64-bit addresses.
        let enabled = control & !MSI_MULTIPLE_ENABLE | MSI_ENABLE;
        (control & MSI_ADDRESS_64 != 0
            && probe_config_halfword(cap + 12, Some(data)) == data
            && probe_config_halfword(cap + 2, Some(enabled)) == enabled)
            .then_some(())
    }).ok()?
}

#[cfg(all(feature = "selftest", target_arch = "x86_64"))]
pub fn test_irq_line() -> bool {
    super::irq_line::test_lines()
}

#[cfg(feature = "selftest")]
pub fn test_mcfg() -> bool {
    let entry = |base: u64, segment: u16, first: u8, last: u8| {
        let mut bytes = [0; 16];
        bytes[..8].copy_from_slice(&base.to_le_bytes());
        bytes[8..10].copy_from_slice(&segment.to_le_bytes());
        bytes[10] = first;
        bytes[11] = last;
        bytes
    };

    let mut table = [0; 76];
    table[44..60].copy_from_slice(&entry(0x8000_0000, 0, 2, 4));
    let correct = parse_mcfg(&table[..60])
        .is_some_and(|m| m.count == 1 && m.regions[0].extent() == (0x8020_0000, 0x8050_0000));
    let truncated = parse_mcfg(&table[..59]).is_none();
    table[60..].copy_from_slice(&entry(0x8010_0000, 1, 1, 1));
    let physical_alias = parse_mcfg(&table).is_none();
    table[60..].copy_from_slice(&entry(0x9000_0000, 0, 4, 6));
    let duplicate_bus = parse_mcfg(&table).is_none();
    table[44..60].copy_from_slice(&entry(0x8000_0000, 0, 4, 2));
    let reversed = parse_mcfg(&table[..60]).is_none();
    table[44..60].copy_from_slice(&entry(u64::MAX & !(BUS_BYTES - 1), 0, 0, 2));
    let overflow = parse_mcfg(&table[..60]).is_none();
    correct && truncated && physical_alias && duplicate_bus && reversed && overflow
}

/// DOS-176: the page granted for a sub-page BAR, and what may not share it.
#[cfg(feature = "selftest")]
fn test_subpage_bar() -> bool {
    let bar = |base, size| MemoryBar { base, size, prefetchable: false };
    let low = bar(0x9000_0000, 0x800);
    let high = bar(0x9000_0800, 0x800);
    let page = 0x9000_0000..0x9000_1000;
    let ok = subpage_page(low) == page
        && subpage_page(high) == page
        && subpage_page(bar(0x9000_0c00, 0x400)) == page
        // Another BAR in the other half shares the page; neighbours do not.
        && shares_page(&page, [high].into_iter())
        && shares_page(&page, [bar(0x8fff_f000, 0x2000)].into_iter())
        && !shares_page(&page, [bar(0x9000_1000, 0x1000), bar(0x8fff_f000, 0x1000)].into_iter())
        && !shares_page(&page, core::iter::empty())
        // DOS-181: kernel register access to a 2 KiB ABAR checks its whole
        // page, so the page-granular platform rules can pass; a page-sized
        // or larger BAR is checked as itself.
        && register_span(low) == Some(page.clone())
        && register_span(high) == Some(page.clone())
        && register_span(bar(0x9000_0000, 0x2000)) == Some(0x9000_0000..0x9000_2000)
        && register_span(bar(u64::MAX & !0xfff, 0x2000)).is_none();
    if !ok {
        crate::println!("TEST: pci sub-page BAR model failed");
    }
    ok && test_subpage_denial_text(low, high, page)
}

/// DOS-160: a BAR may not touch a small reserved range, and may lie inside a
/// large one only as a whole (a firmware-described address window).
#[cfg(feature = "selftest")]
fn test_reserved_ranges() -> bool {
    use crate::limine::{MemmapEntry, MEMMAP_ACPI_RECLAIMABLE, MEMMAP_RESERVED};
    let reserved = |base, length| MemmapEntry { base, length, kind: MEMMAP_RESERVED };
    let small = [reserved(0x9000_4000, 0x1000)];
    let window = [reserved(0x8000_0000, 0x1000_0000)];
    let edge = [reserved(0x9000_0000, RESERVED_WINDOW_MIN)];
    let short = [reserved(0x9000_0000, RESERVED_WINDOW_MIN - PAGE_SIZE)];
    let other = [MemmapEntry { base: 0x9000_4000, length: 0x1000, kind: MEMMAP_ACPI_RECLAIMABLE }];
    let bar = 0x9000_0000..0x9001_0000;
    let hit = |range: &core::ops::Range<u64>, memmap: &[MemmapEntry]| {
        reserved_conflict(range.start, range.end, memmap).map(|entry| entry.base)
    };
    let cases = [
        // A small reservation inside the BAR, the BAR inside a small reservation.
        ("small inside BAR", hit(&bar, &small), Some(0x9000_4000)),
        ("BAR inside small", hit(&(0x9000_4000..0x9000_5000), &small), Some(0x9000_4000)),
        ("small touches end", hit(&(0x9000_0000..0x9000_4000), &small), None),
        // A window that holds the whole BAR, one the BAR crosses, one inside the BAR.
        ("inside window", hit(&bar, &window), None),
        ("crosses window end", hit(&(0x8fff_0000..0x9001_0000), &window), Some(0x8000_0000)),
        ("covers window", hit(&(0x8000_0000..0x9000_0000 + 0x1000_0000), &edge), Some(0x9000_0000)),
        // 256 KiB is a window, one page less is a reservation.
        ("exactly 256 KiB", hit(&bar, &edge), None),
        ("under 256 KiB", hit(&bar, &short), Some(0x9000_0000)),
        // Other kinds are `platform_mmio_denial`'s rule for owned memory.
        ("not reserved", hit(&bar, &other), None),
    ];
    let mut ok = true;
    for (name, got, want) in cases {
        if got != want {
            crate::println!("TEST: pci reserved range {name}: got {got:x?}, want {want:x?}");
            ok = false;
        }
    }
    let text = alloc::format!("{}", DenialText(&MmioDenial {
        reason: "BAR overlaps a firmware-reserved range", conflict: None,
        detail: Some(DenialDetail::memmap(&small[0])), subpage: None,
    }));
    let want = "BAR overlaps a firmware-reserved range [memmap reserved 0x90004000..0x90005000]";
    if text != want {
        crate::println!("TEST: pci reserved range text: got \"{text}\", want \"{want}\"");
        ok = false;
    }
    ok
}

/// #308: each sub-page rule names itself and what lies in the page, in the
/// exact text a real-hardware boot log shows.
#[cfg(feature = "selftest")]
fn test_subpage_denial_text(low: MemoryBar, high: MemoryBar, page: core::ops::Range<u64>) -> bool {
    use crate::limine::{MemmapEntry, MEMMAP_RESERVED};
    let text = |result: Result<(), (&'static str, DenialDetail)>| match result {
        Ok(()) => alloc::string::String::from("granted"),
        Err((reason, detail)) => alloc::format!("{}", DenialText(&MmioDenial {
            reason, conflict: None, detail: Some(detail), subpage: None,
        })),
    };
    let mut own = [None; 7];
    let reserved = [MemmapEntry { base: 0x8fff_0000, length: 0x1_0800, kind: MEMMAP_RESERVED }];
    let elsewhere = [MemmapEntry { base: 0x9000_1000, length: 0x1000, kind: MEMMAP_RESERVED }];
    let granted = text(subpage_check(&page, &own, &elsewhere, || true));
    let bridge = text(subpage_check(&page, &own, &[], || false));
    let memmap = text(subpage_check(&page, &own, &reserved, || true));
    own[6] = Some(high);
    let rom = text(subpage_check(&page, &own, &reserved, || true));
    own[3] = Some(high);
    let bar3 = text(subpage_check(&page, &own, &reserved, || true));
    let msix = alloc::format!("{}", DenialText(&MmioDenial {
        reason: "page contains MSI-X table or pending bits", conflict: None,
        detail: Some(DenialDetail { what: "MSI-X page", start: low.base, end: page.end }), subpage: None,
    }));
    let expected = [
        (granted.as_str(), "granted"),
        (bridge.as_str(), "sub-page BAR's page is outside an upstream bridge window [page 0x90000000..0x90001000]"),
        (memmap.as_str(), "sub-page BAR shares its page with firmware-described memory [memmap reserved 0x8fff0000..0x90000800]"),
        (rom.as_str(), "sub-page BAR shares its page with another BAR of this function [ROM 0x90000800..0x90001000]"),
        (bar3.as_str(), "sub-page BAR shares its page with another BAR of this function [BAR3 0x90000800..0x90001000]"),
        (msix.as_str(), "page contains MSI-X table or pending bits [MSI-X page 0x90000000..0x90001000]"),
    ];
    let mut ok = true;
    for (got, want) in expected {
        if got != want {
            crate::println!("TEST: pci sub-page denial text: got \"{got}\", want \"{want}\"");
            ok = false;
        }
    }
    ok
}

#[cfg(feature = "selftest")]
fn test_xhci_register_bounds() -> bool {
    let bar = MemoryBar { base: 0x9000_0000, size: 0x2000, prefetchable: false };
    let table = MsixRange { bar: 0, start: 0x1800, end: 0x1810 };
    let pba = MsixRange { bar: 1, start: 0x100, end: 0x108 };
    let msix = Ok(Some([table, pba]));
    let broken_table = MsixRange { end: 0x2008, ..table };
    xhci_register(bar, 0, msix, 0x17fc) == Some(0x9000_17fc)
        && xhci_register(bar, 0, msix, 0x1800).is_none()
        && xhci_register(bar, 0, msix, 0x180c).is_none()
        && xhci_register(bar, 0, msix, 0x1810) == Some(0x9000_1810)
        && xhci_register(bar, 0, msix, 0x100) == Some(0x9000_0100)
        && xhci_register(bar, 1, msix, 0x100).is_none()
        && xhci_register(bar, 0, msix, 0x1ffc) == Some(0x9000_1ffc)
        && xhci_register(bar, 0, msix, 0x2000).is_none()
        && xhci_register(bar, 0, msix, u64::MAX - 3).is_none()
        && xhci_register(bar, 0, Err(()), 0).is_none()
        && xhci_register(bar, 0, Ok(Some([broken_table, pba])), 0).is_none()
}

#[cfg(feature = "selftest")]
fn test_bar_probe() -> bool {
    use core::cell::Cell;

    let original = [0x8000_000c, 1, 0x9000_0000, 0x1001, 0, 0];
    let masks = [0xffff_c00c, u32::MAX, 0xffff_f000, 0, 0, 0];
    let values = Cell::new(original);
    let command = Cell::new(COMMAND_DECODE);
    let changed_while_enabled = Cell::new(false);
    let result = probe_bars(
        false,
        6,
        |write| {
            if let Some(value) = write {
                command.set(value);
            }
            command.get()
        },
        |slot, write| {
            let mut current = values.get();
            if let Some(value) = write {
                changed_while_enabled.set(changed_while_enabled.get() || command.get() != 0);
                current[slot] = value;
                values.set(current);
            }
            if current[slot] == u32::MAX { masks[slot] } else { current[slot] }
        },
    );
    let Ok(BarInventory { bars, .. }) = result else { return false };
    let active = probe_bars(
        false,
        6,
        |write| {
            assert!(write.is_none());
            COMMAND_MASTER | COMMAND_DECODE
        },
        |_, _| unreachable!(),
    );
    active == Err(ProbeError::Unavailable)
        && memory_bar(0, None, 0xffff_f000).is_none() // Implemented but unassigned.
        && memory_bar(0x9000_0000, None, 0).is_none() // Nonzero base, zero size mask.
        && !changed_while_enabled.get()
        && command.get() == COMMAND_DECODE
        && values.get() == original
        && bars == [
            Some(MemoryBar { base: 0x1_8000_0000, size: 0x4000, prefetchable: true }),
            None,
            Some(MemoryBar { base: 0x9000_0000, size: 0x1000, prefetchable: false }),
            None,
            None,
            None,
        ]
        && exclusion_pages(MsixRange { bar: 0, start: 0xff8, end: 0x1008 }, &bars)
            == Some((0x1_8000_0000, 0x1_8000_2000))
        && exclusion_pages(MsixRange { bar: 2, start: 0xff8, end: 0x1000 }, &bars)
            == Some((0x9000_0000, 0x9000_1000))
        && exclusion_pages(MsixRange { bar: 2, start: 0xff8, end: 0x1008 }, &bars).is_none()
        && exclusion_pages(MsixRange { bar: 1, start: 0, end: 16 }, &bars).is_none()
        && exclusion_pages(MsixRange { bar: 3, start: 0, end: 16 }, &bars).is_none()
}

#[cfg(feature = "selftest")]
fn test_bridge_windows() -> bool {
    let mmio = MemoryBar { base: 0x8000_0000, size: 0x10_0000, prefetchable: false };
    let high = MemoryBar { base: 0x2_8000_0000, prefetchable: true, ..mmio };
    let forwards = |command, memory, prefetch, bar: MemoryBar| {
        bridge_forwards(
            |reg| match reg {
                4 => command,
                0x20 => memory,
                0x24 => prefetch,
                0x28 | 0x2c => 2,
                _ => unreachable!(),
            },
            bar, bar.base, bar.base + bar.size,
        )
    };
    probe_layout(0x060000, 0).is_none()
        && probe_layout(0x060001, 0).is_none()
        && probe_layout(0x060100, 0).is_none()
        && probe_layout(0x060100, 1).is_none()
        && no_programmed_bars(0x80, |_| 0)
        && no_programmed_bars(1, |offset| match offset {
            0x10 | 0x14 | 0x38 => 0,
            _ => panic!("read-only inventory touched a bridge routing register"),
        })
        && no_programmed_bars(0, |offset| match offset {
            0x10 => 4, 0x18 => 0xc, 0x20 => 1, _ => 0,
        })
        && !no_programmed_bars(0, |offset| match offset { 0x10 => 4, 0x14 => 1, _ => 0 })
        && !no_programmed_bars(0, |offset| if offset == 0x24 { 4 } else { 0 })
        && boot_bar_plan(0x060100, 0, |offset| if offset == 0x10 { 0x8000_0000 } else { 0 })
            == BootBarPlan::ReadOnly(ProbeError::BridgeRequiresContinuousDecode)
        && !no_programmed_bars(0, |offset| u32::from(offset == 0x30))
        && !no_programmed_bars(2, |_| 0)
        && !no_programmed_bars(0, |_| u32::MAX)
        && probe_layout(0x060400, 1) == Some((2, 0x38))
        && forwards(2, 0x8000_8000, 0, mmio)
        && !forwards(0, 0x8000_8000, 0, mmio)
        && !forwards(2, 0x8000_8000, 0, MemoryBar { size: 0x10_1000, ..mmio })
        && !forwards(2, 0x7ff0_8000, 0, mmio)
        && forwards(2, 0, 0x8001_8001, high)
        && !forwards(2, 0, 0x8001_8001, MemoryBar { prefetchable: false, ..high })
        && bridge_memory_window(0xfff1_fff1, u32::MAX, u32::MAX, true).is_none()
        && bridge_memory_window(0x8000_8001, 0, 0, true).is_none()
}

#[cfg(feature = "selftest")]
fn test_boot_bridge_inventory() -> bool {
    use core::cell::Cell;

    let original = [0x8000_0000, 0x9000_0000, 0x9100_0001];
    let masks = [0xfff0_0000, 0xffff_f000, 0xffff_8000];
    let registers = Cell::new(original);
    let command = Cell::new(COMMAND_DECODE | COMMAND_MASTER);
    let expected_decode = Cell::new(true);
    let inventory = probe_bars(
        true,
        2,
        |write| {
            if let Some(value) = write {
                command.set(value);
            }
            command.get()
        },
        |slot, write| {
            // Type 1 has only two BARs, plus the separate ROM register.
            let index = match slot {
                0 | 1 => slot,
                6 => 2,
                _ => panic!("bridge sizing touched bus configuration"),
            };
            let mut values = registers.get();
            if let Some(value) = write {
                expected_decode.set(expected_decode.get() && command.get() == COMMAND_MASTER);
                values[index] = if value == u32::MAX || (slot == 6 && value == !0x7ff) {
                    masks[index]
                } else {
                    value
                };
                registers.set(values);
            }
            values[index]
        },
    );
    let Ok(inventory) = inventory else { return false };
    expected_decode.get()
        && command.get() == COMMAND_DECODE | COMMAND_MASTER
        && registers.get() == original
        && inventory.bars[0].is_some_and(|bar| bar.size == 0x10_0000)
        && inventory.bars[1].is_some_and(|bar| bar.size == PAGE_SIZE)
        && inventory.bars[2..].iter().all(Option::is_none)
        && inventory.rom == Some(MemoryBar { base: 0x9100_0000, size: 0x8000, prefetchable: false })
}

#[cfg(feature = "selftest")]
fn test_truncated_64_bit_bar() -> bool {
    use core::cell::Cell;
    let command = Cell::new(COMMAND_DECODE);
    let result = probe_bars(
        false,
        6,
        |write| {
            if let Some(value) = write {
                command.set(value);
            }
            command.get()
        },
        |slot, write| {
            assert!(slot < 6 && write.is_none());
            if slot == 5 { 0x8000_0004 } else { 1 }
        },
    );
    result == Err(ProbeError::UnsupportedBar { slot: 5, value: 0x8000_0004 }) && command.get() == COMMAND_DECODE
}

#[cfg(feature = "selftest")]
fn test_fixed_decode_bits() -> bool {
    use core::cell::Cell;
    let command = Cell::new(COMMAND_DECODE);
    let touches = Cell::new(0);
    let run = |fixed| {
        probe_bars(
            true, 6,
            |write| {
                if let Some(value) = write { command.set(value | fixed); }
                command.get()
            },
            |_, write| {
                touches.set(touches.get() + usize::from(write.is_some()));
                0
            },
        )
    };
    let io_ok = run(1).is_ok() && command.get() == COMMAND_DECODE && touches.get() != 0;
    touches.set(0);
    let memory_denied = run(2) == Err(ProbeError::DecodeReadback { requested: 0, actual: 2 })
        && command.get() == COMMAND_DECODE && touches.get() == 0;
    io_ok && memory_denied
}

#[cfg(feature = "selftest")]
fn test_probe_restore_failure() -> bool {
    use core::cell::Cell;

    let command = Cell::new(COMMAND_DECODE);
    let restored_halves = Cell::new(0);
    let bar_failure = probe_bars(
        false,
        6,
        |write| {
            if let Some(value) = write {
                command.set(value);
            }
            command.get()
        },
        |slot, write| {
            assert!(slot < 2);
            match write {
                None => if slot == 0 { 0x8000_0004 } else { 1 },
                Some(u32::MAX) => u32::MAX,
                Some(value) => {
                    restored_halves.set(restored_halves.get() | (1 << slot));
                    if slot == 1 { 0 } else { value }
                }
            }
        },
    );
    let bar_failed_closed = bar_failure == Err(ProbeError::RestoreBar(0))
        && command.get() == 0
        && restored_halves.get() == 3;

    command.set(COMMAND_DECODE);
    let command_failure = probe_bars(
        false,
        6,
        |write| {
            if let Some(value) = write {
                // Refuse to restore the complete original value.
                command.set(value & !1);
            }
            command.get()
        },
        |_, write| write.unwrap_or(1), // Only I/O BARs.
    );
    bar_failed_closed && command_failure == Err(ProbeError::RestoreCommand) && command.get() == 0
}

#[cfg(feature = "selftest")]
fn test_msix_ranges() -> bool {
    let mut config = [0u32; 64];
    config[1] = 1 << 20;
    config[0x34 / 4] = 0x40;
    config[0x40 / 4] = 0x0040_0011; // 65 vectors.
    config[0x44 / 4] = 0xff8;
    config[0x48 / 4] = 0x2002;
    let expected = [
        MsixRange {
            bar: 0,
            start: 0xff8,
            end: 0x1408,
        },
        MsixRange {
            bar: 2,
            start: 0x2000,
            end: 0x2010,
        },
    ];
    let parse = |config: &[u32; 64]| msix_ranges(|offset| config[offset / 4], 0);
    if parse(&config) != Ok(Some(expected)) {
        return false;
    }
    // Both the list head and each link carry reserved low bits.
    config[0x34 / 4] = 0x43;
    config[0x40 / 4] |= 0x6300;
    config[0x60 / 4] = 0x01;
    if parse(&config) != Ok(Some(expected)) {
        return false;
    }
    config[0x60 / 4] = 0x4301; // Cycle with different low bits.
    if parse(&config).is_ok() {
        return false;
    }
    config[0x60 / 4] = 0x3f01; // Link masks to below the valid range.
    if parse(&config).is_ok() {
        return false;
    }
    config[0x60 / 4] = 0x11; // Duplicate MSI-X capability.
    if parse(&config).is_ok() {
        return false;
    }
    config[0x34 / 4] = 0x40;
    config[0x40 / 4] = 0x0040_0011;
    config[0x48 / 4] = 0x2006;
    if parse(&config).is_ok() {
        return false;
    }
    config[0x48 / 4] = 0x2002;
    config[0x40 / 4] |= 0x4000; // Self-loop after the MSI-X record.
    if parse(&config).is_ok() {
        return false;
    }
    config[0x34 / 4] = 0xfc;
    config[0xfc / 4] = 0x11; // Truncated single record.
    if parse(&config).is_ok() {
        return false;
    }
    config[0x34 / 4] = 0;
    if parse(&config).is_ok() {
        return false;
    }
    config[1] = 0;
    parse(&config) == Ok(None)
}

#[cfg(feature = "selftest")]
fn test_msi_preconditions() -> bool {
    let original = COMMAND_MEMORY | COMMAND_MASTER;
    let expected = original | COMMAND_INTX_DISABLE;
    let refused = disable_intx(|write| {
        if let Some(value) = write {
            assert_eq!(value, expected);
        }
        original
    });
    let accepted = disable_intx(|write| write.unwrap_or(original));
    !refused && accepted
        && !disable_intx(|write| {
            assert!(write.is_none());
            u16::MAX
        })
        && halves(0xff_ffff_f040) == (0xffff_f040, 0xff)
        && super::msi::test()
        && fixed_test()
}

#[cfg(feature = "selftest")]
fn test_activation_failures() -> bool {
    let command = COMMAND_MEMORY | 1;
    let preconditions = arm_bus_master(command, Some(ENABLE_NO_SNOOP), true, |_| {
        panic!("No Snoop must prevent the Command write")
    });
    let missing_bit = arm_bus_master(command, Some(0), true, |value| {
        assert_eq!(value, command | COMMAND_MASTER);
        command
    });
    let unavailable = arm_bus_master(command, Some(0), true, |_| u16::MAX);
    let without_pcie = pcie_device_control(|_| 0).ok() == Some(None)
        && arm_bus_master(command, None, true, |value| value).is_ok();
    let malformed = pcie_device_control(|reg| if reg == 4 { 1 << 20 } else { 0 }).is_err();
    without_pcie && malformed && preconditions == Err(BusMasterError::Preconditions)
        && missing_bit == Err(BusMasterError::Readback)
        && unavailable == Err(BusMasterError::Readback)
}

/// Which cards' real configuration a guest's driver reaches, and what it can write there: two registers, and no other device's.
#[cfg(feature = "selftest")]
fn test_broadcom_writes() -> bool {
    #[cfg(all(feature = "hypervisor", target_arch = "x86_64"))]
    {
        let Some(real) = FUNCTIONS.lock().first().copied() else { return false };
        let card = |vendor, class, guest| is_broadcom_wifi(&Function { vendor, product: 0x43ba, class, guest, ..real });
        let cards = card(0x14e4, 0x028000, Some(DriverClass::Lent))
            && !card(0x14e4, 0x020000, Some(DriverClass::Lent))
            && !card(0x8086, 0x028000, Some(DriverClass::Lent))
            // One that no guest has a driver for.
            && !card(0x14e4, 0x028000, None);
        let mut allowed = 0;
        for offset in 0..0x1004 {
            for value in [0, 1, 2, 0x800, 0x1801_1000, 0x1801_1004, u32::MAX] {
                if broadcom_may_write(offset, value) {
                    allowed += 1;
                    if !matches!((offset, value), (0x80, 0 | 0x1801_1000) | (0x98, 1)) {
                        return false;
                    }
                }
            }
        }
        cards && allowed == 3
    }
    #[cfg(not(all(feature = "hypervisor", target_arch = "x86_64")))]
    true
}

/// The USB-C port of a card that the guest of a driver package has, or is about to have, is not given out, and the card not while the port is in use.
#[cfg(all(feature = "selftest", feature = "hypervisor", target_arch = "x86_64"))]
fn test_parts_of_graphics(rtx: &Function, known: bool) -> bool {
    let card = Function { function: 0, package: Some(0), assigned: false, quarantine: None, ..*rtx };
    let port = Function { function: 2, class: XHCI_CLASS, guest: None, package: None, ..card };
    let taken = |function: &Function| Function { assigned: true, ..*function };
    let elsewhere = Function { device: port.device ^ 1, ..port };
    let in_use = |card: &Function, function: &Function| part_of_graphics(&[*card, port, elsewhere], function) == Some(card.address());
    let stands = |port: &Function| group_taken(&[card, *port], &card) == Some(port.address());
    // Nobody has started the package: Toren's own driver has the port.
    !in_use(&card, &port)
        && in_use(&taken(&card), &port) == known
        // One of the system's that is lent, and a port of something else.
        && in_use(&Function { package: None, ..taken(&card) }, &port) == known
        && !in_use(&taken(&card), &elsewhere)
        && !in_use(&taken(&card), &card)
        && stands(&taken(&port)) == known
        && !stands(&port)
        // With an IOMMU, what nobody knows to be apart counts as reached: these cards are not in the computer.
        && stands(&taken(&elsewhere)) == (known
            && !super::iommu::shielded(card.address()).is_err_and(NotLent::reaches_all)
            && super::iommu::together(card.address(), elsewhere.address()))
}

/// Which graphics cards a guest can have, which of their registers it never maps, and what it writes to their real configuration.
#[cfg(feature = "selftest")]
fn test_second_graphics() -> bool {
    #[cfg(all(feature = "hypervisor", target_arch = "x86_64"))]
    {
        let Some(real) = FUNCTIONS.lock().first().copied() else { return false };
        let card = |vendor, product, class| Function {
            vendor, product, class, guest: guest_for(class).map(|(guest, _)| guest), bars: [None; 6], ..real
        };
        let known = crate::display::firmware_picture().is_some();
        let lent = |vendor, product, class, picture| guest_for(class).is_some_and(|(guest, _)| guest == DriverClass::Graphics)
            && is_second_graphics(&card(vendor, product, class), picture);
        // An RTX 2060, as a card with and without connectors.
        let cards = lent(0x10de, 0x1f11, 0x030000, false) == known
            && lent(0x10de, 0x1f11, 0x030200, false) == known
            // Toren's picture is on it.
            && !lent(0x10de, 0x1f11, 0x030000, true)
            // Its sound, an RTX 50, and Intel's.
            && !lent(0x10de, 0x10f9, 0x040300, false)
            && !lent(0x10de, 0x2c02, 0x030000, false)
            && !lent(0x8086, 0x3e9b, 0x030000, false);
        let rtx = card(0x10de, 0x1f11, 0x030000);
        let kept = kept_registers(&rtx, 0) == known.then_some(0x8_8000..0x8_c000)
            && kept_registers(&rtx, 1).is_none()
            && kept_registers(&card(0x8086, 0x10c9, 0x020000), 0).is_none()
            // No guest has a driver for it, and a sound controller that Toren cannot stop.
            && driver_class(&Function { guest: None, ..rtx }).is_none()
            && driver_class(&card(0x8086, 0xa171, 0x040300)).is_none() == (real.device == 3)
            && driver_class(&card(0x1022, 0x7445, 0x040100)).is_none();
        let allowed = (0..0x1004).flat_map(|offset| [0, 1, u32::MAX].map(|value| (offset, value)))
            .filter(|&(offset, value)| graphics_may_write(offset, value));
        cards && kept && allowed.eq([(0x704, 0)]) && test_parts_of_graphics(&rtx, known)
    }
    #[cfg(not(all(feature = "hypervisor", target_arch = "x86_64")))]
    true
}

#[cfg(feature = "selftest")]
fn test_reset_without_pcie_status() -> bool {
    use core::cell::Cell;
    let calls = Cell::new(0);
    let no_read = |_| panic!("a device without PCIe must not read a TP register");
    let success = verify_dma_reset(None, || COMMAND_MEMORY, no_read, || {
        calls.set(calls.get() + 1);
        Ok(())
    });
    let failure = verify_dma_reset(None, || COMMAND_MEMORY, no_read, || {
        calls.set(calls.get() + 1);
        Err(())
    });
    let still_master = verify_dma_reset(None, || COMMAND_MASTER, no_read, || {
        panic!("reset issued with bus mastering enabled")
    });
    success == Ok(()) && failure == Err(()) && still_master == Err(()) && calls.get() == 2
}

#[cfg(feature = "selftest")]
fn test_alias_deadlines() -> bool {
    let access = AliasAccess::Wait(RETIRE_ALIAS_TIMEOUT_NS);
    let after_reset_wait = 1_000_000_000;
    AliasAccess::Immediate.deadline(|| panic!("Immediate access needs no clock")).is_none()
        && access.deadline(|| 0) == Some(RETIRE_ALIAS_TIMEOUT_NS)
        && access.deadline(|| after_reset_wait) == Some(after_reset_wait + RETIRE_ALIAS_TIMEOUT_NS)
}

#[cfg(feature = "selftest")]
fn test_no_snoop() -> bool {
    let run = |initial, writable| {
        let mut control = initial;
        let mut written = None;
        let verified = clear_no_snoop(|write| {
            if let Some(value) = write {
                written = Some(value);
                if writable {
                    control = value;
                }
            }
            control
        });
        (verified, written)
    };
    let other_bits = 0x4127;
    run(other_bits, false) == (true, None)
        && run(other_bits | ENABLE_NO_SNOOP, true) == (true, Some(other_bits))
        && run(other_bits | ENABLE_NO_SNOOP, false) == (false, Some(other_bits))
        && run(u16::MAX, true) == (false, None)
}

#[cfg(feature = "selftest")]
fn test_usb_port_return_deadline() -> bool {
    let waits = core::cell::Cell::new(0u64);
    let run = |release_after| {
        waits.set(0);
        let finished = wait_for_usb_port_returns(
            || waits.get() < release_after,
            || 5_000_000_000 + waits.get() * 1_000_000_000,
            || waits.set(waits.get() + 1),
        );
        (finished, waits.get())
    };
    run(0) == (true, 0)
        && run(2) == (true, 2)
        && run(3) == (true, 3)
        && run(4) == (false, 3)
}

#[cfg(feature = "selftest")]
fn test_pcie_drain() -> bool {
    use core::cell::Cell;

    let register = |first: u8, capability: u32| {
        pcie_device_control(|reg| match reg {
            4 => 1 << 20,
            0x0c => 0,
            0x34 => u32::from(first),
            0x40 | 0xf8 => capability,
            _ => panic!("read outside the test PCIe capability"),
        })
    };
    let run = |status| {
        let elapsed = Cell::new(0);
        let result = wait_for_drain(
            || match status {
                0 if elapsed.get() >= 700 => 0,
                2 => u32::MAX,
                _ => PCIE_TRANSACTIONS_PENDING,
            },
            |ms| elapsed.set(elapsed.get() + ms),
        );
        (result, elapsed.get())
    };
    let pcie = 0x0002_0010; // PCIe v2, no next capability.
    register(0x43, pcie) == Ok(Some(0x48))
        && register(0xf8, pcie) == Err(DrainError::ConfigUnavailable)
        && register(0x40, pcie | 0x4000) == Err(DrainError::ConfigUnavailable)
        && register(0x40, 0x01) == Ok(None)
        && transactions_pending(0) == Ok(false)
        && transactions_pending(u32::MAX) == Err(DrainError::ConfigUnavailable)
        && run(0) == (Ok(()), 700)
        && run(1) == (Err(DrainError::Timeout), 700)
        && run(2) == (Err(DrainError::ConfigUnavailable), 100)
}

#[cfg(feature = "selftest")]
pub fn test_scan() -> bool {
    let region = Region {
        base: 0x8000_0000,
        segment: 0,
        first_bus: 2,
        last_bus: 4,
    };
    let mut found = Vec::new();
    let mut visited = 0u8;
    let mut refused = 0;
    let result = scan_with(region, &mut found, |bus| {
        if !(2..=4).contains(&bus) || visited & (1 << bus) != 0 {
            return None;
        }
        visited |= 1 << bus;
        Some(move |device, function, reg| {
            let bridge = match (bus, device, function) {
                (2, 0, 0) => Some(0x0004_0302), // Valid bridge to bus 3.
                (2, 1, 0) => Some(0x00ff_ff02), // Outside the MCFG window.
                (3, 0, 0) => Some(0x0004_0203), // Loop back toward the root.
                (3, 1, 0) => Some(0x0004_0402), // Wrong primary bus.
                (3, 2, 0) => Some(0x0003_0403), // Secondary after subordinate.
                (3, 4, 0) => Some(0x0000_0003), // Not set up by the firmware.
                _ => None,
            };
            if let Some(buses) = bridge {
                return match reg {
                    0 => 0x1111_1234,
                    8 => 0x0604_0000,
                    0x0c => 0x0001_0000,
                    0x18 => buses,
                    _ => 0,
                };
            }
            match (bus, device, function, reg) {
                // A higher function without function zero is not probed.
                (2, 2, 1, 0) => 0x2222_1234,
                (3, 3, 0 | 1, 0) => 0x3333_1234,
                (3, 3, 0, 0x0c) => 0x0080_0000,
                (3, 3, 0 | 1, _) => 0,
                _ => u32::MAX,
            }
        })
    }, |_, _, _, _| refused += 1);
    // A log from a real computer is to say which one failed.
    let parts: &[(&str, fn() -> bool)] = &[
        ("pci_xhci", super::pci_xhci::test),
        ("pci_ahci", super::pci_ahci::test),
        #[cfg(target_arch = "x86_64")]
        ("pci_ehci", super::pci_ehci::test),
        ("pci_nvme", super::pci_nvme::test),
        ("pci_sdhci", super::pci_sdhci::test),
        ("pci_gem", super::pci_gem::test),
        ("pci_lpss", super::pci_lpss::test),
        ("xhci_register_bounds", test_xhci_register_bounds),
        ("subpage_bar", test_subpage_bar),
        ("reserved_ranges", test_reserved_ranges),
        ("bar_probe", test_bar_probe),
        ("bridge_windows", test_bridge_windows),
        ("boot_bridge_inventory", test_boot_bridge_inventory),
        ("truncated_64_bit_bar", test_truncated_64_bit_bar),
        ("fixed_decode_bits", test_fixed_decode_bits),
        ("probe_restore_failure", test_probe_restore_failure),
        ("pcie_drain", test_pcie_drain),
        ("usb_port_return_deadline", test_usb_port_return_deadline),
        ("no_snoop", test_no_snoop),
        ("activation_failures", test_activation_failures),
        ("reset_without_pcie_status", test_reset_without_pcie_status),
        ("broadcom_writes", test_broadcom_writes),
        ("second_graphics", test_second_graphics),
        ("msi_preconditions", test_msi_preconditions),
        ("pci_irq_interrupt_budget", super::pci_irq::test_interrupt_budget),
        ("alias_deadlines", test_alias_deadlines),
        ("msix_ranges", test_msix_ranges),
        ("scan_limit", test_scan_limit),
    ];
    let mut ok = true;
    for (name, part) in parts {
        if !part() {
            crate::test::line(format_args!("pci {name} FAILED"));
            ok = false;
        }
    }
    let scan = result == Ok(Bridges { seen: 6, unset: 1, refused: 4 })
        && refused == 4
        && visited == (1 << 2 | 1 << 3)
        && found.len() == 8
        && !found.iter().any(|f| f.product == 0x2222)
        && found
            .iter()
            .any(|f| f.bus == 3 && f.device == 3 && f.function == 1);
    if !scan {
        crate::test::line(format_args!("pci scan FAILED"));
    }
    ok && scan
}

/// More functions than there is room for: 256 on each of five buses.
#[cfg(feature = "selftest")]
fn test_scan_limit() -> bool {
    let region = Region { base: 0x8000_0000, segment: 0, first_bus: 0, last_bus: 4 };
    let mut found = Vec::new();
    scan_with(region, &mut found, |bus| {
        Some(move |device, function, reg| match reg {
            0 => 0x1111_1234,
            8 if device == 0 && function == 0 && bus < 4 => 0x0604_0000,
            0x0c if device == 0 && function == 0 && bus < 4 => 0x0081_0000,
            0x0c => 0x0080_0000,
            0x18 => 0x0004_0000 | u32::from(bus + 1) << 8 | u32::from(bus),
            _ => 0,
        })
    }, |_, _, _, _| ()) == Err("over 1024 functions")
        && found.len() == MAX_FUNCTIONS
}

#[cfg(feature = "selftest")]
fn test_mmio_ecam_guard() -> bool {
    use crate::cap::CapError;

    let mcfg = super::pci_host();
    let Some(region) = mcfg.regions[..mcfg.count].first() else { return false };
    let (base, end) = region.extent();
    let Some(before) = base.checked_sub(PAGE_SIZE) else { return false };
    let bar = |base, size| MemoryBar { base, size, prefetchable: false };
    // These are synthetic BAR descriptors. The test never writes PCI
    // configuration or attempts to install a mapping.
    bar(base, PAGE_SIZE).mmio_interval(0, PAGE_SIZE) == Err(CapError::Denied)
        && bar(before, 2 * PAGE_SIZE).mmio_interval(0, PAGE_SIZE) == Err(CapError::Denied)
        && bar(end - PAGE_SIZE, 2 * PAGE_SIZE).mmio_interval(PAGE_SIZE, PAGE_SIZE) == Err(CapError::Denied)
        && bar(before, PAGE_SIZE).mmio_interval(0, PAGE_SIZE) == Ok(before..base)
}

/// The kinds of controller that a disk can sit behind.
#[derive(Clone, Copy)]
pub enum DiskBus {
    /// A virtual machine's.
    Virtio,
    Ahci,
    Nvme,
    /// A memory card.
    Sd,
}

/// The controllers for one kind of disk, in enumeration order.
pub fn disk_controllers(bus: DiskBus) -> alloc::vec::Vec<(u16, u8, u8, u8)> {
    let class = match bus {
        DiskBus::Virtio => DriverClass::VirtioBlock,
        DiskBus::Ahci => DriverClass::Ahci,
        DiskBus::Nvme => DriverClass::Nvme,
        DiskBus::Sd => DriverClass::Sdhci,
    };
    FUNCTIONS.lock().iter()
        .filter(|f| driver_class(f) == Some(class))
        .map(|f| (f.segment, f.bus, f.device, f.function))
        .collect()
}

/// The xHCI controllers: a log is saved on a USB stick at one of them (`crate::usb_log`).
pub fn xhci_controllers() -> alloc::vec::Vec<(u16, u8, u8, u8)> {
    FUNCTIONS.lock().iter()
        .filter(|f| f.class == XHCI_CLASS)
        .map(|f| (f.segment, f.bus, f.device, f.function))
        .collect()
}

/// Print a hint for each storage controller in IDE or RAID mode: Toren
/// has no driver for those modes, but uses the same SATA controller in
/// AHCI mode.
pub fn sata_mode_hints() {
    for f in FUNCTIONS.lock().iter() {
        if let Some(mode) = super::pci_ahci::other_sata_mode(f.class) {
            crate::println!(
                "Disk: {:04x}:{:02x}:{:02x}.{} storage controller in {mode} mode has no driver. \
                 If it is a SATA controller, set the SATA mode to AHCI in the firmware setup \
                 (prepare an installed Windows for the switch first, or it may not boot).",
                f.segment, f.bus, f.device, f.function
            );
        }
    }
}

/// The Intel LPSS I2C controllers on segment 0, bus 0 (where they always are, and where
/// `acpi-server` can match them to firmware by `_ADR`), with their input clock in Hz.
pub fn lpss_i2c_controllers() -> alloc::vec::Vec<((u16, u8, u8, u8), u32)> {
    FUNCTIONS.lock().iter()
        .filter(|f| f.segment == 0 && f.bus == 0)
        .filter_map(|f| Some(((f.segment, f.bus, f.device, f.function), super::pci_lpss::i2c_clock(f.vendor, f.product)?)))
        .collect()
}

/// The drivers that [`start_usb_input`] started. `None` until then: USB is off (`nousb`).
static USB_INPUT: Mutex<Option<alloc::vec::Vec<alloc::sync::Weak<crate::process::Process>>>> = Mutex::new(None);

/// End the drivers of [`start_usb_input`], which can be called again when they are gone.
/// `None` if it never ran.
pub fn stop_usb_input() -> Option<alloc::vec::Vec<alloc::sync::Arc<crate::process::Process>>> {
    let drivers = core::mem::take(USB_INPUT.lock().as_mut()?);
    let running: alloc::vec::Vec<_> = drivers.iter().filter_map(alloc::sync::Weak::upgrade).collect();
    for driver in &running {
        driver.kill();
    }
    Some(running)
}

/// Default boot: one persistent USB host driver per xHCI controller, so a
/// USB keyboard works where there is no PS/2 (and next to it). The driver
/// keeps running, follows hotplug and feeds boot keyboard reports into the
/// same input path as PS/2. Returns how many drivers started.
pub fn start_usb_input() -> usize {
    use crate::programs;

    let Some(programs::Target::Module(module)) = programs::find_any("xhci-driver") else {
        crate::println!("USB: xhci-driver module missing, no USB keyboard");
        return 0;
    };
    let mut drivers = alloc::vec::Vec::new();
    for address in xhci_controllers() {
        match programs::start_pci_keyboard(module, address) {
            Ok(driver) => {
                crate::println!("USB: keyboard driver started for xHCI {:04x}:{:02x}:{:02x}.{}",
                    address.0, address.1, address.2, address.3);
                drivers.push(alloc::sync::Arc::downgrade(&driver));
            }
            Err(error) => crate::println!("USB: xHCI {:04x}:{:02x}:{:02x}.{} not started: {error:?}",
                address.0, address.1, address.2, address.3),
        }
    }
    let started = drivers.len();
    *USB_INPUT.lock() = Some(drivers);
    started
}

/// Default boot: the driver of the wired network port, if the machine has one that Toren has a
/// driver for. It runs until shutdown and offers `net-service` a link.
pub fn start_network() {
    use crate::programs;

    let found = FUNCTIONS.lock().iter().find(|f| driver_class(f) == Some(DriverClass::Gem)).map(Function::address);
    let Some(address) = found else { return };
    let Some(programs::Target::Module(module)) = programs::find_any("gem-driver") else {
        crate::println!("Network: gem-driver module missing, the network port is off");
        return;
    };
    let Some(link) = crate::net::driver_grant(crate::net::Driver::Wired) else { return };
    match programs::start_pci_service(module, address, "", &[link]) {
        Ok(_) => crate::println!("Network: driver started for the wired port"),
        Err(error) => crate::println!("Network: driver for the wired port not started: {error:?}"),
    }
}

pub fn boot_keyboard_probe() -> bool {
    use crate::{process::ExitStatus, programs};

    let first = FUNCTIONS.lock().iter().find(|f| f.class == XHCI_CLASS).copied();
    let Some(first) = first else {
        crate::println!("USB probe: no xHCI controller found");
        return false;
    };
    let mut index = 0;
    loop {
        let entry = FUNCTIONS.lock().get(index).copied();
        let Some(function) = entry else { break };
        index += 1;
        if function.class != XHCI_CLASS { continue; }
        crate::println!("USB probe: xHCI {:04x}:{:02x}:{:02x}.{} id={:04x}:{:04x} PCI capabilities",
            function.segment, function.bus, function.device, function.function, function.vendor, function.product);
        let mut read = |reg| read_ecam(function.config, reg as u64);
        let header = (read(0x0c) >> 16) as u8;
        let mut any = false;
        if walk_capabilities(&mut read, header, &mut |offset, id| {
            any = true;
            crate::println!("USB probe: PCI cap offset={offset:#04x} id={id:#04x}");
            Ok(())
        }).is_err() {
            crate::println!("USB probe: PCI capability list malformed");
        } else if !any {
            crate::println!("USB probe: PCI capability list empty");
        }
    }
    let address = (first.segment, first.bus, first.device, first.function);
    let Some(programs::Target::Module(module)) = programs::find_any("xhci-driver") else {
        crate::println!("USB probe: xhci-driver module missing");
        return false;
    };
    crate::println!("USB probe: starting xHCI at {:04x}:{:02x}:{:02x}.{}", address.0, address.1, address.2, address.3);
    BOOT_USB_MMIO_TRACE.store(true, core::sync::atomic::Ordering::Release);
    let result = match programs::start_pci_module(module, address, "keyboard-boot-probe") {
        Ok(driver) => match driver.wait(25_000) {
            Some(ExitStatus::Exited(0)) => {
                crate::println!("USB probe: keyboard input confirmed");
                true
            }
            Some(status) => {
                crate::println!("USB probe: driver ended with {status:?}");
                false
            }
            None => {
                crate::println!("USB probe: driver did not finish in 25 seconds");
                false
            }
        },
        Err(error) => {
            crate::println!("USB probe: could not start driver: {error:?}");
            false
        }
    };
    BOOT_USB_MMIO_TRACE.store(false, core::sync::atomic::Ordering::Release);
    result
}

#[cfg(feature = "selftest")]
pub fn test_xhci_driver(wrap: bool) -> bool {
    use crate::process::ExitStatus;
    use crate::programs;

    let Some(function) = FUNCTIONS.lock().iter().find(|f| f.class == XHCI_CLASS).copied()
    else { return false };
    let address = (function.segment, function.bus, function.device, function.function);
    let Some(programs::Target::Module(module)) = programs::find_any("xhci-driver") else { return false };
    let orphans = super::pci_dma::orphan_pages();
    let args = if wrap { "ep0-wrap-probe" } else { "hid-probe" };
    let Ok(driver) = programs::start_pci_module(module, address, args) else { return false };
    let status = driver.wait(8_000);
    let completed = status == Some(ExitStatus::Exited(0));
    if !completed {
        crate::println!("TEST: xhci_driver exit={status:?}");
    }
    let deadline = crate::sched::deadline_after_ms(3_000);
    let retired = loop {
        match claim(address) {
            Ok(_) => break true,
            Err(ClaimError::Busy) if crate::time::ticks() < deadline => crate::sched::sleep_ms(1),
            _ => break false,
        }
    };
    let command = read_ecam(function.config, 4) as u16;
    let clean = command != u16::MAX && command & COMMAND_MASTER == 0
        && super::pci_dma::orphan_pages() == orphans
        && !super::pci_dma::needs_reset(address)
        && super::pci_irq::test_route(function.config).is_none();
    crate::println!("TEST: xhci_driver completed={} retired={} clean={}", completed, retired, clean);
    completed && retired && clean
}

/// Run the virtio-blk driver's own test against the first modern virtio-blk
/// function, then check that retirement reset the device, cleared bus
/// mastering and left no DMA pages behind.
#[cfg(feature = "selftest")]
pub fn test_virtio_blk_driver() -> bool {
    test_block_driver(DriverClass::VirtioBlock, "virtio-blk-driver", "virtio_blk_driver")
}

/// The same for the AHCI driver on the first AHCI controller (MSI).
#[cfg(feature = "selftest")]
pub fn test_ahci_driver() -> bool {
    test_block_driver(DriverClass::Ahci, "ahci-driver", "ahci_driver")
}

/// The same for the NVMe driver on the first NVMe controller (MSI-X).
#[cfg(feature = "selftest")]
pub fn test_nvme_driver() -> bool {
    test_block_driver(DriverClass::Nvme, "nvme-driver", "nvme_driver")
}

/// The same for the driver of memory cards on the first SD host controller (without interrupts:
/// QEMU's has only the old kind).
#[cfg(feature = "selftest")]
pub fn test_sdhci_driver() -> bool {
    test_block_driver(DriverClass::Sdhci, "sdhci-driver", "sdhci_driver")
}

#[cfg(feature = "selftest")]
fn test_block_driver(class: DriverClass, name: &str, label: &str) -> bool {
    use crate::process::ExitStatus;
    use crate::programs;

    let Some(function) = FUNCTIONS.lock().iter()
        .find(|f| driver_class(f) == Some(class)).copied()
    else {
        crate::println!("TEST: {label} no {class:?} function");
        return false;
    };
    let address = (function.segment, function.bus, function.device, function.function);
    let Some(programs::Target::Module(module)) = programs::find_any(name) else { return false };
    let orphans = super::pci_dma::orphan_pages();
    // First a driver that exits with the device live and bus mastering on:
    // retirement must reset the device and reclaim its DMA without
    // quarantine. Then the same with a device that does not stop: only a reset of the whole
    // function helps, if it has one. Then the full test on the same, reassigned function.
    let mut ok = true;
    let resets = resets_itself(function.config).is_some();
    let asleep = test_sleep(&function);
    crate::println!("TEST: {label} resets_itself={resets} asleep={}", asleep.is_some());
    for (args, code, stuck) in [("selftest-abort", 3, false), ("selftest-abort", 3, true), ("selftest", 0, false)] {
        if stuck {
            if !resets {
                continue;
            }
            HALT_FAIL_FIXTURE.store(function.config, Ordering::Release);
        }
        let Ok(driver) = programs::start_pci_module(module, address, args) else { return false };
        let status = driver.wait(8_000);
        let completed = status == Some(ExitStatus::Exited(code));
        if !completed {
            crate::println!("TEST: {label} {args} exit={status:?}");
        }
        // The driver got it awake (DOS-301).
        if asleep.is_some_and(|state| read_ecam(function.config, state as u64) & 3 != 0) {
            crate::println!("TEST: {label} still asleep");
            ok = false;
        }
        let deadline = crate::sched::deadline_after_ms(3_000);
        let claimed = loop {
            match claim(address) {
                Ok(device) => break Some(device),
                Err(ClaimError::Busy) if crate::time::ticks() < deadline => crate::sched::sleep_ms(1),
                _ => break None,
            }
        };
        let retired = claimed.is_some();
        // virtio-blk bound MSI-X entry 0; retirement must have masked it
        // again and left MSI-X off (DOS-168); QEMU's NVMe has only MSI-X
        // too. AHCI uses MSI, which retirement turns off (checked through
        // the route below).
        let msix_off = !matches!(class, DriverClass::VirtioBlock | DriverClass::Nvme)
            || claimed.as_deref().is_some_and(test_msix_retired);
        // AHCI: the HBA reset at retirement stopped every port. NVMe: the
        // controller is disabled.
        let halted = match class {
            DriverClass::Ahci | DriverClass::Nvme | DriverClass::Sdhci => {
                let mut idle = false;
                let slot = match class {
                    DriverClass::Ahci => super::pci_ahci::ABAR,
                    DriverClass::Sdhci => super::pci_sdhci::BAR,
                    _ => super::pci_nvme::BAR,
                };
                let _ = bar_registers(&function, slot, AliasAccess::Immediate,
                    XhciWrite::ReadBack, |size, access| {
                        idle = match class {
                            DriverClass::Ahci => super::pci_ahci::test_idle(size, access),
                            DriverClass::Sdhci => super::pci_sdhci::test_idle(access),
                            _ => super::pci_nvme::test_idle(access),
                        };
                        Ok::<(), ()>(())
                    });
                idle
            }
            _ => true,
        };
        drop(claimed);
        let command = read_ecam(function.config, 4) as u16;
        let entry = FUNCTIONS.lock().iter().find(|f| f.config == function.config).copied();
        let clean = command != u16::MAX && command & COMMAND_MASTER == 0
            && super::pci_dma::orphan_pages() == orphans
            && !super::pci_dma::needs_reset(address)
            && super::pci_irq::test_route(function.config).is_none()
            && entry.is_some_and(|f| f.quarantine.is_none());
        crate::println!("TEST: {label} {args} stuck={stuck} completed={completed} retired={retired} clean={clean} msix_off={msix_off} halted={halted}");
        ok &= completed && retired && clean && msix_off && halted && HALT_FAIL_FIXTURE.load(Ordering::Acquire) == 0;
    }
    ok
}

/// MSI-X is disabled with the function masked, and table entry 0 masked.
#[cfg(feature = "selftest")]
fn test_msix_retired(device: &Device) -> bool {
    let function = FUNCTIONS.lock()[device.index];
    let mut read = |reg| read_ecam(function.config, reg as u64);
    let header = (read(0x0c) >> 16) as u8;
    let Ok(Some(cap)) = conventional_capability(&mut read, header, 0x11) else { return false };
    let control = (read(cap) >> 16) as u16;
    let Some((table, _)) = device.msix_table(&FUNCTIONS.lock(), &function) else { return false };
    control & (MSIX_CONTROL_ENABLE | MSIX_FUNCTION_MASK) == MSIX_FUNCTION_MASK
        && matches!(msix_entries(table, 0..1, AliasAccess::Immediate, |_, entry| {
            entry.read(3) & MSIX_VECTOR_MASKED != 0
        }), Ok(true))
}

/// A device that its driver's class cannot stop: it is left as the driver had it.
#[cfg(feature = "selftest")]
static HALT_FAIL_FIXTURE: AtomicU64 = AtomicU64::new(0);

#[cfg(feature = "selftest")]
static RESET_FAIL_FIXTURE: AtomicU64 = AtomicU64::new(0);

#[cfg(feature = "selftest")]
fn test_legacy_reset_failure(function: Function) -> bool {
    use crate::mm::frame::{PageState, page_state};
    use super::pci_dma::{allocate, orphan_pages, publish};

    let address = (function.segment, function.bus, function.device, function.function);
    let Ok((device, _, root)) = assign(address) else { return false };
    let charge = alloc::sync::Arc::new(AtomicU64::new(0));
    let before = orphan_pages();
    let Some(phys) = allocate(address, 0, false, &charge, 1).and_then(|id| publish(&id)) else {
        cancel_assignment(&device, root);
        return false;
    };
    // Behind an IOMMU the device is cut off, so the page is free although the reset failed.
    let cut_off = super::dma_translates(address);
    if cut_off && (super::dma_address(address, phys, PAGE_SIZE).is_none() || !super::dma_attach(address)) {
        return false;
    }
    RESET_FAIL_FIXTURE.store(function.config, Ordering::Release);
    cancel_assignment(&device, root);
    drop(device);

    let deadline = crate::sched::deadline_after_ms(3_000);
    let quarantined = loop {
        let entry = FUNCTIONS.lock().iter().find(|f| f.config == function.config).copied();
        if let Some(entry) = entry && !entry.assigned {
            break entry.quarantine == Some(Quarantine::DmaRetained);
        }
        if crate::time::ticks() >= deadline { break false; }
        crate::sched::sleep_ms(1);
    };
    let reset_attempted = RESET_FAIL_FIXTURE.swap(0, Ordering::AcqRel) == 0;
    let pinned = page_state(phys) == PageState::Allocated && orphan_pages() == before + 1
        && charge.load(Ordering::Acquire) == 0;
    let freed = orphan_pages() == before && charge.load(Ordering::Acquire) == 0;
    crate::println!("TEST: pci_legacy_reset_failure attempted={reset_attempted} quarantined={quarantined} pinned={pinned} freed={freed}");
    reset_attempted && quarantined && if cut_off { freed } else { pinned }
}

/// A USB controller that another system has used: what it set must be gone when a driver gets the controller
/// (DOS-301). Without PCIe, as in Intel's chipsets.
#[cfg(feature = "selftest")]
fn test_leftovers(function: Function) -> bool {
    /// How many devices the controller serves (`CONFIG`), after the capability registers.
    const CONFIG: u64 = 0x38;
    let slots = |write: Option<u32>| {
        let mut value = None;
        let done = xhci_registers(&function, AliasAccess::START, XhciWrite::ReadBack, |_, access| {
            value = access(0, None).and_then(|first| access(u64::from(first & 0xff) + CONFIG, write));
            Ok(())
        });
        done.ok().and(value)
    };
    // The firmware for aarch64 may leave its registers off.
    #[cfg(target_arch = "aarch64")]
    if memory_decode_on(&function).is_err() {
        return false;
    }
    let before = slots(Some(5));
    let Ok((device, _, root)) = assign(function.address()) else { return false };
    let after = slots(None);
    cancel_assignment(&device, root);
    crate::println!("TEST: pci_xhci_leftovers before={before:?} after={after:?}");
    before == Some(5) && after == Some(0)
}

/// Put a function to sleep (D3hot), as another system may leave it. `None`: it has no such state.
#[cfg(feature = "selftest")]
fn test_sleep(function: &Function) -> Option<usize> {
    let mut read = |reg| read_ecam(function.config, reg as u64);
    let header = (read(0x0c) >> 16) as u8;
    let state = conventional_capability(&mut read, header, 0x01).ok()?? + 4;
    let now = with_pci_alias(function.config, AliasAccess::START, || probe_config_halfword(state, Some(3))).ok()?;
    (now & 3 == 3).then_some(state)
}

#[cfg(feature = "selftest")]
pub fn test_legacy_dma() -> bool {
    use crate::programs::{self, Target};

    let function = FUNCTIONS.lock().iter().find(|f| f.class == XHCI_CLASS).copied();
    let Some(function) = function else { return false };
    let Some(Target::Module(module)) = programs::find_any("elftest") else { return false };
    matches!(drain_status(function.config), Ok(None))
        && test_leftovers(function)
        && test_driver_dma_mapping(function, module)
        && test_legacy_reset_failure(function)
}

#[cfg(feature = "selftest")]
pub fn test_device_grant() -> bool {
    use crate::cap::{CapError, Kind};
    use crate::process::ExitStatus;
    use crate::programs::{self, StartError};
    if !test_mmio_ecam_guard() {
        crate::println!("TEST: pci_mmio_ecam_guard fail");
        return false;
    }
    // OVMF may leave BARs unassigned or enable bus mastering. The
    // register fixture tests successful sizing with assigned BARs.
    let endpoint = FUNCTIONS.lock().iter().rev().find(|f| f.vendor == 0x8086 && f.product == 0x10d3).copied();
    let Some(endpoint) = endpoint else {
        crate::println!("TEST: pci_bar_fixture missing");
        return false;
    };
    if !FUNCTIONS.lock().iter().any(|f| {
        f.class >> 16 == 3 && f.inventory_complete && f.bars.iter().any(Option::is_some)
    }) {
        crate::println!("TEST: pci_vga_inventory fail");
        return false;
    }
    let command = (endpoint.config + mm::hhdm_offset() + 4) as usize;
    // SAFETY: this is the aligned command register in a validated ECAM page.
    let command = unsafe { u16::from_le(core::ptr::without_provenance::<u16>(command).read_volatile()) };
    let address = (endpoint.segment, endpoint.bus, endpoint.device, endpoint.function);
    if !endpoint.inventory_complete {
        return false;
    }
    let probe = PROBE_SLOT.lock();
    let contended = assign(address);
    drop(probe);
    if !matches!(contended, Err(ClaimError::Busy)) {
        if let Ok((lease, _, root)) = contended {
            cancel_assignment(&lease, root);
        }
        crate::println!("TEST: pci_probe_contention fail");
        return false;
    }
    // Nothing here shields the card in every way, and the user wants that.
    #[cfg(target_arch = "x86_64")]
    let before = ONLY_SHIELDED.swap(true, Ordering::Relaxed);
    let assigned = assign(address);
    #[cfg(target_arch = "x86_64")]
    ONLY_SHIELDED.store(before, Ordering::Relaxed);
    let after = FUNCTIONS.lock().iter().find(|f| f.address() == address).copied();
    let Some(after) = after else { return false };
    // A network card is made ready for a guest if an IOMMU shields it, also when no reset reaches it. Otherwise it is
    // refused, but only once its BARs are known, and without a change to it.
    #[cfg(target_arch = "x86_64")]
    let as_expected = if super::iommu::shielded(address).is_ok() {
        assigned.is_ok()
    } else {
        matches!(assigned, Err(ClaimError::Handoff)) && matches!(after.note, Some(DriverNote::NotLent(..))) && !after.assigned
    };
    #[cfg(not(target_arch = "x86_64"))]
    let as_expected = assigned.is_ok();
    let verified = after.msix_pages.is_some();
    // The firmware may have left bus mastering on. It is off in a card that is ready for a guest.
    let master = read_ecam(endpoint.config, 4) as u16 & COMMAND_MASTER;
    let master_as_expected = master == if cfg!(target_arch = "x86_64") && assigned.is_ok() { 0 } else { command & COMMAND_MASTER };
    if let Ok((lease, _, root)) = assigned {
        cancel_assignment(&lease, root);
    }
    if !as_expected {
        crate::println!("TEST: pci_bar_fixture assignment fail");
        return false;
    }
    let has_msix = matches!(endpoint.msix, Ok(Some(_)));
    let alias_removed = crate::arch::paging::mapping(PROBE_VA).is_none();
    crate::println!(
        "TEST: pci_bar_fixture command={:#06x} msix={} verified={} alias_removed={}",
        command, has_msix, verified, alias_removed
    );
    if !has_msix || verified != endpoint.msix_pages.is_some() || !master_as_expected || !alias_removed {
        return false;
    }
    let Some(f) = FUNCTIONS
        .lock()
        .iter()
        .find(|f| f.class == 0x0c0330)
        .copied()
    else {
        return false;
    };
    let Some(target) = programs::find_any("elftest") else {
        return false;
    };
    let bdf = (f.segment, f.bus, f.device, f.function);
    let set_unusable = |unusable: bool| {
        let mut functions = FUNCTIONS.lock();
        functions.iter_mut().find(|candidate| candidate.config == f.config)
            .expect("enumerated test function").quarantine = unusable.then_some(Quarantine::BarRestore);
    };
    set_unusable(true);
    let quarantined = matches!(claim(bdf), Err(ClaimError::Unusable));
    set_unusable(false);
    if !quarantined {
        return false;
    }
    if !matches!(
        mm::map_phys(f.config, PAGE_SIZE, MapFlags::MMIO),
        Err(mm::MapError::Conflict)
    ) {
        return false;
    }
    if mm::memobj::MemObject::device(f.config, 1, mm::CacheMode::Uncached).is_some() {
        return false;
    }
    if !test_alias_after_controller_wait(f.config) {
        return false;
    }
    let Ok(owner) = claim(bdf) else { return false };
    let exclusive = matches!(
        programs::start_pci_driver(target, bdf),
        Err(StartError::Pci(ClaimError::Busy))
    );
    drop(owner);
    let Ok(driver) = programs::start_pci_driver(target, bdf) else {
        return false;
    };
    if !exclusive || driver.wait(10_000) != Some(ExitStatus::Exited(0)) {
        return false;
    }

    let programs::Target::Module(module) = target;
    let oversized = "x".repeat(PAGE_SIZE as usize);
    if !matches!(
        programs::start_pci_module(module, bdf, &oversized),
        Err(StartError::TooLong)
    ) {
        return false;
    }
    let Ok(live) = programs::start_pci_module(module, bdf, "pci-revoke") else {
        return false;
    };
    // The driver waits (with a long backstop) for this test to revoke its
    // grant. End it if the test returns before it gets that far.
    struct EndOnReturn(alloc::sync::Arc<crate::process::Process>);
    impl Drop for EndOnReturn {
        fn drop(&mut self) {
            self.0.kill();
        }
    }
    let _end = EndOnReturn(live.clone());
    let bar = FUNCTIONS.lock().iter().find(|entry| entry.config == f.config)
        .and_then(|entry| entry.bars[0]);
    let Some(bar) = bar else { return false };
    if crate::arch::paging::mapping(bar.base + mm::hhdm_offset())
        .is_some_and(|(_, flags)| flags.write)
        || crate::arch::paging::mapping(PROBE_VA).is_some()
    {
        crate::println!("TEST: xhci_handoff_alias fail");
        return false;
    }
    let Ok(handles) = live.caps().list() else {
        return false;
    };
    let Some(handle) = handles.iter().find_map(|entry| {
        entry.cap.as_ref().filter(|cap| cap.kind == Kind::PciDevice)?;
        Some(entry.handle)
    }) else {
        return false;
    };
    let Ok(Object::PciDevice(reference)) = live.caps().object(handle, rights::READ) else {
        return false;
    };
    let expected_id = u32::from(f.vendor) | (u32::from(f.product) << 16);
    let read_before_revoke = reference.read_config(0) == Some(expected_id);
    let xhci_master_off = reference.read_config(4)
        .is_some_and(|command| command as u16 & COMMAND_MASTER == 0);
    const READ_VA: u64 = 0x3000_0000;
    const WRITE_VA: u64 = READ_VA + PAGE_SIZE;
    let deadline = super::monotonic_ns().saturating_add(5_000_000_000);
    let Some((physical, read_flags, write_flags)) = (loop {
        if let (Some((read_phys, read)), Some((write_phys, write))) =
            (live.space().translate(READ_VA), live.space().translate(WRITE_VA))
        {
            break (read_phys == write_phys).then_some((read_phys, read, write));
        }
        if live.status().is_some() || super::monotonic_ns() >= deadline {
            break None;
        }
        crate::sched::sleep_ms(1);
    }) else {
        crate::println!("TEST: pci_mmio_mapping fail");
        return false;
    };
    let function = FUNCTIONS.lock().iter().find(|f| f.config == reference.config).copied();
    let Some(function) = function else { return false };
    let msix_denied = match function.msix {
        Ok(Some(ranges)) => ranges.into_iter().all(|range| {
            let Some(bar) = function.bars[usize::from(range.bar)] else { return false };
            let Some((start, _)) = exclusion_pages(range, &function.bars) else { return false };
            let Some(offset) = start.checked_sub(bar.base) else { return false };
            matches!(reference.mmio_range(u64::from(range.bar), offset, PAGE_SIZE), Err(CapError::Denied))
        }),
        _ => false,
    };
    let occupied = PROBE_SLOT.lock();
    let contended_mmio = reference.mmio_range_checked(0, 0, PAGE_SIZE);
    drop(occupied);
    let mmio_busy = matches!(contended_mmio, Err((CapError::Busy, MmioDenial { reason: "BAR probe lock busy", .. })))
        && crate::ipc::cap_code(CapError::Busy) == crate::syscall::WOULD_BLOCK;
    if !mmio_busy {
        crate::println!("TEST: pci_mmio_contention fail");
    }
    let correct_mapping = Some(physical) == function.bars[0].map(|bar| bar.base)
        && read_flags.user && !read_flags.write && !read_flags.exec
        && write_flags.user && write_flags.write && !write_flags.exec
        && read_flags.cache == mm::CacheMode::Uncached && write_flags.cache == mm::CacheMode::Uncached;
    let Ok(handles) = live.caps().list() else { return false };
    let Some(inspected) = handles.iter().find_map(|entry| {
        entry.cap.as_ref().filter(|cap| cap.kind == Kind::Notification)?;
        Some(entry.handle)
    }) else {
        return false;
    };
    let Ok(Object::Notification(inspected)) = live.caps().object(inspected, rights::SEND) else {
        return false;
    };
    let live_revoked = live.status().is_none() && under_alias_contention(|| revoke_assignment(bdf));
    let leaves_removed = live.space().translate(READ_VA).is_none() && live.space().translate(WRITE_VA).is_none();
    if !leaves_removed {
        crate::println!("TEST: pci_mmio_revoke_leaves fail");
    }
    let handle_revoked = matches!(live.caps().object(handle, rights::READ), Err(CapError::Revoked));
    // Keep an in-flight reference alive across revocation and reassignment.
    let still_busy = matches!(claim(bdf), Err(ClaimError::Busy));
    drop(reference);
    inspected.raise(1);
    let driver_exited = live.wait(10_000) == Some(ExitStatus::Exited(0));
    let reassigned = claim(bdf).is_ok();
    let ok = mmio_busy && msix_denied && correct_mapping && leaves_removed && read_before_revoke
        && xhci_master_off && live_revoked && handle_revoked && still_busy && driver_exited
        && reassigned;
    if !ok {
        crate::println!(
            "TEST: pci_mmio_lifecycle fail msix={} mapping={} leaves={} config_read={} master_off={} revoked={} handle_revoked={} busy={} exited={} reassigned={}",
            msix_denied, correct_mapping, leaves_removed, read_before_revoke,
            xhci_master_off, live_revoked, handle_revoked, still_busy, driver_exited, reassigned,
        );
        // DOS-218: a driver that ended early explains revoked=false.
        crate::println!("TEST: pci_mmio_lifecycle driver_status={:?}", live.status());
        crate::println!("TEST: pci_mmio_layout msix={:?} bars={:?}", function.msix, function.bars);
    }
    if ok && !test_drain_worker(f, module) {
        return false;
    }
    if ok && !super::pci_dma::test_drop_records() {
        return false;
    }
    if ok && !test_driver_irq(f, module, false) {
        return false;
    }
    if ok && !test_driver_dma_mapping(f, module) {
        return false;
    }
    if ok && !test_dma_reset_or_drain_timeout(f, false) {
        return false;
    }
    if ok && !test_retirement_quarantine(bdf) {
        crate::println!("TEST: pci_retire_quarantine fail");
        return false;
    }
    let other = FUNCTIONS.lock().iter().find(|entry| {
        entry.config != f.config && entry.class == XHCI_CLASS
    }).copied();
    if !ok || !other.is_some_and(|function| test_dma_reset_or_drain_timeout(function, true)) {
        return false;
    }
    let storm_function = FUNCTIONS.lock().iter().filter(|entry| entry.class == XHCI_CLASS).nth(2).copied();
    storm_function.is_some_and(|function| test_driver_irq(function, module, true))
}

#[cfg(all(feature = "selftest", target_arch = "x86_64"))]
fn fixed_test() -> bool {
    true
}

#[cfg(all(feature = "selftest", target_arch = "aarch64"))]
fn fixed_test() -> bool {
    super::rp1::test()
}
