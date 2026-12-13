//! ACPI: firmwarens tabeller som beskriver maskinen.
//!
//! v0.2 läser bara det som behövs för avbrott (MADT: var APIC:arna finns och
//! hur gamla IRQ-nummer mappas) och listar övriga tabeller. Bland dem syns om
//! maskinen har en IOMMU (DMAR = Intel VT-d, IVRS = AMD-Vi), som krävs för att
//! drivrutiner i användarläge inte ska kunna läsa allt minne via DMA.
//!
//! ACPI finns även på ARM-servrar; Raspberry Pi använder i stället en
//! enhetsträd-fil (DTB). Därför ligger den här modulen utanför `arch`.

use crate::mm::{self, MapFlags};
use crate::sync::Mutex;

const MAX_TABLES: usize = 32;
const MAX_OVERRIDES: usize = 16;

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
    pub ioapic_addr: u64,
    pub ioapic_gsi_base: u32,
    pub overrides: [Override; MAX_OVERRIDES],
    pub override_count: usize,
    pub cpus: u32,
    pub pm_timer: Option<PmTimer>,
    pub hpet: Option<u64>,
    #[cfg(target_arch = "x86_64")]
    pub mcfg: crate::arch::pci::Mcfg,
    /// Firmware described DMA translation, or discovery was incomplete.
    #[cfg(target_arch = "x86_64")]
    pub dma_remapping_possible: bool,
}

impl Info {
    const EMPTY: Info = Info {
        revision: 0,
        tables: [[0; 4]; MAX_TABLES],
        table_count: 0,
        ioapic_addr: 0,
        ioapic_gsi_base: 0,
        overrides: [Override { irq: 0, gsi: 0, flags: 0 }; MAX_OVERRIDES],
        override_count: 0,
        cpus: 0,
        pm_timer: None,
        hpet: None,
        #[cfg(target_arch = "x86_64")]
        mcfg: crate::arch::pci::Mcfg::EMPTY,
        #[cfg(target_arch = "x86_64")]
        dma_remapping_possible: true,
    };

    /// GSI och flaggor för en gammal ISA-IRQ (t.ex. 1 = tangentbord).
    pub fn gsi_for_irq(&self, irq: u8) -> (u32, u16) {
        self.overrides[..self.override_count]
            .iter()
            .find(|o| o.irq == irq)
            .map(|o| (o.gsi, o.flags))
            .unwrap_or((irq as u32, 0))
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

/// Parse firmware tables into an owned snapshot. Only the DMAR/IVRS
/// signatures are needed until an IOMMU driver exists. Table addresses and
/// borrows never leave this function.
pub fn init() -> Info {
    let mut info = Info::EMPTY;
    let Some(rsdp) = crate::limine::RSDP.response() else { return info };
    // Basrevision 3: fysisk adress. Äldre/nyare: virtuell (HHDM). Klara båda.
    let mut rsdp_phys = rsdp.address;
    if rsdp_phys >= mm::hhdm_offset() {
        rsdp_phys -= mm::hhdm_offset();
    }
    let Ok(r) = mm::map_phys(rsdp_phys, 36, MapFlags::READ) else { return info };
    if unsafe { core::slice::from_raw_parts(r, 8) } != b"RSD PTR " {
        return info;
    }
    info.revision = read::<u8>(r, 15);
    let (root, entry_size) = if info.revision >= 2 {
        (read::<u64>(r, 24), 8)
    } else {
        (read::<u32>(r, 16) as u64, 4)
    };
    let Some((sdt, len)) = map_table(root) else { return info };
    #[cfg(target_arch = "x86_64")]
    {
        // SAFETY: map_table mapped the complete root table.
        let table = unsafe { core::slice::from_raw_parts(sdt, len) };
        let expected = if entry_size == 8 { b"XSDT" } else { b"RSDT" };
        info.dma_remapping_possible = &table[..4] != expected
            || !(len - 36).is_multiple_of(entry_size)
            || table.iter().copied().fold(0u8, u8::wrapping_add) != 0;
    }
    let n = (len - 36) / entry_size;
    for i in 0..n {
        let phys = if entry_size == 8 { read::<u64>(sdt, 36 + i * 8) } else { read::<u32>(sdt, 36 + i * 4) as u64 };
        let Some((t, tlen)) = map_table(phys) else {
            #[cfg(target_arch = "x86_64")]
            {
                info.dma_remapping_possible = true;
            }
            continue;
        };
        let sig: [u8; 4] = read(t, 0);
        #[cfg(target_arch = "x86_64")]
        if matches!(&sig, b"DMAR" | b"IVRS") {
            info.dma_remapping_possible = true;
        }
        if info.table_count < MAX_TABLES {
            info.tables[info.table_count] = sig;
            info.table_count += 1;
        }
        if &sig == b"APIC" {
            parse_madt(t, tlen, &mut info);
        } else if matches!(&sig, b"FACP" | b"HPET" | b"MCFG") && tlen <= 4096 {
            // SAFETY: map_table mapped the full SDT, and this slice is used
            // only while parsing it into owned scalar descriptors.
            let table = unsafe { core::slice::from_raw_parts(t, tlen) };
            if table.iter().copied().fold(0u8, u8::wrapping_add) != 0 {
                continue;
            }
            match &sig {
                b"FACP" if info.pm_timer.is_none() => info.pm_timer = pm_timer(table),
                b"HPET" if info.hpet.is_none() => info.hpet = hpet_base(table),
                #[cfg(target_arch = "x86_64")]
                b"MCFG" => info.mcfg = crate::arch::pci::parse_mcfg(table).unwrap_or(crate::arch::pci::Mcfg::EMPTY),
                _ => {}
            }
        }
    }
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
            1 if elen >= 12 && info.ioapic_addr == 0 => {
                info.ioapic_addr = read::<u32>(t, off + 4) as u64;
                info.ioapic_gsi_base = read::<u32>(t, off + 8);
            }
            2 if elen >= 10 && info.override_count < MAX_OVERRIDES => {
                info.overrides[info.override_count] =
                    Override { irq: read(t, off + 3), gsi: read(t, off + 4), flags: read(t, off + 8) };
                info.override_count += 1;
            }
            _ => {}
        }
        off += elen;
    }
}

pub fn info() -> Info {
    *INFO.lock()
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
