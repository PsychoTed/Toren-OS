//! ACPI: firmwarens tabeller som beskriver maskinen.
//!
//! v0.2 läser bara det som behövs för avbrott (MADT: var APIC:arna finns och
//! hur gamla IRQ-nummer mappas) och listar övriga tabeller. DMAR (Intel VT-d) and
//! IVRS (AMD-Vi) describe the IOMMU that can keep user-space drivers from reaching
//! all memory by DMA: `arch::iommu` reads them.
//!
//! ACPI finns även på ARM-servrar; Raspberry Pi använder i stället en
//! enhetsträd-fil (DTB). Därför ligger den här modulen utanför `arch`.

use crate::mm::memobj::MemObject;
use crate::mm::tryarc::TryArc;
use crate::mm::{self, MapFlags, PAGE_SIZE};
use crate::sync::Mutex;
use alloc::sync::Arc;
use core::sync::atomic::AtomicU64;

const MAX_TABLES: usize = 64;
const MAX_OVERRIDES: usize = 16;
/// I/O APICs remembered from the MADT. Intel PCHs have one (120 pins since Skylake); AMD
/// machines often have two (the FCH's and a second for GSI 24 and up).
pub const MAX_IOAPICS: usize = 4;
/// AML tables remembered for the user-space interpreter (`acpi-server`): the DSDT plus
/// SSDTs. Laptops ship up to ~30 SSDTs; more are dropped (and counted).
pub const MAX_AML: usize = 48;

#[derive(Clone, Copy, PartialEq, Eq)]
pub struct Override {
    pub irq: u8,
    pub gsi: u32,
    pub flags: u16,
}

#[derive(Clone, Copy, PartialEq, Eq)]
pub enum TimerRegister {
    Port(u16),
    Mmio(u64),
}

#[derive(Clone, Copy, PartialEq, Eq)]
pub struct PmTimer {
    pub register: TimerRegister,
    pub bits: u8,
}

#[derive(Clone, Copy, PartialEq, Eq)]
pub struct Info {
    pub revision: u8,
    pub tables: [[u8; 4]; MAX_TABLES],
    pub table_count: usize,
    /// Tables the root table lists, also those past [`MAX_TABLES`] or unreadable.
    pub tables_seen: usize,
    pub ioapic_addr: u64,
    pub ioapic_gsi_base: u32,
    /// Every I/O APIC (physical address, first GSI), the first one also in the two
    /// fields above; more than [`MAX_IOAPICS`] are skipped and noted.
    pub ioapics: [(u64, u32); MAX_IOAPICS],
    /// The number that other tables know each of them by.
    pub ioapic_ids: [u8; MAX_IOAPICS],
    pub ioapic_count: usize,
    pub overrides: [Override; MAX_OVERRIDES],
    pub override_count: usize,
    pub cpus: u32,
    pub pm_timer: Option<PmTimer>,
    pub hpet: Option<u64>,
    /// How to turn the machine off and restart it (FADT and `\_S5`).
    pub power: Power,
    #[cfg(target_arch = "x86_64")]
    pub mcfg: crate::arch::pci::Mcfg,
    /// Physical address and length of each AML table, the DSDT first. The kernel never
    /// interprets AML; `aml_tables` hands copies to `acpi-server`.
    pub aml: [(u64, u32); MAX_AML],
    pub aml_count: usize,
    pub aml_dropped: usize,
}

/// A fixed register named by a Generic Address Structure: an I/O port or
/// a physical MMIO address. Other address spaces are not used.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Register {
    Port(u16),
    Mmio(u64),
}

/// The FADT's power registers and the `\_S5` sleep types (ACPI 6.5,
/// sections 4.8.3, 5.2.9 and 7.4.2). Without AML, `_PTS` is not run: the
/// few machines that need it to power off fall back to the halt message.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub struct Power {
    /// PM1a/PM1b control blocks (I/O ports; 0 = absent).
    pub pm1a_cnt: u16,
    pub pm1b_cnt: u16,
    /// Hardware-reduced ACPI: the sleep control register instead of PM1.
    pub sleep_control: Option<Register>,
    /// `SMI_CMD` and `ACPI_ENABLE`: switch the chipset to ACPI mode when
    /// the firmware left `SCI_EN` clear (0 = not needed or not possible).
    pub smi_cmd: u16,
    pub acpi_enable: u8,
    /// `SLP_TYPa` and `SLP_TYPb` for S5 (soft off), from the DSDT.
    pub s5: Option<(u8, u8)>,
    /// The reset register and the value to write (`RESET_REG_SUP` set).
    pub reset: Option<(Register, u8)>,
}

