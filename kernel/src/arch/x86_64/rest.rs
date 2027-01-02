//! What a computer at rest uses (DOS-363), for the hardware test: as Toren rests today (`hlt`, C1), and in the deeper sleep C6. Only
//! the test's kernel has this, and every other one rests as before.
//!
//! Intel SDM volume 2, `MONITOR` and `MWAIT`, and volume 3, "Power and Thermal Management" (RAPL); AMD PPR, "RAPL".

use super::cpu::{cpuid, has_invariant_tsc, is_virtual, try_rdmsr};
use core::sync::atomic::{AtomicBool, Ordering};

const INTEL_UNIT: u32 = 0x606;
const INTEL_PACKAGE: u32 = 0x611;
const AMD_UNIT: u32 = 0xc001_0299;
const AMD_PACKAGE: u32 = 0xc001_029b;
/// How long the whole package was in C2, C3, C6, C7 and C8, in steps of the TSC.
const PACKAGE_REST: [(&str, u32); 5] = [("pc2", 0x60d), ("pc3", 0x3f8), ("pc6", 0x3f9), ("pc7", 0x3fa), ("pc8", 0x630)];
/// The argument of `mwait` for C6, on every Core processor since Nehalem.
const C6: u32 = 0x20;
const SETTLE_MS: u64 = 500;
const MEASURE_MS: u64 = 4_000;

static DEEP: AtomicBool = AtomicBool::new(false);

#[repr(align(64))]
struct Line(#[allow(dead_code)] u64);
/// What `monitor` watches. Nobody writes it: an interrupt ends each rest.
static WATCHED: Line = Line(0);

/// Rest in C6 until an interrupt, while that is being measured. False: rest as usual.
pub(super) fn deep() -> bool {
    if !DEEP.load(Ordering::Relaxed) {
        return false;
    }
    // SAFETY: `why_not` has found both instructions. As with `sti; hlt`, no interrupt comes between the last two.
    unsafe {
        core::arch::asm!("monitor", in("rax") &WATCHED, in("ecx") 0, in("edx") 0, options(nostack, preserves_flags));
        core::arch::asm!("sti; mwait", in("eax") C6, in("ecx") 0, options(nostack));
    }
    true
}

/// Why this computer does not rest in C6 here.
fn why_not() -> Option<&'static str> {
    let mut vendor = [0; 12];
    let (vendor, family, model, _) = super::cpu_signature(&mut vendor);
    if is_virtual() {
        Some("a virtual machine")
    } else if vendor != "GenuineIntel" || !super::clock_speed::takes_ratio(family, model) {
        Some("not tried on this processor")
    } else if cpuid(1, 0)[2] & 1 << 3 == 0 || cpuid(5, 0)[2] & 1 == 0 || cpuid(5, 0)[3] >> 12 & 0xf == 0 {
        Some("the processor does not offer it")
    } else if cpuid(6, 0)[0] & 1 << 2 == 0 || !has_invariant_tsc() {
        Some("its timers stop")
    } else {
        None
    }
}

fn read(msr: u32) -> Option<u64> {
    crate::sync::without_interrupts(|| try_rdmsr(msr))
}

/// The package's energy counter and its steps in a joule, as a power of two.
fn meter() -> Option<(u32, u32)> {
    let mut vendor = [0; 12];
    let (unit, counter) = match super::cpu_signature(&mut vendor).0 {
        _ if is_virtual() => return None,
        "GenuineIntel" => (INTEL_UNIT, INTEL_PACKAGE),
        "AuthenticAMD" if cpuid(0x8000_0000, 0)[0] >= 0x8000_0007 && cpuid(0x8000_0007, 0)[3] & 1 << 14 != 0 => (AMD_UNIT, AMD_PACKAGE),
        _ => return None,
    };
    read(counter)?;
    Some((counter, (read(unit)? >> 8 & 0x1f) as u32))
}

/// Milliwatts from two readings of the counter, which has 32 bits and goes round.
fn milliwatts(before: u64, after: u64, steps: u32, ms: u64) -> u64 {
    let used = u64::from((after as u32).wrapping_sub(before as u32));
    (u128::from(used) * 1_000_000 / (1 << steps) / u128::from(ms.max(1))) as u64
}

fn measure(name: &str, (counter, steps): (u32, u32)) -> Option<u64> {
    crate::time::sleep_ms(SETTLE_MS);
    let rest = || PACKAGE_REST.map(|(_, msr)| read(msr));
    let (began, tsc, rest_before, before) = (super::monotonic_ns(), super::cpu::rdtsc(), rest(), read(counter)?);
    crate::time::sleep_ms(MEASURE_MS);
    let (after, rest_after, tsc) = (read(counter)?, rest(), super::cpu::rdtsc().wrapping_sub(tsc));
    let used = milliwatts(before, after, steps, (super::monotonic_ns() - began) / 1_000_000);
    let mut text = alloc::string::String::new();
    for (i, (state, _)) in PACKAGE_REST.iter().enumerate() {
        if let (Some(before), Some(after)) = (rest_before[i], rest_after[i]) {
            let percent = u128::from(after.wrapping_sub(before)) * 100 / u128::from(tsc.max(1));
            text += &alloc::format!(" {state}={percent}%");
        }
    }
    crate::test::line(format_args!("rest {name} milliwatts={used}{text}"));
    Some(used)
}

/// Measure, and say what it gave. `hlt` both first and last, which shows how much the computer changes by itself.
pub fn report() {
    let Some(meter) = meter() else {
        crate::test::line(format_args!("rest: no energy counter here"));
        return;
    };
    crate::println!("Power at rest: measuring for up to 25 seconds, please do not touch the computer...");
    let first = measure("hlt", meter);
    let deep = match why_not() {
        Some(why) => {
            crate::test::line(format_args!("rest: C6 not measured ({why})"));
            None
        }
        None => {
            crate::test::line(format_args!("rest: states={:#010x} limit={:x?}", cpuid(5, 0)[3], read(0xe2)));
            DEEP.store(true, Ordering::Relaxed);
            let deep = measure("c6", meter);
            DEEP.store(false, Ordering::Relaxed);
            deep
        }
    };
    let last = measure("hlt-again", meter);
    // What a faster processor would use meanwhile (#1384).
    if let Some(before) = super::clock_speed::preference() {
        for (name, what) in [("hlt-prefer-0x40", 0x40), ("hlt-prefer-0", 0)] {
            if super::clock_speed::prefer(what) {
                measure(name, meter);
            }
        }
        super::clock_speed::prefer(before);
    }
    let watts = |milliwatts: Option<u64>| milliwatts.map_or(alloc::string::String::from("not measured"), |mw| alloc::format!("{}.{:02} W", mw / 1000, mw % 1000 / 10));
    crate::println!("Power at rest: {} and {} as today, {} in deeper sleep", watts(first), watts(last), watts(deep));
}

pub fn test() -> bool {
    // 61 µJ steps: 1 J in a second is a watt, also when the counter goes round.
    milliwatts(0, 1 << 14, 14, 1_000) == 1_000
        && milliwatts(0xffff_f000, 0x3000, 14, 1_000) == 1_000
        && milliwatts(7, 7, 14, 0) == 0
        // A virtual machine has no meter, and is not put to sleep.
        && (!is_virtual() || meter().is_none() && why_not().is_some())
}
