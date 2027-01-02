//! Kontrollregister, MSR:er och CPU-funktioner.

use core::arch::asm;
use core::sync::atomic::{AtomicU8, AtomicU32, Ordering};
use crate::arch::{Buffers, Divider};

pub fn cpuid(leaf: u32, sub: u32) -> [u32; 4] {
    let r = core::arch::x86_64::__cpuid_count(leaf, sub);
    [r.eax, r.ebx, r.ecx, r.edx]
}

/// The TSC goes at the same rate all the time.
pub fn has_invariant_tsc() -> bool {
    cpuid(0x8000_0000, 0)[0] >= 0x8000_0007 && cpuid(0x8000_0007, 0)[3] & 1 << 8 != 0
}

/// This is a virtual machine that says so.
pub fn is_virtual() -> bool {
    cpuid(1, 0)[2] & 1 << 31 != 0
}

fn max_leaf() -> u32 {
    cpuid(0, 0)[0]
}

fn max_ext_leaf() -> u32 {
    cpuid(0x8000_0000, 0)[0]
}

/// The end of the physical addresses that the CPU can have. 36 bits for one that does not say.
pub fn physical_limit() -> u64 {
    let bits = if max_ext_leaf() >= 0x8000_0008 { cpuid(0x8000_0008, 0)[0] & 0xff } else { 36 };
    1 << bits.clamp(32, 52)
}

pub(super) const IA32_SPEC_CTRL: u32 = 0x48;
const IA32_PRED_CMD: u32 = 0x49;
const IA32_ARCH_CAPABILITIES: u32 = 0x10a;
const IA32_TSX_CTRL: u32 = 0x122;
const MD_CLEAR: u32 = 1 << 10;
const MDS_NO: u64 = 1 << 5;
const TSX_CTRL: u64 = 1 << 7;
const TAA_NO: u64 = 1 << 8;
const MMIO_STALE_DATA_NO: u64 = (1 << 13) | (1 << 14) | (1 << 15);
const FB_CLEAR: u64 = 1 << 17;
const RFDS_NO: u64 = 1 << 27;
const RFDS_CLEAR: u64 = 1 << 28;
const AMD_IBPB: u32 = 1 << 12;
const AMD_IBPB_RET: u32 = 1 << 30;
const AMD_IBRS: u32 = 1 << 14;

// Intel documents the memory-operand form for clearing CPU buffers.
pub(crate) static VERW_SELECTOR: u16 = super::gdt::KERNEL_DS;

const fn intel_clear_buffers(features: u32, arch: u64, tsx_enabled: bool) -> bool {
    let mds = arch & MDS_NO == 0 && features & MD_CLEAR != 0;
    // With MDS_NO, MD_CLEAR does not promise a TAA flush. TSX_CTRL
    // enumerates the required microcode support on this path.
    let taa = arch & MDS_NO != 0 && tsx_enabled && arch & TAA_NO == 0 && arch & TSX_CTRL != 0;
    let mmio = arch & FB_CLEAR != 0 && arch & MMIO_STALE_DATA_NO != MMIO_STALE_DATA_NO;
    let rfds = arch & RFDS_CLEAR != 0 && arch & RFDS_NO == 0;
    mds || taa || mmio || rfds
}

#[derive(Default)]
pub(crate) struct UserSpeculation {
    pub ibpb: bool,
    pub fill_rsb: bool,
    pub clear_buffers: bool,
    /// Before it sleeps too: then the other thread of the core gets its part of the buffers (TSA). On Intel's processors that leak, the
    /// threads can read from each other anyway (`threads_leak`).
    pub clear_before_sleep: bool,
}

const fn amd_speculation_policy(features: u32) -> UserSpeculation {
    let ibpb = features & AMD_IBPB != 0;
    UserSpeculation {
        ibpb,
        fill_rsb: ibpb && features & AMD_IBPB_RET == 0,
        clear_buffers: false,
        clear_before_sleep: false,
    }
}

fn is_amd_family_vendor(ebx: u32, edx: u32, ecx: u32) -> bool {
    matches!(
        (&ebx.to_le_bytes(), &edx.to_le_bytes(), &ecx.to_le_bytes()),
        (b"Auth", b"enti", b"cAMD") | (b"Hygo", b"nGen", b"uine")
    )
}

pub(crate) fn user_speculation_policy() -> UserSpeculation {
    let [max, ebx, ecx, edx] = cpuid(0, 0);
    match (&ebx.to_le_bytes(), &edx.to_le_bytes(), &ecx.to_le_bytes()) {
        (b"Genu", b"ineI", b"ntel") if max >= 7 => {
            let edx = cpuid(7, 0)[3];
            let (arch, tsx) = intel_leak_facts();
            UserSpeculation {
                ibpb: edx & (1 << 26) != 0,
                fill_rsb: false,
                clear_buffers: intel_clear_buffers(edx, arch, tsx),
                clear_before_sleep: false,
            }
        }
        _ if is_amd_family_vendor(ebx, edx, ecx) && max_ext_leaf() >= 0x8000_0008 => {
            let clears = matches!(buffers(), Buffers::Cleared);
            UserSpeculation { clear_buffers: clears, clear_before_sleep: clears, ..amd_speculation_policy(cpuid(0x8000_0008, 0)[1]) }
        }
        _ => UserSpeculation::default(),
    }
}

const fn intel_buffers(features: u32, arch: u64, tsx_enabled: bool) -> Buffers {
    if intel_clear_buffers(features, arch, tsx_enabled) {
        Buffers::Cleared
    } else if arch & MDS_NO == 0 || tsx_enabled && arch & TAA_NO == 0 {
        Buffers::Left
    } else {
        Buffers::Unneeded
    }
}

const IA32_MICROCODE_REVISION: u32 = 0x8b;
/// TSA_SQ_NO, TSA_L1_NO and TSA_FILL_NO, in ECX of leaf 0x80000021, and VERW_CLEAR, in its EAX.
const TSA_SQ_L1_NO: u32 = 1 << 1 | 1 << 2;
const TSA_FILL_NO: u32 = 1 << 7;
const AMD_VERW_CLEAR: u32 = 1 << 5;
/// The first microcode for each processor of family 19h with which `VERW` clears (AMD, "Technical guidance for mitigating transient
/// scheduler attacks", appendix). They never say so themselves. All but the last two digits are the processor.
const TSA_MICROCODE: [u32; 16] = [
    0x0a00_11d7, 0x0a00_123b, 0x0a00_820d, 0x0a10_114c, 0x0a10_124c, 0x0a10_8109, 0x0a20_102e, 0x0a20_1211,
    0x0a40_4108, 0x0a50_0012, 0x0a60_120a, 0x0a70_4108, 0x0a70_5208, 0x0a70_8008, 0x0a70_c008, 0x0aa0_0216,
];

/// The microcode that the CPU has. Only for Intel's and AMD's own.
#[cfg(feature = "selftest")]
pub fn microcode() -> u32 {
    let [_, ebx, ecx, edx] = cpuid(0, 0);
    // Intel's has the number in the upper half.
    if is_amd_family_vendor(ebx, edx, ecx) { rdmsr(IA32_MICROCODE_REVISION) as u32 } else { (rdmsr(IA32_MICROCODE_REVISION) >> 32) as u32 }
}

