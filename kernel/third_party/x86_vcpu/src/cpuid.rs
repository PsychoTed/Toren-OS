//! What a guest sees when it asks what the CPU can do. Only the leaves listed here are answered.

use raw_cpuid::{CpuIdResult, cpuid};

const NOTHING: CpuIdResult = CpuIdResult { eax: 0, ebx: 0, ecx: 0, edx: 0 };
/// Highest leaves answered.
const LAST_BASIC: u32 = 0x16;
const LAST_EXTENDED: u32 = 0x8000_0021;

/// The answer to `CPUID` with this leaf and subleaf. `host_mhz` stands in for a CPU that does not
/// tell its frequency. `verw_clears`: see `X86HostOps`.
pub(crate) fn guest_cpuid(
    leaf: u32,
    subleaf: u32,
    verw_clears: impl FnOnce() -> bool,
    host_mhz: impl FnOnce() -> u32,
) -> CpuIdResult {
    filter(leaf, subleaf, |leaf| cpuid!(leaf, subleaf), verw_clears, host_mhz)
}

fn filter(
    leaf: u32,
    subleaf: u32,
    host: impl Fn(u32) -> CpuIdResult,
    verw_clears: impl FnOnce() -> bool,
    host_mhz: impl FnOnce() -> u32,
) -> CpuIdResult {
    match leaf {
        0 => {
            let res = host(leaf);
            CpuIdResult { eax: res.eax.min(LAST_BASIC), ..res }
        }
        1 => {
            // DTES64, MONITOR, DS-CPL, VMX, SMX, EIST, TM2, PDCM and PCID.
            const HIDDEN_ECX: u32 =
                1 << 2 | 1 << 3 | 1 << 4 | 1 << 5 | 1 << 6 | 1 << 7 | 1 << 8 | 1 << 15 | 1 << 17;
            // x2APIC, the timer's TSC deadline mode, and "this is a virtual machine".
            const SHOWN_ECX: u32 = 1 << 21 | 1 << 24 | 1 << 31;
            // Machine check, MTRR, debug store, thermal control and hyper-threading.
            const HIDDEN_EDX: u32 =
                1 << 7 | 1 << 12 | 1 << 14 | 1 << 21 | 1 << 22 | 1 << 28 | 1 << 29 | 1 << 31;
            const APIC: u32 = 1 << 9;
            let res = host(leaf);
            CpuIdResult {
                eax: res.eax,
                // One CPU, with APIC ID 0.
                ebx: res.ebx & 0xffff | 1 << 16,
                ecx: res.ecx & !(HIDDEN_ECX | crate::xstate::EXTENDED_CPUID_1_ECX) | SHOWN_ECX,
                edx: res.edx & !HIDDEN_EDX | APIC,
            }
        }
        2 => host(leaf),
        // Caches: not shared with another CPU.
        4 => {
            let res = host(leaf);
            CpuIdResult { eax: res.eax & 0x3fff, ..res }
        }
        0xb => CpuIdResult { ecx: subleaf, ..NOTHING },
        0x15 if host(0).eax >= leaf => host(leaf),
        0x16 => {
            let mhz = if host(0).eax >= leaf { host(leaf).eax & 0xffff } else { 0 };
            CpuIdResult { eax: if mhz == 0 { host_mhz() } else { mhz }, ..NOTHING }
        }
        // Linux uses the x2APIC without interrupt remapping only if it knows the hypervisor. It is told
        // KVM, with none of KVM's features.
        0x4000_0000 => CpuIdResult {
            eax: 0x4000_0001,
            ebx: u32::from_le_bytes(*b"KVMK"),
            ecx: u32::from_le_bytes(*b"VMKV"),
            edx: u32::from_le_bytes(*b"M\0\0\0"),
        },
        0x8000_0000 => {
            let res = host(leaf);
            CpuIdResult { eax: res.eax.min(LAST_EXTENDED), ..res }
        }
        0x8000_0001 => {
            // LAHF, CR8 as LOCK MOV CR0, ABM, SSE4A, misaligned SSE and prefetch.
            const SHOWN_ECX: u32 = 1 | 1 << 4 | 1 << 5 | 1 << 6 | 1 << 7 | 1 << 8;
            // Machine check, MTRR and RDTSCP: their MSRs are not the guest's.
            const HIDDEN_EDX: u32 = 1 << 7 | 1 << 12 | 1 << 14 | 1 << 27;
            const APIC: u32 = 1 << 9;
            let res = host(leaf);
            CpuIdResult { ecx: res.ecx & SHOWN_ECX, edx: (res.edx & !HIDDEN_EDX) | (res.edx & APIC), ..res }
        }
        0x8000_0002..=0x8000_0006 => host(leaf),
        // Only that the clock never stops or changes speed.
        0x8000_0007 => CpuIdResult { edx: host(leaf).edx & 1 << 8, ..NOTHING },
        // Only the address sizes. The rest are speculation controls, whose MSRs are refused.
        0x8000_0008 => CpuIdResult { eax: host(leaf).eax, ..NOTHING },
        // Only what the guest needs against TSA: whether VERW clears the buffers, and whether it must at all. The guest
        // runs VERW itself, so it protects its own programs from each other (DOS-325).
        0x8000_0021 if host(0x8000_0000).eax >= leaf => {
            const VERW_CLEAR: u32 = 1 << 5;
            // TSA_SQ_NO, TSA_L1_NO and TSA_FILL_NO.
            const SAFE: u32 = 1 << 1 | 1 << 2 | 1 << 7;
            let res = host(leaf);
            let clears = if verw_clears() { VERW_CLEAR } else { 0 };
            CpuIdResult { eax: res.eax & VERW_CLEAR | clears, ecx: res.ecx & SAFE, ..NOTHING }
        }
        _ => NOTHING,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const ALL: CpuIdResult = CpuIdResult { eax: !0, ebx: !0, ecx: !0, edx: !0 };

    fn guest(leaf: u32) -> CpuIdResult {
        filter(leaf, 0, |_| ALL, || false, || 1234)
    }

    #[test]
    fn hides_what_the_guest_cannot_use() {
        let one = guest(1);
        assert_eq!(one.ecx & crate::xstate::EXTENDED_CPUID_1_ECX, 0);
        assert_eq!(one.ecx & (1 << 5 | 1 << 17), 0);
        assert_eq!(one.ebx >> 16, 1);
        assert_eq!(guest(0x8000_0001).ecx & (1 << 2 | 1 << 11 | 1 << 16), 0);
        assert_eq!(guest(0x8000_0001).edx & 1 << 27, 0);
        for leaf in [7, 0xa, 0xd, 0x14, 0x4000_0001, 0x8000_000a, 0x8000_001f, 0xc000_0000] {
            assert_eq!(guest(leaf), NOTHING, "{leaf:#x}");
        }
    }

    #[test]
    fn says_what_linux_needs_to_start() {
        let nothing = |leaf| filter(leaf, 0, |_| NOTHING, || false, || 1234);
        assert_eq!(nothing(1).ecx, 1 << 21 | 1 << 24 | 1 << 31);
        assert_eq!(nothing(0x16).eax, 1234);
        assert_eq!(guest(0).eax, LAST_BASIC);
        assert_eq!(guest(0x8000_0000).eax, LAST_EXTENDED);
    }

    #[test]
    fn tells_how_to_clear_the_buffers() {
        assert_eq!(guest(0x8000_0021), CpuIdResult { eax: 1 << 5, ecx: 1 << 1 | 1 << 2 | 1 << 7, ..NOTHING });
        // Zen 3: it has the leaf, but only its microcode tells that VERW clears.
        let zen_3 = |leaf| CpuIdResult { eax: if leaf == 0x8000_0000 { 0x8000_0023 } else { 0 }, ..NOTHING };
        assert_eq!(filter(0x8000_0021, 0, zen_3, || true, || 0), CpuIdResult { eax: 1 << 5, ..NOTHING });
        assert_eq!(filter(0x8000_0021, 0, zen_3, || false, || 0), NOTHING);
        // Intel answers a leaf that it does not have with that of another.
        let intel = |leaf| CpuIdResult { eax: if leaf == 0x8000_0000 { 0x8000_0008 } else { !0 }, ..ALL };
        assert_eq!(filter(0x8000_0021, 0, intel, || true, || 0), NOTHING);
    }
}
