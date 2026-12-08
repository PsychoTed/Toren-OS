//! Kontrollregister, MSR:er och CPU-funktioner.

use core::arch::asm;
use core::sync::atomic::{AtomicU32, Ordering};

pub fn cpuid(leaf: u32, sub: u32) -> [u32; 4] {
    let r = core::arch::x86_64::__cpuid_count(leaf, sub);
    [r.eax, r.ebx, r.ecx, r.edx]
}

fn max_leaf() -> u32 {
    cpuid(0, 0)[0]
}

fn max_ext_leaf() -> u32 {
    cpuid(0x8000_0000, 0)[0]
}

pub fn rdmsr(msr: u32) -> u64 {
    let (lo, hi): (u32, u32);
    unsafe { asm!("rdmsr", in("ecx") msr, out("eax") lo, out("edx") hi, options(nomem, nostack, preserves_flags)) };
    ((hi as u64) << 32) | lo as u64
}

pub fn wrmsr(msr: u32, v: u64) {
    unsafe {
        asm!("wrmsr", in("ecx") msr, in("eax") v as u32, in("edx") (v >> 32) as u32, options(nostack, preserves_flags))
    };
}

pub fn read_cr3() -> u64 {
    let v: u64;
    unsafe { asm!("mov {}, cr3", out(reg) v, options(nomem, nostack, preserves_flags)) };
    v
}

pub fn write_cr3(v: u64) {
    unsafe { asm!("mov cr3, {}", in(reg) v, options(nostack, preserves_flags)) };
}

fn read_cr0() -> u64 {
    let v: u64;
    unsafe { asm!("mov {}, cr0", out(reg) v, options(nomem, nostack, preserves_flags)) };
    v
}

fn read_cr4() -> u64 {
    let v: u64;
    unsafe { asm!("mov {}, cr4", out(reg) v, options(nomem, nostack, preserves_flags)) };
    v
}

pub fn invlpg(addr: u64) {
    unsafe { asm!("invlpg [{}]", in(reg) addr, options(nostack, preserves_flags)) };
}

const EFER: u32 = 0xC000_0080;
const PAT: u32 = 0x277;

pub fn enable_nx() {
    wrmsr(EFER, rdmsr(EFER) | (1 << 11));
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

/// Slå på de skydd processorn stöder:
/// - WP: kärnan kan inte heller skriva till skrivskyddade sidor
/// - SMEP/SMAP: kärnan kan inte köra eller av misstag läsa användarminne
/// - UMIP: program i användarläge kan inte läsa ut GDT/IDT-adresser (läcker KASLR)
pub fn enable_protections() {
    let mut on = PROT_NX;
    unsafe {
        asm!("mov cr0, {}", in(reg) read_cr0() | (1 << 16), options(nostack, preserves_flags));
    }
    on |= PROT_WP;
    let mut cr4 = read_cr4() | (1 << 7); // PGE: globala sidor
    if max_leaf() >= 7 {
        let [_, ebx, ecx, _] = cpuid(7, 0);
        if ebx & (1 << 7) != 0 {
            cr4 |= 1 << 20;
            on |= PROT_SMEP;
        }
        if ebx & (1 << 20) != 0 {
            cr4 |= 1 << 21;
            on |= PROT_SMAP;
        }
        if ecx & (1 << 2) != 0 {
            cr4 |= 1 << 11;
            on |= PROT_UMIP;
        }
    }
    unsafe { asm!("mov cr4, {}", in(reg) cr4, options(nostack, preserves_flags)) };
    ENABLED.store(on, Ordering::Relaxed);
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

pub fn rdtsc() -> u64 {
    let (lo, hi): (u32, u32);
    unsafe { asm!("rdtsc", out("eax") lo, out("edx") hi, options(nomem, nostack, preserves_flags)) };
    ((hi as u64) << 32) | lo as u64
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