/// TSA (CVE-2024-36350 and CVE-2024-36357) is in Zen 3 and Zen 4 (family 19h) and Zen 5 (a part of family 1Ah). `signature` is EAX of leaf 1, `eax`
/// and `ecx` are of leaf 0x80000021, and `microcode` is the revision that the CPU has.
const fn amd_buffers(signature: u32, eax: u32, ecx: u32, microcode: u32) -> Buffers {
    let family = (signature >> 8 & 0xf) + (signature >> 20 & 0xff);
    let model = signature >> 4 & 0xf | signature >> 12 & 0xf0;
    let safe = match (family, model) {
        (0x19, _) => TSA_SQ_L1_NO,
        (0x1a, 0..=0x4f | 0x60..=0x7f) => TSA_SQ_L1_NO | TSA_FILL_NO,
        _ => return Buffers::Unneeded,
    };
    if ecx & safe == safe {
        return Buffers::Unneeded;
    }
    let mut known = eax & AMD_VERW_CLEAR != 0;
    let mut i = 0;
    while family == 0x19 && i < TSA_MICROCODE.len() {
        known |= microcode >> 8 == TSA_MICROCODE[i] >> 8 && microcode >= TSA_MICROCODE[i];
        i += 1;
    }
    if known { Buffers::Cleared } else { Buffers::Left }
}

/// Does `VERW` clear AMD's buffers here? What a guest is told: it cannot see the microcode.
pub(crate) fn verw_clears() -> bool {
    let [_, ebx, ecx, edx] = cpuid(0, 0);
    is_amd_family_vendor(ebx, edx, ecx) && matches!(buffers(), Buffers::Cleared)
}

pub(crate) fn buffers() -> Buffers {
    let [max, ebx, ecx, edx] = cpuid(0, 0);
    match (&ebx.to_le_bytes(), &edx.to_le_bytes(), &ecx.to_le_bytes()) {
        (b"Genu", b"ineI", b"ntel") if max >= 7 => {
            let (arch, tsx) = intel_leak_facts();
            intel_buffers(cpuid(7, 0)[3], arch, tsx)
        }
        _ if is_amd_family_vendor(ebx, edx, ecx) => {
            let signature = cpuid(1, 0)[0];
            let [eax, _, ecx, _] = if max_ext_leaf() >= 0x8000_0021 { cpuid(0x8000_0021, 0) } else { [0; 4] };
            // Asked about only where it matters. A hypervisor may answer anything, which then counts as too old.
            let affected = !matches!(amd_buffers(signature, 0, 0, 0), Buffers::Unneeded);
            amd_buffers(signature, eax, ecx, if affected { rdmsr(IA32_MICROCODE_REVISION) as u32 } else { 0 })
        }
        _ => Buffers::Unknown,
    }
}

const ARCH_CAPABILITIES: u32 = 1 << 29;
/// "Not susceptible to Rogue Data Cache Load" (Meltdown, CVE-2017-5754).
const RDCL_NO: u64 = 1 << 0;

/// Can a program on this CPU read the kernel's memory through a transient
/// load (Meltdown)? Intel's CPUs say when they are not affected, and AMD's
/// (and Hygon's) never were. Any other is taken to be, as in Linux.
pub(crate) fn meltdown() -> bool {
    let [max, ebx, ecx, edx] = cpuid(0, 0);
    if is_amd_family_vendor(ebx, edx, ecx) {
        return false;
    }
    let intel = (&ebx.to_le_bytes(), &edx.to_le_bytes(), &ecx.to_le_bytes()) == (b"Genu", b"ineI", b"ntel");
    let enumerated = intel && max >= 7 && cpuid(7, 0)[3] & ARCH_CAPABILITIES != 0;
    !(enumerated && rdmsr(IA32_ARCH_CAPABILITIES) & RDCL_NO != 0)
}

/// How the APIC IDs of this computer are put together. The same for every CPU, also where only some cores have two threads.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub(crate) struct Topology {
    /// So many low bits number the threads of one core.
    pub thread_bits: u32,
    /// So many low bits number everything in one package, if the CPU says so.
    pub package_bits: Option<u32>,
}

/// `None`: the CPU does not say which of its threads share a core. That is not the same as one thread per core.
pub(crate) fn topology() -> Option<Topology> {
    let [max, ebx, ecx, edx] = cpuid(0, 0);
    let one = |package_bits| Some(Topology { thread_bits: 0, package_bits });
    let [signature, logical, _, features] = cpuid(1, 0);
    if features & 1 << 28 == 0 {
        // One logical CPU in the package.
        return one(Some(0));
    }
    // V2 extended topology, then the older one with fewer levels.
    for leaf in [0x1f, 0xb] {
        if max < leaf {
            continue;
        }
        const THREADS: u32 = 1;
        let [bits, count, level, _] = cpuid(leaf, 0);
        if count == 0 || level >> 8 & 0xff != THREADS {
            continue;
        }
        // The last level that there is ends at the package.
        let mut package = bits & 0x1f;
        for sub in 1..8 {
            let [bits, count, level, _] = cpuid(leaf, sub);
            if count == 0 || level >> 8 & 0xff == 0 {
                break;
            }
            package = bits & 0x1f;
        }
        return Some(Topology { thread_bits: bits & 0x1f, package_bits: Some(package) });
    }
    let bits = |count: u32| count.max(1).next_power_of_two().trailing_zeros();
    if is_amd_family_vendor(ebx, edx, ecx) {
        // Two threads came with family 17h. The pairs of cores in family 15h share more than others, but not L1D.
        let family = (signature >> 8 & 0xf) + (signature >> 20 & 0xff);
        if family < 0x17 {
            return one(None);
        }
        return (max_ext_leaf() >= 0x8000_001e)
            .then(|| Topology { thread_bits: bits((cpuid(0x8000_001e, 0)[1] >> 8 & 0xff) + 1), package_bits: None });
    }
    if max < 4 {
        return None;
    }
    let (package, cores) = (bits(logical >> 16 & 0xff), bits((cpuid(4, 0)[0] >> 26) + 1));
    Some(Topology { thread_bits: package.saturating_sub(cores), package_bits: Some(package) })
}

pub use crate::arch::KernelBranches;

/// The self-tests can take a way of `EachEntry` on a CPU that has neither IBRS nor the barrier (QEMU without KVM): `ENTRY_IBRS` or
/// `ENTRY_BARRIER`.
#[cfg(feature = "selftest")]
static PRETENDED: core::sync::atomic::AtomicU8 = core::sync::atomic::AtomicU8::new(ENTRY_OPEN);

/// Before the first program and the other CPUs: `ibrs=pretend` or `ibrs=pretend-barrier` on the boot line.
#[cfg(feature = "selftest")]
pub fn pretend(option: Option<&str>) {
    let way = match option {
        Some("pretend") => ENTRY_IBRS,
        Some("pretend-barrier") => ENTRY_BARRIER,
        _ => ENTRY_OPEN,
    };
    PRETENDED.store(way, core::sync::atomic::Ordering::Relaxed);
}

/// Never in a kernel without self-tests.
pub fn pretends_ibrs() -> bool {
    #[cfg(feature = "selftest")]
    return PRETENDED.load(core::sync::atomic::Ordering::Relaxed) != ENTRY_OPEN;
    #[cfg(not(feature = "selftest"))]
    false
}

const IBRS_ALL: u64 = 1 << 1;
const EFER_AUTOMATIC_IBRS: u64 = 1 << 21;