impl Power {
    pub const NONE: Power = Power {
        pm1a_cnt: 0,
        pm1b_cnt: 0,
        sleep_control: None,
        smi_cmd: 0,
        acpi_enable: 0,
        s5: None,
        reset: None,
    };

    /// Whether S5 can be entered at all.
    pub fn can_power_off(&self) -> bool {
        self.s5.is_some() && (self.pm1a_cnt != 0 || self.sleep_control.is_some())
    }
}

impl Info {
    const EMPTY: Info = Info {
        revision: 0,
        tables: [[0; 4]; MAX_TABLES],
        table_count: 0,
        tables_seen: 0,
        ioapic_addr: 0,
        ioapic_gsi_base: 0,
        ioapics: [(0, 0); MAX_IOAPICS],
        ioapic_ids: [0; MAX_IOAPICS],
        ioapic_count: 0,
        overrides: [Override { irq: 0, gsi: 0, flags: 0 }; MAX_OVERRIDES],
        override_count: 0,
        cpus: 0,
        pm_timer: None,
        hpet: None,
        power: Power::NONE,
        #[cfg(target_arch = "x86_64")]
        mcfg: crate::arch::pci::Mcfg::EMPTY,
        aml: [(0, 0); MAX_AML],
        aml_count: 0,
        aml_dropped: 0,
    };

    /// GSI och flaggor för en gammal ISA-IRQ (t.ex. 1 = tangentbord).
    pub fn gsi_for_irq(&self, irq: u8) -> (u32, u16) {
        self.overrides[..self.override_count]
            .iter()
            .find(|o| o.irq == irq)
            .map(|o| (o.gsi, o.flags))
            .unwrap_or((irq as u32, 0))
    }

    /// Whether a MADT override sends an ISA IRQ to `gsi` (the kernel routes those).
    pub fn gsi_is_isa(&self, gsi: u32) -> bool {
        gsi < 16 || self.overrides[..self.override_count].iter().any(|o| o.gsi == gsi)
    }

    pub fn has_table(&self, sig: &[u8; 4]) -> bool {
        self.tables[..self.table_count].iter().any(|t| t == sig)
    }

    pub fn table_names(&self) -> impl Iterator<Item = &str> {
        self.tables[..self.table_count].iter().map(|t| core::str::from_utf8(t).unwrap_or("????"))
    }
}

static INFO: Mutex<Info> = Mutex::new(Info::EMPTY);

fn read<T: Copy>(p: *const u8, off: usize) -> T {
    unsafe { core::ptr::read_unaligned(p.add(off) as *const T) }
}

/// Mappa en tabell (först huvudet, sedan hela längden). `None` om den inte
/// kan mappas (DOS-017) eller om längden är mindre än huvudet.
fn map_table(phys: u64) -> Option<(*const u8, usize)> {
    let head = mm::map_phys(phys, 36, MapFlags::READ).ok()?;
    let len = read::<u32>(head, 4) as usize;
    if len < 36 {
        return None;
    }
    Some((mm::map_phys(phys, len as u64, MapFlags::READ).ok()?, len))
}

