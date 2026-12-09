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

#[derive(Clone, Copy)]
pub struct Override {
    pub irq: u8,
    pub gsi: u32,
    pub flags: u16,
}

#[derive(Clone, Copy)]
pub struct Info {
    pub revision: u8,
    pub tables: [[u8; 4]; MAX_TABLES],
    pub table_count: usize,
    pub ioapic_addr: u64,
    pub ioapic_gsi_base: u32,
    pub overrides: [Override; MAX_OVERRIDES],
    pub override_count: usize,
    pub cpus: u32,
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
    let n = (len - 36) / entry_size;
    for i in 0..n {
        let phys = if entry_size == 8 { read::<u64>(sdt, 36 + i * 8) } else { read::<u32>(sdt, 36 + i * 4) as u64 };
        let Some((t, tlen)) = map_table(phys) else { continue };
        let sig: [u8; 4] = read(t, 0);
        if info.table_count < MAX_TABLES {
            info.tables[info.table_count] = sig;
            info.table_count += 1;
        }
        if &sig == b"APIC" {
            parse_madt(t, tlen, &mut info);
        }
    }
    *INFO.lock() = info;
    info
}

fn parse_madt(t: *const u8, len: usize, info: &mut Info) {
    let mut off = 44;
    while off + 2 <= len {
        let kind = read::<u8>(t, off);
        let elen = read::<u8>(t, off + 1) as usize;
        if elen < 2 {
            break;
        }
        match kind {
            0 => {
                // Processor (Local APIC): räkna de som är påslagna
                if read::<u32>(t, off + 4) & 1 != 0 {
                    info.cpus += 1;
                }
            }
            1 if info.ioapic_addr == 0 => {
                info.ioapic_addr = read::<u32>(t, off + 4) as u64;
                info.ioapic_gsi_base = read::<u32>(t, off + 8);
            }
            2 if info.override_count < MAX_OVERRIDES => {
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