pub fn kernel_branches() -> KernelBranches {
    if pretends_ibrs() {
        return KernelBranches::EachEntry;
    }
    let [max, ebx, ecx, edx] = cpuid(0, 0);
    if is_amd_family_vendor(ebx, edx, ecx) {
        let automatic = max_ext_leaf() >= 0x8000_0021 && cpuid(0x8000_0021, 0)[0] & (1 << 8) != 0;
        // The bits beside it say that some would rather have it on all the time. Then every program pays, so it is at each entry
        // for them too, which is as safe.
        if max_ext_leaf() < 0x8000_0008 {
            return KernelBranches::Open;
        }
        return match cpuid(0x8000_0008, 0)[1] & AMD_IBRS != 0 {
            _ if automatic => KernelBranches::Always,
            true => KernelBranches::EachEntry,
            false if barrier_at_entry(cpuid(1, 0)[0], cpuid(0x8000_0008, 0)[1]) => KernelBranches::EachEntry,
            false => KernelBranches::Open,
        };
    }
    // Bit 26: IBRS and IBPB.
    if max < 7 || cpuid(7, 0)[3] & (1 << 26) == 0 {
        return KernelBranches::Open;
    }
    if intel_leak_facts().0 & IBRS_ALL != 0 { KernelBranches::Always } else { KernelBranches::EachEntry }
}

/// Is the barrier what keeps programs' branches from the kernel on this AMD or Hygon processor (family 17h or 18h, Zen 1 and Zen 2, that has
/// it)? Also where it has IBRS, which would leave the kernel's returns open there (DOS-324). Not on older ones: there one can take 48 µs (DOS-209), far too much for each system call.
const fn barrier_at_entry(signature: u32, features: u32) -> bool {
    let family = (signature >> 8 & 0xf) + (signature >> 20 & 0xff);
    matches!(family, 0x17 | 0x18) && features & AMD_IBPB != 0
}

/// How this CPU does `KernelBranches::EachEntry` (`ENTRY_OPEN` where it does not), found once.
pub(super) fn way_in() -> u8 {
    use core::sync::atomic::{AtomicU8, Ordering};
    const UNKNOWN: u8 = u8::MAX;
    // It is the same on every CPU.
    static KNOWN: AtomicU8 = AtomicU8::new(UNKNOWN);
    #[cfg(feature = "selftest")]
    if pretends_ibrs() {
        return PRETENDED.load(Ordering::Relaxed);
    }
    match KNOWN.load(Ordering::Relaxed) {
        UNKNOWN => {
            let [_, ebx, ecx, edx] = cpuid(0, 0);
            let way = if kernel_branches() != KernelBranches::EachEntry {
                ENTRY_OPEN
            } else if is_amd_family_vendor(ebx, edx, ecx) && barrier_at_entry(cpuid(1, 0)[0], cpuid(0x8000_0008, 0)[1]) {
                ENTRY_BARRIER
            } else {
                ENTRY_IBRS
            };
            KNOWN.store(way, Ordering::Relaxed);
            way
        }
        way => way,
    }
}

/// In `IA32_SPEC_CTRL`: on neither thread of the core, indirect branches follow what the other one has taught them.
pub(super) const STIBP: u32 = 1 << 1;

/// Each CPU asks once, for itself: programs are switched often, and under a hypervisor each CPUID leaves the guest. Interrupts are off.
pub(super) fn has_stibp() -> bool {
    use core::sync::atomic::Ordering;
    const NO: u8 = 1;
    const YES: u8 = 2;
    let known = &super::smp::this_cpu().stibp;
    if known.load(Ordering::Relaxed) == 0 {
        known.store(if finds_stibp() { YES } else { NO }, Ordering::Relaxed);
    }
    let has = known.load(Ordering::Relaxed) == YES;
    #[cfg(feature = "selftest")]
    assert_eq!(has, finds_stibp(), "the CPU changed its answer");
    has
}

fn finds_stibp() -> bool {
    let [max, ebx, ecx, edx] = cpuid(0, 0);
    if is_amd_family_vendor(ebx, edx, ecx) {
        max_ext_leaf() >= 0x8000_0008 && cpuid(0x8000_0008, 0)[1] & (1 << 15) != 0
    } else {
        max >= 7 && cpuid(7, 0)[3] & (1 << 27) != 0
    }
}

/// For the kernel on this CPU, which has come from a program or a guest, or is about to let one in that it is protected from. It starts
/// afresh: older branches of programs count no more. `way` is not `ENTRY_OPEN`.
pub(super) fn restrict_branches(way: u8) {
    if way == ENTRY_IBRS {
        wrmsr(IA32_SPEC_CTRL, 1);
        return;
    }
    if has_stibp() {
        // It stays on in the program: the core's other thread must not teach this one new branches after the barrier.
        wrmsr(IA32_SPEC_CTRL, STIBP.into());
    }
    ibpb(true);
}

/// The kernel on this CPU goes without from now on, after `way`.
pub(super) fn free_branches(way: u8) {
    if way == ENTRY_IBRS || has_stibp() {
        wrmsr(IA32_SPEC_CTRL, 0);
    }
}

/// This CPU's part of `KernelBranches::Always`.
pub(super) fn keep_branches_apart() {
    if kernel_branches() != KernelBranches::Always {
        return;
    }
    let [_, ebx, ecx, edx] = cpuid(0, 0);
    if is_amd_family_vendor(ebx, edx, ecx) {
        wrmsr(EFER, rdmsr(EFER) | EFER_AUTOMATIC_IBRS);
        return;
    }
    // Bit 10 also keeps the history of a program's branches from the kernel's (BHI, CVE-2022-0001), where the CPU can.
    let history = cpuid(7, 0)[0] >= 2 && cpuid(7, 2)[3] & (1 << 4) != 0;
    wrmsr(IA32_SPEC_CTRL, 1 | u64::from(history) << 10);
}

const fn intel_threads_leak(arch: u64, tsx_enabled: bool) -> bool {
    arch & RDCL_NO == 0
        || arch & MDS_NO == 0
        || tsx_enabled && arch & TAA_NO == 0
        || arch & FB_CLEAR != 0 && arch & MMIO_STALE_DATA_NO != MMIO_STALE_DATA_NO
}

/// Can one thread of a core read what the other one, or the kernel on it, works with (L1TF, MDS, TAA, MMIO Stale Data)?
/// Then only one thread per core protects fully: clearing buffers helps on the CPU that does it, not against its
/// neighbour at the same moment. AMD's CPUs are not affected. Any other than Intel's is taken to be, as in `meltdown`.
pub(crate) fn threads_leak() -> bool {
    let [max, ebx, ecx, edx] = cpuid(0, 0);
    if is_amd_family_vendor(ebx, edx, ecx) {
        return false;
    }
    let intel = (&ebx.to_le_bytes(), &edx.to_le_bytes(), &ecx.to_le_bytes()) == (b"Genu", b"ineI", b"ntel");
    if !intel || max < 7 {
        return true;
    }
    let (arch, tsx) = intel_leak_facts();
    intel_threads_leak(arch, tsx)
}

/// `IA32_ARCH_CAPABILITIES` (0 without it), and whether programs can start transactions.
fn intel_leak_facts() -> (u64, bool) {
    let [_, ebx, _, edx] = cpuid(7, 0);
    let arch = if edx & ARCH_CAPABILITIES != 0 { rdmsr(IA32_ARCH_CAPABILITIES) } else { 0 };
    let tsx = ebx & ((1 << 4) | (1 << 11)) != 0 && (arch & TSX_CTRL == 0 || rdmsr(IA32_TSX_CTRL) & 1 == 0);
    (arch, tsx)
}

#[cfg(feature = "hypervisor")]
fn arch_capabilities() -> u64 {
    if cpuid(0, 0)[0] >= 7 && cpuid(7, 0)[3] & ARCH_CAPABILITIES != 0 { rdmsr(IA32_ARCH_CAPABILITIES) } else { 0 }
}