/// Parse firmware tables into an owned snapshot. Table addresses and
/// borrows never leave this function.
pub fn init() -> Info {
    let mut info = Info::EMPTY;
    // Without ACPI there is no PCI, no power-off and no second CPU: say which step failed.
    let none = |why| crate::skipped::note("ACPI", 1, 0, why);
    let Some(rsdp) = crate::limine::RSDP.response() else {
        none("the boot loader found no RSDP");
        return info;
    };
    // Basrevision 3: fysisk adress. Äldre/nyare: virtuell (HHDM). Klara båda.
    let mut rsdp_phys = rsdp.address;
    if rsdp_phys >= mm::hhdm_offset() {
        rsdp_phys -= mm::hhdm_offset();
    }
    let Ok(r) = mm::map_phys(rsdp_phys, 36, MapFlags::READ) else {
        none("the RSDP cannot be mapped");
        return info;
    };
    if unsafe { core::slice::from_raw_parts(r, 8) } != b"RSD PTR " {
        none("bad RSDP signature");
        return info;
    }
    info.revision = read::<u8>(r, 15);
    let (root, entry_size) = if info.revision >= 2 {
        (read::<u64>(r, 24), 8)
    } else {
        (read::<u32>(r, 16) as u64, 4)
    };
    let Some((sdt, len)) = map_table(root) else {
        none("the root table cannot be read");
        return info;
    };
    let n = (len - 36) / entry_size;
    info.tables_seen = n;
    let (mut unreadable, mut rejected) = (0u64, 0u64);
    #[cfg(target_arch = "x86_64")]
    let mut iommu = false;
    for i in 0..n {
        let phys = if entry_size == 8 { read::<u64>(sdt, 36 + i * 8) } else { read::<u32>(sdt, 36 + i * 4) as u64 };
        let Some((t, tlen)) = map_table(phys) else {
            unreadable += 1;
            continue;
        };
        let sig: [u8; 4] = read(t, 0);
        if info.table_count < MAX_TABLES {
            info.tables[info.table_count] = sig;
            info.table_count += 1;
        }
        if &sig == b"SSDT" {
            info.add_aml(phys, tlen);
        }
        #[cfg(target_arch = "x86_64")]
        if let Some(vendor) = match &sig {
            b"DMAR" => Some(crate::arch::iommu::Vendor::Intel),
            b"IVRS" => Some(crate::arch::iommu::Vendor::Amd),
            _ => None,
        } && !core::mem::replace(&mut iommu, true)
        {
            // SAFETY: map_table mapped the full SDT, and `init` keeps nothing of the slice.
            crate::arch::iommu::init(vendor, unsafe { core::slice::from_raw_parts(t, tlen) });
        }
        if &sig == b"APIC" {
            parse_madt(t, tlen, &mut info);
        } else if matches!(&sig, b"FACP" | b"HPET" | b"MCFG") {
            if tlen > 4096 {
                rejected += 1;
                continue;
            }
            // SAFETY: map_table mapped the full SDT, and this slice is used
            // only while parsing it into owned scalar descriptors.
            let table = unsafe { core::slice::from_raw_parts(t, tlen) };
            if table.iter().copied().fold(0u8, u8::wrapping_add) != 0 {
                rejected += 1;
                continue;
            }
            match &sig {
                b"FACP" if info.pm_timer.is_none() => {
                    info.pm_timer = pm_timer(table);
                    info.power = power(table);
                    if let Some(phys) = dsdt_phys(table) {
                        info.add_aml_first(phys);
                    }
                    info.power.s5 = dsdt(table).and_then(|(t, len)| {
                        // SAFETY: map_table mapped all `len` bytes of the DSDT;
                        // the slice is only read here, into two integers.
                        s5_sleep_types(unsafe { core::slice::from_raw_parts(t, len) })
                    });
                }
                b"HPET" if info.hpet.is_none() => info.hpet = hpet_base(table),
                #[cfg(target_arch = "x86_64")]
                b"MCFG" => info.mcfg = crate::arch::pci::read_mcfg(table),
                _ => {}
            }
        }
    }
    let seen = n as u64;
    crate::skipped::note("ACPI tables", seen, seen - unreadable, "cannot be mapped");
    crate::skipped::note("ACPI table names", seen - unreadable, info.table_count as u64, "limit 64");
    crate::skipped::note("ACPI FACP/HPET/MCFG", 3, 3u64.saturating_sub(rejected), "bad checksum or over 4096 bytes");
    let aml = (info.aml_count + info.aml_dropped) as u64;
    crate::skipped::note("ACPI AML tables", aml, info.aml_count as u64, "limit 48");
    *INFO.lock() = info;
    info
}

// ACPI 6.5 FADT and Generic Address Structure. Reject unsupported access
// widths or spaces before attempting any port or MMIO access.
fn pm_timer(table: &[u8]) -> Option<PmTimer> {
    let flags = u32::from_le_bytes(table.get(112..116)?.try_into().ok()?);
    if flags & (1 << 20) != 0 {
        return None; // HW_REDUCED_ACPI
    }
    let bits = if flags & (1 << 8) != 0 { 32 } else { 24 };
    let register = if let Some(gas) = table.get(208..220)
        && u64::from_le_bytes(gas[4..12].try_into().ok()?) != 0
    {
        if !matches!(gas[1], 0 | 24 | 32) || gas[2] != 0 || !matches!(gas[3], 0 | 3) {
            return None;
        }
        let base = u64::from_le_bytes(gas[4..12].try_into().ok()?);
        match gas[0] {
            0 if base & 3 == 0 => TimerRegister::Mmio(base),
            1 => TimerRegister::Port(timer_port(base)?),
            _ => return None,
        }
    } else {
        if *table.get(91)? != 4 {
            return None;
        }
        let base = u32::from_le_bytes(table.get(76..80)?.try_into().ok()?);
        TimerRegister::Port(timer_port(base.into())?)
    };
    Some(PmTimer { register, bits })
}

