//! Vad kärnan vet om varje processorkärna: identitet och topologi.
//!
//! Tre slags per-kärna-data hålls isär (se docs/ARCHITECTURE.md, "Kärnor"):
//!
//! | Slag | Vad | Var | Ändras |
//! |---|---|---|---|
//! | `CpuInfo` | hårdvaruidentitet och topologi | här | en gång, vid start |
//! | CPU-lokalt | avbrottsnästling, index, avbrottsräknare | `sync`, `arch::smp` | hela tiden, bara av kärnan själv |
//! | schemaläggning | nuvarande och föregående tråd | `sched` | under schemaläggarens lås |
//!
//! `CpuInfo` skrivs en gång per kärna, av BSP, innan kärnan startas, och läses
//! sedan utan lås. Publiceringen följer Rusts minnesmodell (Release vid
//! skrivning, Acquire vid läsning) och fungerar även på svagt ordnade
//! arkitekturer som AArch64, inte bara på x86.
//!
//! Package, core and SMT thread come from CPUID on x86-64 (`arch::cpu::topology`, DOS-267). Cache domains and NUMA
//! nodes are not read yet, and nothing of it on AArch64: `None` means "unknown", which is not the same as all
//! cores sharing one cache. The capacity is 1024 for all of them.

use crate::sync::MAX_CPUS;
use core::cell::UnsafeCell;
use core::sync::atomic::{AtomicU8, Ordering};

/// Normaliserad beräkningskapacitet för en kärna (samma skala som Linux:
/// den snabbaste kärnan i systemet har 1024).
pub const CAPACITY_DEFAULT: u32 = 1024;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct CpuInfo {
    /// Kärnans interna, unika index (0 = BSP). Samma som `arch::cpu_index()`.
    pub cpu_id: u32,
    /// Hårdvarans id: APIC-ID (x2APIC-ID) på x86, affinitetsfälten ur
    /// MPIDR_EL1 på AArch64. 64 bitar för att rymma MPIDR.
    pub hw_id: u64,
    /// Fysisk processor (sockel).
    pub package_id: Option<u32>,
    /// Fysisk kärna inom sockeln.
    pub core_id: Option<u32>,
    /// SMT-tråd inom den fysiska kärnan.
    pub thread_id: Option<u32>,
    /// Kärnor med samma värde delar L2-cache.
    pub l2_domain: Option<u32>,
    /// Kärnor med samma värde delar sista cachenivån (inte nödvändigtvis L3).
    pub llc_domain: Option<u32>,
    /// NUMA-nod (minnets närhet).
    pub numa_node: Option<u32>,
    /// Beräkningskapacitet, se `CAPACITY_DEFAULT`.
    pub capacity: u32,
}

impl CpuInfo {
    /// En kärna som bara är identifierad: topologin är okänd.
    pub const fn new(cpu_id: u32, hw_id: u64) -> CpuInfo {
        CpuInfo {
            cpu_id,
            hw_id,
            package_id: None,
            core_id: None,
            thread_id: None,
            l2_domain: None,
            llc_domain: None,
            numa_node: None,
            capacity: CAPACITY_DEFAULT,
        }
    }
}

/// What the threads of a core (SMT) may do at the same time (DOS-267, ADR-0075): `threads=` on the boot line and in
/// `toren/boot.conf`. The numbers are part of the ABI.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Threads {
    /// One works, the others rest. The only full protection on processors that leak between them.
    One = 1,
    /// All work, but only on what belongs together (`crate::sched`).
    Apart = 2,
    /// All work. A program that has locked itself in, as browsers do with web pages, and a virtual machine have a core for themselves.
    /// With too few cores only the virtual machine does (`crate::sched::pages_have_cores`).
    /// This is what nothing chosen means.
    Guard = 3,
    /// All work, on anything.
    Shared = 4,
}

impl Threads {
    pub fn from_code(code: &str) -> Option<Threads> {
        match code {
            "one" => Some(Threads::One),
            "apart" => Some(Threads::Apart),
            "guard" => Some(Threads::Guard),
            "shared" => Some(Threads::Shared),
            _ => None,
        }
    }

    pub fn from_number(number: u64) -> Option<Threads> {
        [Threads::One, Threads::Apart, Threads::Guard, Threads::Shared].into_iter().find(|&t| t as u64 == number)
    }
}

/// For whom the CPU gets IBRS at each entry, where it needs that against Spectre v2 (`arch::cpu::KernelBranches`, DOS-303): what the
/// user has chosen (`branches` in `toren/boot.conf`).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Branches {
    /// Every program.
    All = 1,
    /// Linux and Windows programs and virtual machines, which run foreign code. This is what nothing chosen means.
    Guard = 2,
    /// None, for speed.
    Off = 3,
}

impl Branches {
    pub fn from_code(code: &str) -> Option<Branches> {
        match code {
            "all" => Some(Branches::All),
            "guard" => Some(Branches::Guard),
            "off" => Some(Branches::Off),
            _ => None,
        }
    }

    pub fn from_number(number: u64) -> Option<Branches> {
        [Branches::All, Branches::Guard, Branches::Off].into_iter().find(|&b| b as u64 == number)
    }
}

const EMPTY: u8 = 0;
const WRITING: u8 = 1;
const READY: u8 = 2;

struct Slot {
    state: AtomicU8,
    info: UnsafeCell<CpuInfo>,
}

// SAFETY: `info` skrivs bara av den som vunnit EMPTY -> WRITING och läses bara
// efter att `state` publicerats som READY (Release/Acquire), sedan aldrig mer
// skriven.
unsafe impl Sync for Slot {}

static SLOTS: [Slot; MAX_CPUS] =
    [const { Slot { state: AtomicU8::new(EMPTY), info: UnsafeCell::new(CpuInfo::new(0, 0)) } }; MAX_CPUS];

/// Varför en registrering nekades.
#[derive(Debug, PartialEq, Eq)]
pub enum RegisterError {
    /// `cpu_id` är `MAX_CPUS` eller större.
    OutOfRange,
    /// Kärnan är redan registrerad: `CpuInfo` skrivs bara en gång.
    AlreadyRegistered,
}

/// Registrera en kärna. Görs en gång per kärna, innan den startas
/// (arkitekturlagret, `arch::smp`). Resten av kärnan behöver inte veta hur
/// kärnorna startades (Limine, INIT/SIPI eller PSCI).
pub fn register(info: CpuInfo) -> Result<(), RegisterError> {
    let slot = SLOTS.get(info.cpu_id as usize).ok_or(RegisterError::OutOfRange)?;
    slot.state
        .compare_exchange(EMPTY, WRITING, Ordering::Acquire, Ordering::Relaxed)
        .map_err(|_| RegisterError::AlreadyRegistered)?;
    // SAFETY: vi äger platsen (EMPTY -> WRITING lyckades), ingen läser den
    // förrän READY.
    unsafe { *slot.info.get() = info };
    slot.state.store(READY, Ordering::Release);
    Ok(())
}

/// Uppgifterna om kärna `cpu_id`, om den är registrerad.
pub fn info(cpu_id: usize) -> Option<CpuInfo> {
    let slot = SLOTS.get(cpu_id)?;
    if slot.state.load(Ordering::Acquire) != READY {
        return None;
    }
    // SAFETY: READY publicerades med Release efter skrivningen, och platsen
    // skrivs aldrig igen.
    Some(unsafe { *slot.info.get() })
}