/// Can Intel's nested page tables have pages of 2 MiB? With `code` the guest may run what is in them: on many CPUs it could
/// then stop the whole computer, by changing the size of a page that it runs (CVE-2018-12207).
#[cfg(feature = "hypervisor")]
pub(crate) fn ept_large_pages(code: bool) -> bool {
    const IA32_VMX_EPT_VPID_CAP: u32 = 0x48c;
    const LARGE_PAGES: u64 = 1 << 16;
    const IF_PSCHANGE_MC_NO: u64 = 1 << 6;
    rdmsr(IA32_VMX_EPT_VPID_CAP) & LARGE_PAGES != 0 && (!code || arch_capabilities() & IF_PSCHANGE_MC_NO != 0)
}

/// Clears what the kernel left in the CPU's buffers. Only on a CPU where `VERW` does that.
#[inline]
pub(super) fn clear_buffers() {
    // SAFETY: it reads a selector and changes ZF. Only the form with a memory operand clears.
    unsafe { asm!("verw word ptr [rip + {}]", sym VERW_SELECTOR, options(nostack, readonly)) };
}

/// `DE_CFG` on AMD's and Hygon's processors. With bit 1 `LFENCE` holds back all that comes after it, as on Intel's.
const DE_CFG: u32 = 0xc001_1029;
const LFENCE_SERIALIZES: u64 = 1 << 1;

/// Does an AMD or Hygon processor need `DE_CFG` for `LFENCE`? `signature` is EAX of leaf 1, `features` that of leaf 0x8000_0021.
const fn lfence_needs_bit(signature: u32, features: u32) -> bool {
    let family = (signature >> 8 & 0xf) + (signature >> 20 & 0xff);
    // Families 0Fh and 11h always do it, and do not have the register. Newer ones say when they always do it.
    family >= 0x10 && family != 0x11 && features & (1 << 2) == 0
}

/// `DE_CFG` as the firmware left it on the first CPU that needed the bit, with bit 63 set to tell it from nothing.
#[cfg(feature = "selftest")]
static LFENCE_BEFORE: core::sync::atomic::AtomicU64 = core::sync::atomic::AtomicU64::new(0);

/// The barriers against speculation and `rdtsc_after_loads` count on this (DOS-317). On each CPU, before the others can look at its clock.
fn serialize_lfence() {
    let [_, ebx, ecx, edx] = cpuid(0, 0);
    // In a virtual machine it is the host's, and the register may not be there.
    if !is_amd_family_vendor(ebx, edx, ecx) || is_virtual() {
        return;
    }
    let features = if max_ext_leaf() >= 0x8000_0021 { cpuid(0x8000_0021, 0)[0] } else { 0 };
    if lfence_needs_bit(cpuid(1, 0)[0], features) {
        let before = rdmsr(DE_CFG);
        #[cfg(feature = "selftest")]
        let _ = LFENCE_BEFORE.compare_exchange(0, before | 1 << 63, core::sync::atomic::Ordering::Relaxed, core::sync::atomic::Ordering::Relaxed);
        if before & LFENCE_SERIALIZES == 0 {
            wrmsr(DE_CFG, before | LFENCE_SERIALIZES);
        }
    }
}

/// `FP_CFG` on AMD's Zen 1 and Hygon's processors. With bit 9 the divider leaves nothing of a division behind (CVE-2025-54505, AMD-SB-7053).
const FP_CFG: u32 = 0xc001_1028;
const DIVIDER_LEAVES_NOTHING: u64 = 1 << 9;

/// What was found and done on the CPUs so far, as `Divider`: the worst of them.
static DIVIDER: AtomicU8 = AtomicU8::new(Divider::Unknown as u8);

/// Does an AMD or Hygon processor leave parts of a division for the next program? `signature` is EAX of leaf 1. The models are those that Linux
/// counts as Zen 1 (Zen and Zen+), and all of Hygon's family 18h.
const fn divider_leaks(signature: u32) -> bool {
    let family = (signature >> 8 & 0xf) + (signature >> 20 & 0xff);
    let model = signature >> 4 & 0xf | signature >> 12 & 0xf0;
    family == 0x18 || family == 0x17 && matches!(model, 0x00..=0x2f | 0x50..=0x5f)
}

/// On each CPU, before it runs a program (DOS-361).
fn keep_divisions_apart() {
    let [_, ebx, ecx, edx] = cpuid(0, 0);
    let found = if !is_amd_family_vendor(ebx, edx, ecx) || !divider_leaks(cpuid(1, 0)[0]) {
        Divider::Unneeded
    } else if is_virtual() {
        // It is the host's, and the register may not be there.
        Divider::Left
    } else {
        let before = rdmsr(FP_CFG);
        if before & DIVIDER_LEAVES_NOTHING == 0 {
            wrmsr(FP_CFG, before | DIVIDER_LEAVES_NOTHING);
        }
        if rdmsr(FP_CFG) & DIVIDER_LEAVES_NOTHING != 0 { Divider::Prevented } else { Divider::Left }
    };
    DIVIDER.fetch_max(found as u8, Ordering::Relaxed);
}

pub(super) fn divider() -> Divider {
    match DIVIDER.load(Ordering::Relaxed) {
        1 => Divider::Unneeded,
        2 => Divider::Prevented,
        3 => Divider::Left,
        _ => Divider::Unknown,
    }
}

/// May programs use AVX on this CPU?
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum VectorState {
    /// Yes. `skips`: XSAVEOPT is there.
    On { skips: bool },
    /// The processor has no AVX, or no XSAVE.
    Missing,
    /// It leaks the registers of AVX between programs, and its microcode is too old to stop that (GDS, Zenbleed).
    Leaks,
}

/// Intel's processors with GDS (CVE-2022-40982), as in Linux: `signature` is EAX of leaf 1. They say with GDS_CTRL that their microcode
/// stops it.
const fn gathers_leak(signature: u32) -> bool {
    let family = signature >> 8 & 0xf;
    let model = signature >> 4 & 0xf | signature >> 12 & 0xf0;
    // Skylake, Kaby to Comet Lake, Cannon Lake, Ice Lake, Tiger Lake, Rocket Lake.
    family == 6
        && matches!(model, 0x4e | 0x55 | 0x5e | 0x66 | 0x6a | 0x6c | 0x7d | 0x7e | 0x8c | 0x8d | 0x8e | 0x9e | 0xa5 | 0xa6 | 0xa7)
}

const GDS_CTRL: u64 = 1 << 25;
const GDS_NO: u64 = 1 << 26;
const IA32_MCU_OPT_CTRL: u32 = 0x123;
const GDS_MITG_DIS: u64 = 1 << 4;
/// In `DE_CFG` of Zen 2: no Zenbleed, at some cost ("FP_BACKUP_FIX").
const ZEN2_FP_BACKUP_FIX: u64 = 1 << 9;

/// Zen 2 has Zenbleed (CVE-2023-20593) until its microcode is new enough. `signature` is EAX of leaf 1. The numbers are Linux's (arch/x86/kernel/cpu/amd.c, January 2027).
const fn zenbleed(signature: u32, microcode: u32) -> bool {
    let family = (signature >> 8 & 0xf) + (signature >> 20 & 0xff);
    let model = signature >> 4 & 0xf | signature >> 12 & 0xf0;
    let good = match (family, model) {
        (0x17, 0x30..=0x3f) => 0x0830_107b,
        (0x17, 0x60..=0x67) => 0x0860_010c,
        (0x17, 0x68..=0x6f) => 0x0860_8107,
        (0x17, 0x70..=0x7f) => 0x0870_1033,
        (0x17, 0xa0..=0xaf) => 0x08a0_0009,
        // No number is known for these, so always the bit in `DE_CFG`.
        (0x17, 0x40..=0x4f | 0x90..=0x91) => u32::MAX,
        _ => return false,
    };
    microcode < good
}