/// The FADT's power registers (no S5 sleep types: those are in the DSDT).
fn power(table: &[u8]) -> Power {
    let u32_at = |at: usize| table.get(at..at + 4).map_or(0, |b| u32::from_le_bytes(b.try_into().unwrap_or([0; 4])));
    let flags = u32_at(112);
    let mut p = Power::NONE;
    if flags & (1 << 20) != 0 {
        // HW_REDUCED_ACPI: SLEEP_CONTROL_REG (ACPI 5.0+).
        p.sleep_control = table.get(244..256).and_then(gas);
    } else {
        // The 64-bit X_ block when it names an I/O port, else the 32-bit one.
        let control = |x: usize, legacy: usize| match table.get(x..x + 12).and_then(gas) {
            Some(Register::Port(port)) => port,
            _ => port(u32_at(legacy).into()).unwrap_or(0),
        };
        p.pm1a_cnt = control(172, 64);
        p.pm1b_cnt = control(184, 68);
        p.smi_cmd = port(u32_at(48).into()).unwrap_or(0);
        p.acpi_enable = table.get(52).copied().unwrap_or(0);
    }
    if flags & (1 << 10) != 0
        && let Some(register) = table.get(116..128).and_then(gas)
        && let Some(&value) = table.get(128)
    {
        p.reset = Some((register, value));
    }
    p
}

/// A Generic Address Structure for a fixed register: system memory or
/// system I/O, no bit offset, a nonzero address.
fn gas(g: &[u8]) -> Option<Register> {
    let address = u64::from_le_bytes(g.get(4..12)?.try_into().ok()?);
    if address == 0 || g[2] != 0 {
        return None;
    }
    match g[0] {
        0 => Some(Register::Mmio(address)),
        1 => port(address).map(Register::Port),
        _ => None,
    }
}

fn port(base: u64) -> Option<u16> {
    (base != 0 && base <= 0xfffe).then_some(base as u16)
}

/// Map the DSDT the FADT names (`X_DSDT` first).
/// The DSDT's physical address from the FADT: `X_DSDT` if set, else `DSDT`.
fn dsdt_phys(fadt: &[u8]) -> Option<u64> {
    let x = fadt.get(140..148).map_or(0, |b| u64::from_le_bytes(b.try_into().unwrap_or([0; 8])));
    let phys = if x != 0 { x } else { u32::from_le_bytes(fadt.get(40..44)?.try_into().ok()?).into() };
    (phys != 0).then_some(phys)
}

fn dsdt(fadt: &[u8]) -> Option<(*const u8, usize)> {
    let (t, len) = map_table(dsdt_phys(fadt)?)?;
    (read::<[u8; 4]>(t, 0) == *b"DSDT").then_some((t, len))
}

/// Find `Name (_S5, Package () { SLP_TYPa, SLP_TYPb, ... })` in AML and read
/// its first two elements (ACPI 6.5 sections 7.4.2 and 20.2). A package with
/// one integer is the ACPI 1.0 form: `SLP_TYPa` in bits 0..8, `SLP_TYPb` in
/// bits 8..16. Values must fit in the 3-bit `SLP_TYP` field.
fn s5_sleep_types(aml: &[u8]) -> Option<(u8, u8)> {
    let mut from = 0;
    while let Some(k) = aml.get(from..)?.windows(4).position(|w| w == b"_S5_") {
        let at = from + k;
        from = at + 1;
        // NameOp, optionally with the root prefix `\`.
        let named = (at >= 1 && aml[at - 1] == 0x08)
            || (at >= 2 && aml[at - 1] == b'\\' && aml[at - 2] == 0x08);
        if !named || aml.get(at + 4) != Some(&0x12) {
            continue;
        }
        // PkgLength: bits 6..8 of the lead byte count the bytes that follow.
        let mut i = at + 5;
        i += 1 + (*aml.get(i)? >> 6) as usize;
        let count = *aml.get(i)?;
        i += 1;
        let a = aml_integer(aml, &mut i)?;
        let (a, b) = if count == 1 {
            (a & 0xff, (a >> 8) & 0xff)
        } else {
            (a, aml_integer(aml, &mut i)?)
        };
        return (a <= 7 && b <= 7).then_some((a as u8, b as u8));
    }
    None
}

/// One AML integer constant: `Zero`, `One`, or a byte, word or dword prefix.
fn aml_integer(aml: &[u8], i: &mut usize) -> Option<u64> {
    let op = *aml.get(*i)?;
    let size = match op {
        0x00 | 0x01 => 0,
        0x0a => 1,
        0x0b => 2,
        0x0c => 4,
        _ => return None,
    };
    let mut value = if size == 0 { op as u64 } else { 0 };
    for (n, &byte) in aml.get(*i + 1..*i + 1 + size)?.iter().enumerate() {
        value |= (byte as u64) << (8 * n);
    }
    *i += 1 + size;
    Some(value)
}

fn timer_port(base: u64) -> Option<u16> {
    (base != 0 && base <= 0xfffc).then_some(base as u16)
}

// ACPI HPET table: the GAS at offset 40 names the register block.
fn hpet_base(table: &[u8]) -> Option<u64> {
    let gas = table.get(40..52)?;
    let base = u64::from_le_bytes(gas[4..12].try_into().ok()?);
    (gas[0] == 0 && gas[2] == 0 && base != 0 && base & 0x3ff == 0).then_some(base)
}

fn parse_madt(t: *const u8, len: usize, info: &mut Info) {
    let mut off = 44;
    let (mut ioapics, mut overrides) = (0u64, 0u64);
    while off + 2 <= len {
        let kind = read::<u8>(t, off);
        let elen = read::<u8>(t, off + 1) as usize;
        if elen < 2 || off + elen > len {
            break;
        }
        match kind {
            0 if elen >= 8 => {
                // Processor (Local APIC): räkna de som är påslagna
                if read::<u32>(t, off + 4) & 1 != 0 {
                    info.cpus += 1;
                }
            }
            // Processor (Local x2APIC): firmware lists each CPU as type 0 or type 9.
            9 if elen >= 16 => {
                if read::<u32>(t, off + 8) & 1 != 0 {
                    info.cpus += 1;
                }
            }
            1 if elen >= 12 => {
                ioapics += 1;
                let ioapic = (read::<u32>(t, off + 4) as u64, read::<u32>(t, off + 8));
                if info.ioapic_addr == 0 {
                    (info.ioapic_addr, info.ioapic_gsi_base) = ioapic;
                }
                if info.ioapic_count < MAX_IOAPICS {
                    info.ioapics[info.ioapic_count] = ioapic;
                    info.ioapic_ids[info.ioapic_count] = read(t, off + 2);
                    info.ioapic_count += 1;
                }
            }
            2 if elen >= 10 => {
                overrides += 1;
                if info.override_count < MAX_OVERRIDES {
                    info.overrides[info.override_count] =
                        Override { irq: read(t, off + 3), gsi: read(t, off + 4), flags: read(t, off + 8) };
                    info.override_count += 1;
                }
            }
            _ => {}
        }
        off += elen;
    }
    crate::skipped::note("I/O APICs", ioapics, info.ioapic_count as u64, "limit 4");
    crate::skipped::note("ISA interrupt overrides", overrides, info.override_count as u64, "limit 16");
}

pub fn info() -> Info {
    *INFO.lock()
}

impl Info {
    fn add_aml(&mut self, phys: u64, len: usize) {
        match (self.aml.get_mut(self.aml_count), u32::try_from(len)) {
            (Some(slot), Ok(len)) => {
                *slot = (phys, len);
                self.aml_count += 1;
            }
            _ => self.aml_dropped += 1,
        }
    }

    /// Put the DSDT first: it defines the namespace the SSDTs extend (ACPI 6.5, 5.2.11.2).
    fn add_aml_first(&mut self, phys: u64) {
        if self.aml[..self.aml_count].iter().any(|&(p, _)| p == phys) {
            return;
        }
        let Some((t, len)) = map_table(phys) else { return };
        if read::<[u8; 4]>(t, 0) != *b"DSDT" {
            return;
        }
        if self.aml_count == MAX_AML {
            self.aml_dropped += 1;
            self.aml_count -= 1;
        }
        self.aml.copy_within(0..self.aml_count, 1);
        self.aml_count += 1;
        self.aml[0] = (phys, len as u32);
    }
}

/// Copies of the AML tables (DSDT first, then SSDTs in firmware order, back to back),
/// taken before ACPI memory is reclaimed, and their total length. Held until
/// `take_aml_snapshot` hands them to `acpi-server`.
static AML_SNAPSHOT: Mutex<Option<(TryArc<MemObject>, usize)>> = Mutex::new(None);

/// Largest AML snapshot. Real machines need well under 1 MiB.
pub const AML_SNAPSHOT_MAX: usize = 4 << 20;