/// Whether programs may use AVX on this CPU, after turning on what keeps its registers from leaking. In a virtual machine the host sees
/// to that, and where it does not say that it has, the answer is no.
pub(super) fn vector_state() -> VectorState {
    const XSAVE_AND_AVX: u32 = 1 << 26 | 1 << 28;
    let [max, ebx, ecx, edx] = cpuid(0, 0);
    let [signature, _, features, _] = cpuid(1, 0);
    // The upper halves have to be where `fpu::State` has them: 256 bytes, 576 bytes in.
    if max < 0xd || features & XSAVE_AND_AVX != XSAVE_AND_AVX || cpuid(0xd, 0)[0] & 7 != 7 || cpuid(0xd, 2)[..2] != [256, 576] {
        return VectorState::Missing;
    }
    let safe = if is_amd_family_vendor(ebx, edx, ecx) {
        // The register is read only where the answer matters.
        !zenbleed(signature, 0) || !zenbleed(signature, rdmsr(IA32_MICROCODE_REVISION) as u32) || !is_virtual() && {
            wrmsr(DE_CFG, rdmsr(DE_CFG) | ZEN2_FP_BACKUP_FIX);
            rdmsr(DE_CFG) & ZEN2_FP_BACKUP_FIX != 0
        }
    } else if gathers_leak(signature) {
        let arch = arch_capabilities();
        arch & GDS_NO != 0 || arch & GDS_CTRL != 0 && {
            let control = rdmsr(IA32_MCU_OPT_CTRL);
            if control & GDS_MITG_DIS != 0 {
                wrmsr(IA32_MCU_OPT_CTRL, control & !GDS_MITG_DIS);
            }
            rdmsr(IA32_MCU_OPT_CTRL) & GDS_MITG_DIS == 0
        }
    } else {
        true
    };
    if safe { VectorState::On { skips: cpuid(0xd, 1)[0] & 1 != 0 } } else { VectorState::Leaks }
}

/// For the log: whether `LFENCE` held back what comes after it before Toren saw to it, and whether it does now. `None` where nothing
/// had to be done.
#[cfg(feature = "selftest")]
pub fn lfence_state() -> Option<(bool, bool)> {
    let before = LFENCE_BEFORE.load(core::sync::atomic::Ordering::Relaxed);
    (before != 0).then(|| (before & LFENCE_SERIALIZES != 0, rdmsr(DE_CFG) & LFENCE_SERIALIZES != 0))
}

pub(crate) fn has_pcid() -> bool {
    cpuid(1, 0)[2] & (1 << 17) != 0
}

/// Before a guest runs: empties the L1 data cache of whatever this CPU has worked with, where the processor
/// lets a guest read it (L1TF, CVE-2018-3646). The same command clears the buffers that `VERW` does.
/// The other hardware thread of the core could fill it again, so it rests or runs no program (`sched::stay_alone`), unless the
/// user has chosen `threads=shared`.
#[cfg(feature = "hypervisor")]
pub(crate) fn flush_before_guest() {
    const IA32_FLUSH_CMD: u32 = 0x10b;
    const L1D_FLUSH: u32 = 1 << 28;
    /// The hypervisor below has done it.
    const SKIP_L1DFL_VMENTRY: u64 = 1 << 3;
    if cpuid(0, 0)[0] < 7 {
        return;
    }
    let features = cpuid(7, 0)[3];
    if features & L1D_FLUSH != 0 && arch_capabilities() & (RDCL_NO | SKIP_L1DFL_VMENTRY) == 0 {
        wrmsr(IA32_FLUSH_CMD, 1);
    }
}

/// What the kernel does at each way in from a program that it is protected from (`KernelBranches::EachEntry`), as `PerCpu::at_entry` has it.
pub(super) const ENTRY_OPEN: u8 = 0;
/// IBRS, and off again for the program.
pub(super) const ENTRY_IBRS: u8 = 1;
/// The barrier (IBPB), which forgets all branches, the program's own too. For AMD's Zen 1 and Zen 2 (DOS-315). They can also be
/// made to mispredict returns (Retbleed), which IBRS does not stop there and the barrier does (DOS-324).
pub(super) const ENTRY_BARRIER: u8 = 2;

/// The entry code of `ENTRY_BARRIER`: as `ibpb` with `fill_rsb`, since these processors' barrier leaves the return buffer. It uses rax, rcx,
/// rdx and r8. No branch before it.
macro_rules! entry_barrier {
    () => {
        concat!(
            "mov ecx, 0x49\n mov eax, 1\n xor edx, edx\n wrmsr\n mov r8d, 16\n",
            "92: call 93f\n int3\n 93: call 94f\n int3\n 94: add rsp, 16\n dec r8d\n jnz 92b\n lfence\n"
        )
    };
}
pub(super) use entry_barrier;
const _: () = assert!(IA32_PRED_CMD == 0x49);

pub(crate) fn ibpb(fill_rsb: bool) {
    // The local CPU enumerated support for IA32_PRED_CMD.IBPB.
    if fill_rsb {
        // SAFETY: the IRQ-disabled domain switch is on a CPU with IBPB.
        unsafe { fill_return_buffer::<true>() };
    } else {
        wrmsr(IA32_PRED_CMD, 1);
    }
}

/// Caller keeps interrupts disabled and must have IBPB if ISSUE_IBPB is true.
#[inline(always)]
unsafe fn fill_return_buffer<const ISSUE_IBPB: bool>() {
    // SAFETY: Keep WRMSR and the fill together. Each iteration adds two
    // trap targets and restores both stack slots without a RET.
    unsafe {
        asm!(
            ".if {issue_ibpb}",
            "wrmsr",
            ".endif",
            "mov r8d, 16",
            "2:",
            "call 3f",
            "int3",
            "3:",
            "call 4f",
            "int3",
            "4:",
            "add rsp, 16",
            "dec r8d",
            "jnz 2b",
            "lfence",
            issue_ibpb = const ISSUE_IBPB as u8,
            in("ecx") IA32_PRED_CMD,
            in("eax") 1u32,
            in("edx") 0u32,
            out("r8") _,
        );
    }
}

#[cfg(feature = "selftest")]
const _: () = {
    // Ryzen 7 3700X and 5700X3D, a Zen 4 that says that it always does it, families 0Fh and 11h.
    assert!(lfence_needs_bit(0x0087_0f10, 0));
    assert!(lfence_needs_bit(0x00a2_0f12, 0));
    assert!(!lfence_needs_bit(0x00a6_0f12, 1 << 2));
    assert!(!lfence_needs_bit(0x0002_0f12, 0));
    assert!(!lfence_needs_bit(0x0020_0f31, 0));
    // Zen 1: Ryzen 7 1700, 2700X, 2400G, 3400G and an Athlon 3000G (Dali, model 20h); Hygon's first and a later one.
    assert!(divider_leaks(0x0080_0f11));
    assert!(divider_leaks(0x0080_0f82));
    assert!(divider_leaks(0x0081_0f10));
    assert!(divider_leaks(0x0081_0f81));
    assert!(divider_leaks(0x0082_0f01));
    assert!(divider_leaks(0x0090_0f01));
    assert!(divider_leaks(0x0091_0f00));
    // Zen 2 in the same family (EPYC 7002, 4800H, 3700X), Zen 3, E2-9000e.
    assert!(!divider_leaks(0x0083_0f10));
    assert!(!divider_leaks(0x0086_0f01));
    assert!(!divider_leaks(0x0087_0f10));
    assert!(!divider_leaks(0x00a2_0f12));
    assert!(!divider_leaks(0x0067_0f00));
    // Ryzen 7 3700X, with and without IBRS; 5700X3D; E2-9000e.
    assert!(barrier_at_entry(0x0087_0f10, AMD_IBPB));
    assert!(barrier_at_entry(0x0087_0f10, AMD_IBPB | AMD_IBRS));
    assert!(!barrier_at_entry(0x0087_0f10, AMD_IBRS));
    assert!(!barrier_at_entry(0x0087_0f10, 0));
    assert!(!barrier_at_entry(0x00a2_0f12, AMD_IBPB));
    assert!(!barrier_at_entry(0x0067_0f00, AMD_IBPB));
    assert!(intel_clear_buffers(MD_CLEAR, 0, false));
    assert!(!intel_clear_buffers(0, 0, true));
    assert!(!intel_clear_buffers(MD_CLEAR, MDS_NO, true));
    assert!(!intel_clear_buffers(MD_CLEAR, MDS_NO | TSX_CTRL, false));
    assert!(intel_clear_buffers(0, MDS_NO | TSX_CTRL, true));
    assert!(!intel_clear_buffers(MD_CLEAR, MDS_NO | TSX_CTRL | TAA_NO, true));
    assert!(intel_clear_buffers(0, MDS_NO | FB_CLEAR, false));
    assert!(!intel_clear_buffers(0, MDS_NO | FB_CLEAR | MMIO_STALE_DATA_NO, false));
    assert!(intel_clear_buffers(0, MDS_NO | RFDS_CLEAR, false));
    assert!(!intel_clear_buffers(0, MDS_NO | RFDS_CLEAR | RFDS_NO, false));
    const NEW: u64 = RDCL_NO | MDS_NO | TAA_NO;
    assert!(matches!(intel_buffers(MD_CLEAR, 0, false), Buffers::Cleared));
    assert!(matches!(intel_buffers(0, 0, false), Buffers::Left));
    assert!(matches!(intel_buffers(0, MDS_NO, true), Buffers::Left));
    assert!(matches!(intel_buffers(MD_CLEAR, NEW, true), Buffers::Unneeded));
    // Zen 2.
    assert!(matches!(amd_buffers(0x0087_0f10, 0, 0, 0), Buffers::Unneeded));
    // Zen 3: microcode that is too old, new enough, or for another processor, and what a hypervisor or a later one can say.
    assert!(matches!(amd_buffers(0x00a2_0f12, 0, 0, 0x0a20_1210), Buffers::Left));
    assert!(matches!(amd_buffers(0x00a2_0f12, 0, 0, 0x0a20_1211), Buffers::Cleared));
    assert!(matches!(amd_buffers(0x00a2_0f12, 0, 0, 0x0a20_1300), Buffers::Left));
    assert!(matches!(amd_buffers(0x00a2_0f12, AMD_VERW_CLEAR, 0, 0), Buffers::Cleared));
    assert!(matches!(amd_buffers(0x00a2_0f12, 0, TSA_SQ_L1_NO, 0), Buffers::Unneeded));
    // Zen 5, and a model of its family that AMD does not name.
    assert!(matches!(amd_buffers(0x00b4_0f40, 0, TSA_SQ_L1_NO, 0), Buffers::Left));
    assert!(matches!(amd_buffers(0x00b4_0f40, AMD_VERW_CLEAR, 0, 0), Buffers::Cleared));
    assert!(matches!(amd_buffers(0x00b4_0f40, 0, TSA_SQ_L1_NO | TSA_FILL_NO, 0), Buffers::Unneeded));
    assert!(matches!(amd_buffers(0x00b5_0f00, 0, 0, 0), Buffers::Unneeded));
    assert!(intel_threads_leak(0, false));
    assert!(intel_threads_leak(RDCL_NO, false));
    assert!(intel_threads_leak(MDS_NO, false));
    assert!(!intel_threads_leak(RDCL_NO | MDS_NO, false));
    assert!(intel_threads_leak(RDCL_NO | MDS_NO, true));
    assert!(!intel_threads_leak(NEW, true));
    assert!(intel_threads_leak(NEW | FB_CLEAR, false));
    assert!(!intel_threads_leak(NEW | FB_CLEAR | MMIO_STALE_DATA_NO, false));
    // An i5-7200U has GDS, an i5-3230M and an i5-4300U do not.
    assert!(gathers_leak(0x0008_06e9) && !gathers_leak(0x0003_06a9) && !gathers_leak(0x0004_0651));
    // A Ryzen 7 3700X before and after its fix, a 5700X3D, and a Steam Deck.
    assert!(zenbleed(0x0087_0f10, 0x0870_1030) && !zenbleed(0x0087_0f10, 0x0870_1035));
    assert!(!zenbleed(0x00a2_0f12, 0) && zenbleed(0x0089_0f02, 0x0890_0203));
    assert!(!amd_speculation_policy(0).fill_rsb);
    assert!(amd_speculation_policy(AMD_IBPB).fill_rsb);
    assert!(amd_speculation_policy(AMD_IBPB | AMD_IBPB_RET).ibpb);
    assert!(!amd_speculation_policy(AMD_IBPB | AMD_IBPB_RET).fill_rsb);
};

pub fn rdmsr(msr: u32) -> u64 {
    let (lo, hi): (u32, u32);
    unsafe { asm!("rdmsr", in("ecx") msr, out("eax") lo, out("edx") hi, options(nomem, nostack, preserves_flags)) };
    ((hi as u64) << 32) | lo as u64
}

#[inline]
pub fn wrmsr(msr: u32, v: u64) {
    try_wrmsr(msr, v).expect("attempt to clear pinned EFER.NXE");
}

#[derive(Debug, PartialEq, Eq)]
pub(crate) struct PinnedBitCleared;

#[inline]
fn try_wrmsr(msr: u32, v: u64) -> Result<(), PinnedBitCleared> {
    if msr == EFER && v & EFER_NXE == 0 {
        return Err(PinnedBitCleared);
    }
    // SAFETY: The caller selected the MSR and NXE has been checked.
    unsafe { write_msr_raw(msr, v) };
    if msr == EFER {
        verify_efer();
    }
    Ok(())
}

unsafe extern "C" {
    fn toren_try_rdmsr(msr: u32, value: *mut u64) -> bool;
    fn toren_try_wrmsr(msr: u32, value: u64) -> bool;
    static toren_try_rdmsr_at: u8;
    static toren_try_wrmsr_at: u8;
}

core::arch::global_asm!(
    ".section .text,\"ax\"",
    // Global (and hidden) so Rust code in any codegen unit can link to them (DOS-189).
    ".global toren_try_rdmsr, toren_try_rdmsr_at, toren_try_wrmsr, toren_try_wrmsr_at, toren_msr_resume",
    ".hidden toren_try_rdmsr, toren_try_rdmsr_at, toren_try_wrmsr, toren_try_wrmsr_at, toren_msr_resume",
    "toren_try_rdmsr:",
    "mov ecx, edi",
    "toren_try_rdmsr_at: rdmsr",
    "shl rdx, 32",
    "or rax, rdx",
    "mov [rsi], rax",
    "mov eax, 1",
    "ret",
    "toren_try_wrmsr:",
    "mov ecx, edi",
    "mov eax, esi",
    "mov rdx, rsi",
    "shr rdx, 32",
    "toren_try_wrmsr_at: wrmsr",
    "mov eax, 1",
    "ret",
    // The fault's frame is at `rdi`: back to who called, with what that function must keep, and the answer no.
    "toren_msr_resume:",
    "mov rbx, [rdi + {rbx}]",
    "mov rbp, [rdi + {rbp}]",
    "mov r12, [rdi + {r12}]",
    "mov r13, [rdi + {r13}]",
    "mov r14, [rdi + {r14}]",
    "mov r15, [rdi + {r15}]",
    "mov rsp, [rdi + {rsp}]",
    "xor eax, eax",
    "ret",
    rbx = const core::mem::offset_of!(super::idt::Frame, rbx),
    rbp = const core::mem::offset_of!(super::idt::Frame, rbp),
    r12 = const core::mem::offset_of!(super::idt::Frame, r12),
    r13 = const core::mem::offset_of!(super::idt::Frame, r13),
    r14 = const core::mem::offset_of!(super::idt::Frame, r14),
    r15 = const core::mem::offset_of!(super::idt::Frame, r15),
    rsp = const core::mem::offset_of!(super::idt::Frame, rsp),
);