/// Copy every checksum-valid AML table into one memory object. Call after `init` and
/// before `mm::reclaim_acpi`: tables in ACPI-reclaimable memory are gone after that.
pub fn snapshot_aml() {
    let info = info();
    let mut tables: [(*const u8, usize); MAX_AML] = [(core::ptr::null(), 0); MAX_AML];
    let mut count = 0;
    let mut total = 0usize;
    for &(phys, len) in &info.aml[..info.aml_count] {
        let Some((t, mapped)) = map_table(phys) else { continue };
        // SAFETY: map_table mapped all `mapped` bytes read-only; ACPI memory is not
        // reclaimed before this function returns.
        let table = unsafe { core::slice::from_raw_parts(t, mapped) };
        if mapped != len as usize || table.iter().copied().fold(0u8, u8::wrapping_add) != 0 {
            continue;
        }
        let Some(sum) = total.checked_add(mapped).filter(|&n| n <= AML_SNAPSHOT_MAX) else { continue };
        total = sum;
        tables[count] = (t, mapped);
        count += 1;
    }
    crate::skipped::note("ACPI AML for acpi-server", info.aml_count as u64, count as u64, "bad checksum or over 4 MiB in all");
    if total == 0 {
        return;
    }
    let pages = total.div_ceil(PAGE_SIZE as usize) as u64;
    let charge = Arc::new(AtomicU64::new(0));
    let Ok(object) = MemObject::create(crate::mm::frame::Account::Kernel, pages, &charge, 0, pages) else {
        crate::skipped::note("ACPI AML for acpi-server", count as u64, 0, "out of memory");
        return;
    };
    let mut offset = 0usize;
    for &(t, len) in &tables[..count] {
        // SAFETY: as above; the tables are read once, into the object's zeroed frames.
        let table = unsafe { core::slice::from_raw_parts(t, len) };
        copy_into(&object, offset, table);
        offset += len;
    }
    *AML_SNAPSHOT.lock() = Some((object, total));
}

/// Copy `bytes` into `object` at byte `offset`. The caller sized the object to fit.
fn copy_into(object: &MemObject, mut offset: usize, mut bytes: &[u8]) {
    let page_size = PAGE_SIZE as usize;
    while !bytes.is_empty() {
        let page = (offset / page_size) as u64;
        let within = offset % page_size;
        let n = (page_size - within).min(bytes.len());
        // SAFETY: the caller sized the object so `page` exists; the frame is the object's
        // own, with no mapping or capability yet.
        unsafe {
            core::ptr::copy_nonoverlapping(bytes.as_ptr(), mm::phys_to_virt(object.frame(page)).add(within), n);
        }
        bytes = &bytes[n..];
        offset += n;
    }
}

/// Copies of the ACPI NVS ranges (memory-map type 3) taken at boot: firmware variables
/// (Intel's GNVS and similar) that `_STA` and `_CRS` read through SystemMemory operation
/// regions. Layout: a header page (`b"TNVS"`, u32 count, then per range u64 physical base
/// and u64 length), then the ranges' bytes back to back. Held until `take_nvs_snapshot`.
static NVS_SNAPSHOT: Mutex<Option<(TryArc<MemObject>, usize)>> = Mutex::new(None);

/// Largest NVS snapshot. A range past it is left out, with a line on the console: the server
/// then guesses its reads, and devices described there look absent. Real laptops have over
/// 4 MiB in one range (4,468,736 bytes on an Asus GL553VE, issue #718), and a desktop has 23 MiB
/// (Ryzen 7 3700X, issue #1179). The copy is freed when
/// `acpi-server` exits; its arena (`NVS_MAX` there) must hold this much plus the header page.
pub const NVS_SNAPSHOT_MAX: usize = 64 << 20;
/// Ranges described in the header page (16 bytes each after an 8-byte header).
const NVS_MAX_RANGES: usize = 255;
/// Limine memory-map type for ACPI NVS.
const MEMMAP_ACPI_NVS: u64 = 3;

/// The NVS ranges (base, length) to copy: every one that fits in `ranges` and, together with
/// those before it, in [`NVS_SNAPSHOT_MAX`]. The others go to `dropped`; empty ones are
/// ignored. Returns how many were chosen and their total length.
fn select_nvs(
    entries: impl Iterator<Item = (u64, u64)>, ranges: &mut [(u64, u64)], mut dropped: impl FnMut(u64, u64),
) -> (usize, usize) {
    let mut count = 0;
    let mut total = 0usize;
    for (base, length) in entries.filter(|&(_, length)| length > 0) {
        let sum = usize::try_from(length).ok().and_then(|n| total.checked_add(n)).filter(|&n| n <= NVS_SNAPSHOT_MAX);
        match (sum, ranges.get_mut(count)) {
            (Some(sum), Some(slot)) => {
                *slot = (base, length);
                count += 1;
                total = sum;
            }
            _ => dropped(base, length),
        }
    }
    (count, total)
}