/// Model-specific register `msr`, or `None` if this CPU does not have it. Only with interrupts off: a fault leaves them off.
pub(super) fn try_rdmsr(msr: u32) -> Option<u64> {
    debug_assert!(!crate::arch::interrupts_enabled());
    let mut value = 0;
    // SAFETY: reading has no effect here, and `resume_msr` takes care of the fault.
    unsafe { toren_try_rdmsr(msr, &mut value) }.then_some(value)
}

/// Write `msr`, for a register that this CPU may lack; `false` then. Interrupts as in [`try_rdmsr`].
pub(super) fn try_wrmsr_probe(msr: u32, value: u64) -> bool {
    debug_assert!(!crate::arch::interrupts_enabled());
    debug_assert!(msr != EFER);
    // SAFETY: the caller chose a register that has nothing to do with memory, and `resume_msr` takes care of the fault.
    unsafe { toren_try_wrmsr(msr, value) }
}

/// A fault in [`try_rdmsr`] or [`try_wrmsr_probe`] is their answer, and does not return here.
pub(crate) fn resume_msr(f: &super::idt::Frame) {
    unsafe extern "C" {
        fn toren_msr_resume(f: &super::idt::Frame) -> !;
    }
    let at = [core::ptr::addr_of!(toren_try_rdmsr_at) as u64, core::ptr::addr_of!(toren_try_wrmsr_at) as u64];
    if f.vector == 13 && f.cs & 3 == 0 && at.contains(&f.rip) {
        // SAFETY: the fault came in one of the two functions, which has nothing on the stack but its return address,
        // in ring 0, so on the same stack as this.
        unsafe { toren_msr_resume(f) }
    }
}

#[inline(always)]
unsafe fn write_msr_raw(msr: u32, v: u64) {
    unsafe {
        asm!("wrmsr", in("ecx") msr, in("eax") v as u32, in("edx") (v >> 32) as u32, options(nostack, preserves_flags))
    };
}

fn verify_efer() {
    let observed = rdmsr(EFER);
    if observed & EFER_NXE == 0 {
        // SAFETY: Restore the mandatory bit while preserving other EFER bits.
        unsafe { write_msr_raw(EFER, observed | EFER_NXE) };
        if rdmsr(EFER) & EFER_NXE == 0 {
            crate::arch::halt();
        }
        crate::panic::bug_with(crate::panic::Bug::ControlPinLost, format_args!("EFER.NXE restored"));
    }
}

pub fn read_cr3() -> u64 {
    let v: u64;
    unsafe { asm!("mov {}, cr3", out(reg) v, options(nomem, nostack, preserves_flags)) };
    v
}

pub fn write_cr3(v: u64) {
    unsafe { asm!("mov cr3, {}", in(reg) v, options(nostack, preserves_flags)) };
}

const CR0_WP: u64 = 1 << 16;
const CR4_PGE: u64 = 1 << 7;
const CR4_UMIP: u64 = 1 << 11;
const CR4_PCIDE: u64 = 1 << 17;
const CR4_SMEP: u64 = 1 << 20;
const CR4_SMAP: u64 = 1 << 21;

#[derive(Clone, Copy, Debug)]
pub(crate) enum Control {
    Cr0,
    Cr4,
}

impl Control {
    pub(crate) fn read(self) -> u64 {
        let v: u64;
        unsafe {
            match self {
                Self::Cr0 => asm!("mov {}, cr0", out(reg) v, options(nomem, nostack, preserves_flags)),
                Self::Cr4 => asm!("mov {}, cr4", out(reg) v, options(nomem, nostack, preserves_flags)),
            }
        }
        v
    }

    fn pinned(self) -> u64 {
        match self {
            Self::Cr0 => CR0_WP,
            Self::Cr4 => supported_cr4_pins(),
        }
    }

    /// Reject a write that would clear a pinned host protection.
    ///
    /// # Safety
    /// The caller must remain on this CPU and preserve all other hardware
    /// and memory-safety invariants for the control register.
    pub(crate) unsafe fn write(self, v: u64) -> Result<(), PinnedBitCleared> {
        unsafe { self.write_with_readback(v, Self::read) }
    }

    unsafe fn write_with_readback(
        self, v: u64, readback: impl FnOnce(Self) -> u64,
    ) -> Result<(), PinnedBitCleared> {
        let pinned = self.pinned();
        if v & pinned != pinned {
            return Err(PinnedBitCleared);
        }
        // SAFETY: The caller owns the current CPU's control state.
        unsafe { self.write_raw(v) };
        self.verify_pins(readback(self));
        Ok(())
    }

    #[inline(always)]
    unsafe fn write_raw(self, v: u64) {
        unsafe {
            match self {
                Self::Cr0 => asm!("mov cr0, {}", in(reg) v, options(nostack, preserves_flags)),
                Self::Cr4 => asm!("mov cr4, {}", in(reg) v, options(nostack, preserves_flags)),
            }
        }
    }

    #[inline(never)]
    fn verify_pins(self, observed: u64) {
        let pinned = self.pinned();
        if observed & pinned != pinned {
            // SAFETY: Restore only the required bits for this CPU.
            unsafe { self.write_raw(observed | pinned) };
            if self.read() & pinned != pinned {
                crate::arch::halt();
            }
            crate::panic::bug_with(
                crate::panic::Bug::ControlPinLost,
                format_args!("{self:?} protection bits {:#x} restored", pinned & !observed),
            );
        }
    }

}

pub fn invlpg(addr: u64) {
    unsafe { asm!("invlpg [{}]", in(reg) addr, options(nostack, preserves_flags)) };
}

const EFER: u32 = 0xC000_0080;
const EFER_NXE: u64 = 1 << 11;
const PAT: u32 = 0x277;

pub fn enable_nx() {
    wrmsr(EFER, rdmsr(EFER) | EFER_NXE);
}

pub fn enable_syscall() {
    wrmsr(EFER, rdmsr(EFER) | 1);
}

pub fn set_pat(v: u64) {
    wrmsr(PAT, v);
    unsafe { asm!("wbinvd", options(nostack, preserves_flags)) };
}

// Vilka skydd som faktiskt slogs på (bitmask, för `security`).
pub const PROT_WP: u32 = 1 << 0;
pub const PROT_SMEP: u32 = 1 << 1;
pub const PROT_SMAP: u32 = 1 << 2;
pub const PROT_UMIP: u32 = 1 << 3;
pub const PROT_NX: u32 = 1 << 4;
static ENABLED: AtomicU32 = AtomicU32::new(0);

// Policy comes from this CPU and constants in the kernel image. There is
// no writable policy table to corrupt, and no AP publication dependency.
fn supported_cr4_pins() -> u64 {
    if max_leaf() < 7 {
        return 0;
    }
    let [_, ebx, ecx, _] = cpuid(7, 0);
    (u64::from(ebx & (1 << 7) != 0) * CR4_SMEP)
        | (u64::from(ebx & (1 << 20) != 0) * CR4_SMAP)
        | (u64::from(ecx & (1 << 2) != 0) * CR4_UMIP)
}

/// Enable and pin the supported host protections on the current CPU. It runs
/// on the kernel's root (CR4.PCIDE can only be set with PCID 0 in CR3).
pub fn enable_protections() {
    serialize_lfence();
    keep_divisions_apart();
    let cr4 = supported_cr4_pins();
    // With isolation no kernel page may stay in the TLB while a program runs:
    // no global pages, also if the firmware or the bootloader had them on.
    let paging = match (super::isolation::on(), super::isolation::pcid()) {
        (false, _) => CR4_PGE,
        (true, true) => CR4_PCIDE,
        (true, false) => 0,
    };
    // SAFETY: Boot runs pinned to this CPU and sets only supported bits.
    unsafe {
        Control::Cr0.write(Control::Cr0.read() | CR0_WP).expect("enable WP");
        Control::Cr4.write(Control::Cr4.read() & !CR4_PGE | cr4 | paging).expect("enable CR4 protections");
    }
    let on = PROT_NX | PROT_WP
        | u32::from(cr4 & CR4_SMEP != 0) * PROT_SMEP
        | u32::from(cr4 & CR4_SMAP != 0) * PROT_SMAP
        | u32::from(cr4 & CR4_UMIP != 0) * PROT_UMIP;
    ENABLED.store(on, Ordering::Relaxed);
}

// The optional VMX backend adjusts host CR0/CR4 using Intel's fixed
// masks. Check the same masks before it is allowed to write host state.
#[cfg(feature = "hypervisor")]
pub(crate) fn vmx_preserves_pins() -> bool {
    const VMX_CR0_FIXED1: u32 = 0x487;
    const VMX_CR4_FIXED1: u32 = 0x489;
    Control::Cr0.pinned() & !rdmsr(VMX_CR0_FIXED1) == 0
        && Control::Cr4.pinned() & !rdmsr(VMX_CR4_FIXED1) == 0
}

#[cfg(feature = "hypervisor")]
pub(crate) fn verify_host_protections() {
    Control::Cr0.verify_pins(Control::Cr0.read());
    Control::Cr4.verify_pins(Control::Cr4.read());
    verify_efer();
}

#[cfg(feature = "selftest")]
pub fn simulate_lost_wp() {
    crate::sync::without_interrupts(|| {
        // SAFETY: Write the unchanged CR0. Only its sampled read-back
        // is perturbed so this crash fixture never disables WP.
        unsafe { Control::Cr0.write_with_readback(Control::Cr0.read(), |reg| reg.read() & !CR0_WP) }
            .expect("unchanged CR0 must be accepted");
    });
}

#[cfg(feature = "selftest")]
pub fn test_amd_rsb_fill() -> Option<&'static str> {
    let [_, ebx, ecx, edx] = cpuid(0, 0);
    if !is_amd_family_vendor(ebx, edx, ecx) {
        return None;
    }
    crate::sync::without_interrupts(|| {
        if user_speculation_policy().fill_rsb {
            ibpb(true);
            Some("ibpb")
        } else {
            // SAFETY: interrupts are off. TCG filters out IBPB, but
            // can execute the same stack-balanced fill without WRMSR.
            unsafe { fill_return_buffer::<false>() };
            Some("fill-only")
        }
    })
}

#[cfg(feature = "selftest")]
pub fn test_control_register_pins() -> bool {
    crate::sync::without_interrupts(|| {
        let cr0 = Control::Cr0.read();
        let cr4 = Control::Cr4.read();
        let efer = rdmsr(EFER);
        let pins = supported_cr4_pins();
        if cr0 & CR0_WP == 0 || cr4 & pins != pins || efer & EFER_NXE == 0 {
            return false;
        }
        // SAFETY: Only a pinned bit is requested clear. The central
        // writers must reject each request and leave the register intact.
        let wp_ok = unsafe { Control::Cr0.write(cr0 & !CR0_WP) } == Err(PinnedBitCleared);
        let optional_ok = [CR4_SMEP, CR4_SMAP, CR4_UMIP].into_iter().all(|bit| {
            let removed = unsafe { Control::Cr4.write(cr4 & !bit) };
            removed == if pins & bit != 0 { Err(PinnedBitCleared) } else { Ok(()) }
        });
        let nx_ok = try_wrmsr(EFER, efer & !EFER_NXE) == Err(PinnedBitCleared);
        wp_ok && optional_ok && nx_ok
            && Control::Cr0.read() == cr0 && Control::Cr4.read() == cr4 && rdmsr(EFER) == efer
    })
}

pub fn enabled_protections() -> u32 {
    ENABLED.load(Ordering::Relaxed)
}

pub fn has_rdrand() -> bool {
    cpuid(1, 0)[2] & (1 << 30) != 0
}

/// AMD SME (minneskryptering) stöds av CPU:n.
pub fn has_sme() -> bool {
    max_ext_leaf() >= 0x8000_001F && cpuid(0x8000_001F, 0)[0] & 1 != 0
}

/// Intel TME (minneskryptering) stöds av CPU:n.
pub fn has_tme() -> bool {
    max_leaf() >= 7 && cpuid(7, 0)[2] & (1 << 13) != 0
}

/// The TSC, read after every load before it.
pub fn rdtsc_after_loads() -> u64 {
    // SAFETY: a fence without effect on memory.
    unsafe { asm!("lfence", options(nostack, preserves_flags)) };
    rdtsc()
}

pub fn rdtsc() -> u64 {
    let (lo, hi): (u32, u32);
    unsafe { asm!("rdtsc", out("eax") lo, out("edx") hi, options(nomem, nostack, preserves_flags)) };
    ((hi as u64) << 32) | lo as u64
}

pub fn has_rdseed() -> bool {
    max_leaf() >= 7 && cpuid(7, 0)[1] & (1 << 18) != 0
}

/// Fills `out` from RDSEED (the CPU's conditioned seed source), or from RDRAND on a CPU
/// without RDSEED. Returns how many words were filled from the start of `out`: fewer if the
/// source kept failing (it may run dry under load), 0 without either instruction.
pub fn hw_seed(out: &mut [u64]) -> usize {
    let seed = has_rdseed();
    if !seed && !has_rdrand() {
        return 0;
    }
    for (n, slot) in out.iter_mut().enumerate() {
        let mut got = None;
        // Intel suggests retrying RDSEED with a pause; RDRAND rarely needs more than one try.
        for _ in 0..128 {
            let v: u64;
            let ok: u8;
            if seed {
                unsafe { asm!("rdseed {}", "setc {}", out(reg) v, out(reg_byte) ok, options(nomem, nostack)) };
            } else {
                unsafe { asm!("rdrand {}", "setc {}", out(reg) v, out(reg_byte) ok, options(nomem, nostack)) };
            }
            if ok != 0 {
                got = Some(v);
                break;
            }
            core::hint::spin_loop();
        }
        match got {
            Some(v) => *slot = v,
            None => return n,
        }
    }
    out.len()
}

pub fn random_u64() -> u64 {
    if has_rdrand() {
        for _ in 0..32 {
            let v: u64;
            let ok: u8;
            unsafe { asm!("rdrand {}", "setc {}", out(reg) v, out(reg_byte) ok, options(nomem, nostack)) };
            if ok != 0 {
                return v;
            }
        }
    }
    // Reserv: tidsstämpelräknaren, omblandad. Svag entropi, men bättre än inget.
    let mut x = rdtsc() ^ 0x9E37_79B9_7F4A_7C15;
    x ^= x >> 33;
    x = x.wrapping_mul(0xff51_afd7_ed55_8ccd);
    x ^= x >> 33;
    x
}