/// The ranges of a real laptop (Asus GL553VE, Linux e820 log: one page, then over 4 MiB with
/// the touchpad's variables) are all copied; what does not fit is reported, not lost.
#[cfg(feature = "selftest")]
pub fn test_nvs_select() -> bool {
    const MAX: u64 = NVS_SNAPSHOT_MAX as u64;
    let run = |entries: &[(u64, u64)], slots: usize| {
        let mut ranges = [(0, 0); 4];
        let mut lost = [(0, 0); 4];
        let mut losses = 0;
        let (count, total) = select_nvs(entries.iter().copied(), &mut ranges[..slots], |base, length| {
            lost[losses] = (base, length);
            losses += 1;
        });
        (count, total as u64, ranges, losses, lost[0])
    };
    let laptop = [(0x6d4f_2000, 0x1000), (0x7aac_8000, 0x44_3000)];
    let (count, total, ranges, losses, _) = run(&laptop, 4);
    let copied = count == 2 && total == 0x44_4000 && ranges[..2] == laptop && losses == 0;
    // Too large, an overflowing sum, an empty range: the ranges around them are still copied.
    let odd = [(0x1000, 0x1000), (0x10_0000, MAX), (0x20_0000, u64::MAX), (0x30_0000, 0), (0x40_0000, MAX - 0x1000)];
    let (count, total, ranges, losses, lost) = run(&odd, 4);
    let bounded = count == 2 && total == MAX && ranges[..2] == [odd[0], odd[4]] && losses == 2 && lost == odd[1];
    let (count, total, _, losses, lost) = run(&laptop, 1);
    let full = count == 1 && total == 0x1000 && losses == 1 && lost == laptop[1];
    copied && bounded && full
}

/// Copy every ACPI NVS range into one memory object, read-only for `acpi-server`. NVS is
/// never reclaimed, so the timing only decides how fresh the copy is: values firmware
/// changes later (SMM, the embedded controller) are not seen. Reads only RAM-backed
/// firmware storage, never device registers.
pub fn snapshot_nvs() {
    let mut ranges: [(u64, u64); NVS_MAX_RANGES] = [(0, 0); NVS_MAX_RANGES];
    let entries = crate::limine::memmap().iter().filter(|e| e.kind == MEMMAP_ACPI_NVS).map(|e| (e.base, e.length));
    let (count, total) = select_nvs(entries, &mut ranges, |base, length| {
        crate::println!("ACPI: NVS range {base:#x} ({} KiB) not copied: over the limit", length / 1024);
    });
    if count == 0 {
        return;
    }
    let page_size = PAGE_SIZE as usize;
    let bytes = page_size + total;
    let Ok(object) = MemObject::create(crate::mm::frame::Account::Kernel, bytes.div_ceil(page_size) as u64, &Arc::new(AtomicU64::new(0)), 0, bytes.div_ceil(page_size) as u64) else {
        crate::println!("ACPI: NVS not copied ({} KiB): no memory", total / 1024);
        return;
    };
    let mut header = [0u8; 8 + 16 * NVS_MAX_RANGES];
    header[..4].copy_from_slice(b"TNVS");
    header[4..8].copy_from_slice(&(count as u32).to_le_bytes());
    let mut offset = page_size;
    let mut kept = 0usize;
    for &(base, length) in &ranges[..count] {
        let Ok(mapped) = mm::map_phys(base, length, MapFlags::READ) else {
            crate::println!("ACPI: NVS range {base:#x} ({} KiB) not copied: cannot be mapped", length / 1024);
            continue;
        };
        // SAFETY: map_phys mapped `length` bytes of firmware RAM read-only; nothing writes
        // NVS from the kernel, and the slice is only read during this copy.
        let source = unsafe { core::slice::from_raw_parts(mapped as *const u8, length as usize) };
        copy_into(&object, offset, source);
        offset += length as usize;
        let at = 8 + 16 * kept;
        header[at..at + 8].copy_from_slice(&base.to_le_bytes());
        header[at + 8..at + 16].copy_from_slice(&length.to_le_bytes());
        kept += 1;
    }
    header[4..8].copy_from_slice(&(kept as u32).to_le_bytes());
    copy_into(&object, 0, &header[..8 + 16 * kept]);
    *NVS_SNAPSHOT.lock() = Some((object, page_size + (offset - page_size)));
}

/// Hand the NVS snapshot over (once): the object and the bytes used in it.
pub fn take_nvs_snapshot() -> Option<(TryArc<MemObject>, usize)> {
    NVS_SNAPSHOT.lock().take()
}

/// Put the NVS snapshot back (the self-test).
#[cfg(feature = "selftest")]
pub fn restore_nvs_snapshot(object: TryArc<MemObject>, len: usize) {
    *NVS_SNAPSHOT.lock() = Some((object, len));
}

/// Hand the snapshot over (once): the object and the length of the tables in it.
pub fn take_aml_snapshot() -> Option<(TryArc<MemObject>, usize)> {
    AML_SNAPSHOT.lock().take()
}

/// Put a snapshot back (the self-test, which must leave the boot state as it found it).
#[cfg(feature = "selftest")]
pub fn restore_aml_snapshot(object: TryArc<MemObject>, len: usize) {
    *AML_SNAPSHOT.lock() = Some((object, len));
}

#[cfg(all(feature = "selftest", target_arch = "x86_64"))]
pub fn test_timer_descriptors() -> bool {
    let mut fadt = [0; 220];
    fadt[76..80].copy_from_slice(&0x608u32.to_le_bytes());
    fadt[91] = 4;
    let legacy_port = matches!(pm_timer(&fadt), Some(PmTimer {
        register: TimerRegister::Port(0x608), bits: 24,
    }));
    fadt[112..116].copy_from_slice(&(1u32 << 8).to_le_bytes());
    fadt[209] = 32;
    fadt[211] = 3;
    fadt[212..220].copy_from_slice(&0xfed0_1000u64.to_le_bytes());
    let extended_mmio = matches!(pm_timer(&fadt), Some(PmTimer {
        register: TimerRegister::Mmio(0xfed0_1000), bits: 32,
    }));
    fadt[112..116].copy_from_slice(&(1u32 << 20).to_le_bytes());
    let reduced = pm_timer(&fadt).is_none();
    let mut hpet = [0; 56];
    hpet[41] = 64;
    hpet[44..52].copy_from_slice(&0xfed0_0000u64.to_le_bytes());
    legacy_port && extended_mmio && reduced && pm_timer(&fadt[..112]).is_none()
        && hpet_base(&hpet) == Some(0xfed0_0000) && hpet_base(&hpet[..50]).is_none()
}

/// FADT power registers and `\_S5` parsing on hand-made tables (QEMU's
/// q35 layout, the ACPI 1.0 single-integer form, and broken input).
#[cfg(all(feature = "selftest", target_arch = "x86_64"))]
pub fn test_power_descriptors() -> bool {
    let mut fadt = [0u8; 276];
    fadt[48..52].copy_from_slice(&0xb2u32.to_le_bytes());
    fadt[52] = 0xf1;
    fadt[64..68].copy_from_slice(&0x604u32.to_le_bytes());
    fadt[112..116].copy_from_slice(&(1u32 << 10).to_le_bytes());
    fadt[116] = 1;
    fadt[117] = 8;
    fadt[120..128].copy_from_slice(&0xcf9u64.to_le_bytes());
    fadt[128] = 6;
    let p = power(&fadt);
    let legacy = p.pm1a_cnt == 0x604 && p.pm1b_cnt == 0 && p.smi_cmd == 0xb2 && p.acpi_enable == 0xf1
        && p.reset == Some((Register::Port(0xcf9), 6)) && p.sleep_control.is_none();
    // X_PM1a_CNT_BLK wins over the 32-bit field.
    fadt[172] = 1;
    fadt[176..184].copy_from_slice(&0x1804u64.to_le_bytes());
    let extended = power(&fadt).pm1a_cnt == 0x1804;
    // No RESET_REG_SUP: no reset register, whatever the GAS says.
    fadt[112..116].copy_from_slice(&0u32.to_le_bytes());
    let unsupported = power(&fadt).reset.is_none();
    // Hardware-reduced: the sleep control register, no PM1.
    fadt[112..116].copy_from_slice(&(1u32 << 20).to_le_bytes());
    fadt[244] = 0;
    fadt[248..256].copy_from_slice(&0xfe00_0000u64.to_le_bytes());
    let p = power(&fadt);
    let reduced = p.sleep_control == Some(Register::Mmio(0xfe00_0000)) && p.pm1a_cnt == 0;
    let short = power(&fadt[..40]) == Power::NONE;
    // AML: `Name (\_S5, Package (0x04) { 0x05, Zero, Zero, Zero })` after
    // a decoy `_S5_` that is not a name, then the ACPI 1.0 form.
    let aml = [0x10, b'_', b'S', b'5', b'_', 0x08, b'\\', b'_', b'S', b'5', b'_', 0x12, 0x08, 0x04, 0x0a, 0x05, 0x00, 0x00, 0x00];
    let old = [0x08, b'_', b'S', b'5', b'_', 0x12, 0x05, 0x01, 0x0b, 0x07, 0x06];
    let wide = [0x08, b'_', b'S', b'5', b'_', 0x12, 0x06, 0x02, 0x0a, 0x09, 0x00];
    let cut = [0x08, b'_', b'S', b'5', b'_', 0x12, 0x06, 0x02, 0x0a];
    legacy && extended && unsupported && reduced && short
        && s5_sleep_types(&aml) == Some((5, 0)) && s5_sleep_types(&old) == Some((7, 6))
        && s5_sleep_types(&wide).is_none() && s5_sleep_types(&cut).is_none()
        && s5_sleep_types(&aml[..5]).is_none()
}
