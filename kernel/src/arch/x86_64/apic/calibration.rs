//! Establish the TSC and divided LAPIC timer frequencies independently.
//! A working reference is mandatory because boot and shootdown deadlines
//! need the TSC before periodic interrupts can be relied on.

use super::{LAPIC_TIMER_CURRENT, LAPIC_TIMER_DIV, LAPIC_TIMER_INIT, lapic_read, lapic_write};
use crate::acpi::{Info, PmTimer, TimerRegister};
use crate::arch::x86_64::{cpu::{cpuid, rdtsc}, port::{inb, inl, outb}};
use crate::mm::{self, MapFlags};

const INTEL_VENDOR: [u32; 3] = [
    u32::from_le_bytes(*b"Genu"),
    u32::from_le_bytes(*b"ineI"),
    u32::from_le_bytes(*b"ntel"),
];
const PROBE_LIMIT: usize = 2_000_000;
const PIT_HZ: u64 = 1_193_182;
const PM_HZ: u64 = 3_579_545;
const SAMPLE_HZ: u64 = 100;
const PIT_SAMPLE_HZ: u64 = 20;
const MAX_SAMPLE_HZ: u64 = 4;
const SAMPLE_ATTEMPTS: usize = 7;
const HPET_CONFIG: usize = 0x10;
const HPET_COUNTER: usize = 0xf0;

#[derive(Clone, Copy)]
pub struct Calibration {
    pub source: &'static str,
    pub tsc_hz: u64,
    pub lapic_hz: u64,
}

pub fn calibrate(info: &Info) -> Option<Calibration> {
    const CPUID: &str = "cpuid";
    const PM: &str = "acpi-pm";
    const HPET: &str = "hpet";
    const PIT: &str = "pit";

    let allowed = |name| {
        #[cfg(feature = "selftest")]
        if let Some(source) = *TEST_SOURCE.lock() {
            return source == name;
        }
        let _ = name;
        true
    };
    let hardware = || {
        if allowed(PM) && let Some(timer) = info.pm_timer
            && let Some(sample) = pm_sample(timer, PM)
        {
            return Some(sample);
        }
        if allowed(HPET) && let Some(base) = info.hpet
            && let Some(sample) = hpet_sample(base, HPET)
        {
            return Some(sample);
        }
        if allowed(PIT) {
            return repeat(PIT, || measure(wait_pit));
        }
        None
    };
    let cpuid_hz = || {
        #[cfg(feature = "selftest")]
        if *TEST_SOURCE.lock() == Some("cpuid-fixture") {
            // QEMU TCG does not implement architectural leaves 0x15/0x16.
            // Convert an independently measured TSC rate through the same
            // ratio parser to exercise selection and LAPIC measurement.
            let reference = info.pm_timer.and_then(|timer| pm_sample(timer, PM))
                .or_else(|| repeat(PIT, || measure(wait_pit)))?;
            let hz = cpuid_frequency(1, 100, u32::try_from(reference.tsc_hz / 100).ok()?, 0)?;
            return Some((hz, false));
        }
        intel_tsc_hz()
    };
    #[cfg(feature = "selftest")]
    let cpuid_allowed = allowed(CPUID) || allowed("cpuid-fixture");
    #[cfg(not(feature = "selftest"))]
    let cpuid_allowed = allowed(CPUID);
    if cpuid_allowed && let Some((hz, nominal)) = cpuid_hz()
        && let Some(mut sample) = repeat(CPUID, || measure(|| wait_counter(rdtsc, u64::MAX, hz)))
    {
        sample.tsc_hz = hz;
        if !nominal {
            return Some(sample);
        }
        // Leaf 0x16 describes nominal core frequency, which can differ
        // from the invariant TSC. Accept it only with independent evidence.
        let reference = hardware()?;
        let agrees = sample.tsc_hz.abs_diff(reference.tsc_hz) <= reference.tsc_hz / 50
            && sample.lapic_hz.abs_diff(reference.lapic_hz) <= reference.lapic_hz / 8;
        return Some(if agrees { sample } else { reference });
    }
    hardware()
}

#[cfg(feature = "selftest")]
static TEST_SOURCE: crate::sync::Mutex<Option<&'static str>> = crate::sync::Mutex::new(None);

#[cfg(feature = "selftest")]
pub fn set_test_source(source: &'static str) {
    *TEST_SOURCE.lock() = Some(source);
}

fn intel_tsc_hz() -> Option<(u64, bool)> {
    let [max, ebx, ecx, edx] = cpuid(0, 0);
    if [ebx, edx, ecx] != INTEL_VENDOR
        || max < 0x15 || cpuid(0x8000_0000, 0)[0] < 0x8000_0007
        || cpuid(0x8000_0007, 0)[3] & (1 << 8) == 0
    {
        return None;
    }
    let [denominator, numerator, crystal, _] = cpuid(0x15, 0);
    let base_mhz = if crystal == 0 && max >= 0x16 {
        cpuid(0x16, 0)[0] & 0xffff
    } else {
        0
    };
    Some((cpuid_frequency(denominator, numerator, crystal, base_mhz)?, crystal == 0))
}

fn cpuid_frequency(denominator: u32, numerator: u32, crystal: u32, base_mhz: u32) -> Option<u64> {
    let denominator = u64::from(denominator);
    let numerator = u64::from(numerator);
    if denominator == 0 || numerator == 0 {
        return None;
    }
    let crystal = if crystal == 0 {
        (u64::from(base_mhz) * 1_000_000).checked_mul(denominator)? / numerator
    } else {
        u64::from(crystal)
    };
    if !(1_000_000..=250_000_000).contains(&crystal) {
        return None;
    }
    let hz = crystal.checked_mul(numerator)? / denominator;
    plausible_tsc(hz).then_some(hz)
}

fn plausible_tsc(hz: u64) -> bool {
    (1_000_000..=20_000_000_000).contains(&hz)
}

fn repeat(source: &'static str, mut sample: impl FnMut() -> Option<(u64, u64)>) -> Option<Calibration> {
    let mut samples: [_; SAMPLE_ATTEMPTS] = core::array::from_fn(|_| sample());
    samples.sort_unstable_by_key(|s| s.map_or(u64::MAX, |(tsc, _)| tsc));
    let close = |x: u64, y: u64| x.abs_diff(y) <= x.min(y) / 8;
    for (index, a) in samples.iter().enumerate() {
        let Some(a) = a else { break };
        if samples[index + 1..].iter().flatten().any(|b| close(a.0, b.0) && close(a.1, b.1)) {
            return Some(Calibration { source, tsc_hz: a.0, lapic_hz: a.1 });
        }
    }
    None
}

fn measure(reference: impl FnOnce() -> Option<(u64, u64)>) -> Option<(u64, u64)> {
    lapic_write(LAPIC_TIMER_DIV, 0x3); // Divide by 16.
    let start = rdtsc();
    lapic_write(LAPIC_TIMER_INIT, u32::MAX);
    let reference = reference();
    let remaining = lapic_read(LAPIC_TIMER_CURRENT);
    let tsc_ticks = rdtsc().checked_sub(start);
    lapic_write(LAPIC_TIMER_INIT, 0);

    let (ticks, hz) = reference?;
    if remaining == 0 {
        return None; // The countdown ran down before we could sample it.
    }
    let tsc = tsc_ticks?.checked_mul(hz)? / ticks;
    let lapic = u64::from(u32::MAX - remaining).checked_mul(hz)? / ticks;
    (plausible_tsc(tsc) && (10_000..=1_000_000_000).contains(&lapic)).then_some((tsc, lapic))
}

fn wait_counter(read: impl Fn() -> u64, mask: u64, hz: u64) -> Option<(u64, u64)> {
    let start = read();
    let target = hz.div_ceil(SAMPLE_HZ);
    for _ in 0..PROBE_LIMIT {
        let ticks = read().wrapping_sub(start) & mask;
        if ticks >= target {
            // The reference reports the actual interval even if the VCPU
            // was descheduled. Reject values too long to trust, without
            // treating a late poll as though it happened at the target.
            let maximum = (hz / MAX_SAMPLE_HZ).min(mask / 4);
            return (ticks <= maximum).then_some((ticks, hz));
        }
        core::hint::spin_loop();
    }
    None
}

fn pm_sample(timer: PmTimer, source: &'static str) -> Option<Calibration> {
    let mask = (1u64 << timer.bits) - 1;
    match timer.register {
        TimerRegister::Port(port) => repeat(source, || {
            // SAFETY: The FADT supplies a validated dword I/O register.
            measure(|| wait_counter(|| u64::from(unsafe { inl(port) }), mask, PM_HZ))
        }),
        TimerRegister::Mmio(base) => {
            let pointer = mm::map_phys(base, 4, MapFlags::MMIO).ok()?.cast::<u32>();
            // SAFETY: The parser checks alignment and the mapping covers the register.
            repeat(source, || measure(|| wait_counter(|| {
                u64::from(unsafe { pointer.read_volatile() })
            }, mask, PM_HZ)))
        }
    }
}

fn hpet_sample(base: u64, source: &'static str) -> Option<Calibration> {
    let mmio = mm::map_phys(base, 0x100, MapFlags::MMIO).ok()?;
    // SAFETY: The parser checks alignment and the MMIO mapping covers these registers.
    let period = unsafe { mmio.add(4).cast::<u32>().read_volatile() };
    if !(1_000_000..=100_000_000).contains(&period) {
        return None;
    }
    let hz = 1_000_000_000_000_000 / u64::from(period);
    let config = unsafe { mmio.add(HPET_CONFIG).cast::<u32>() as *mut u32 };
    let counter = unsafe { mmio.add(HPET_COUNTER).cast::<u32>() };
    let old = unsafe { config.read_volatile() };
    if old & 1 == 0 {
        unsafe { config.write_volatile(old | 1) };
    }
    let result = repeat(source, || measure(|| wait_counter(|| {
        u64::from(unsafe { counter.read_volatile() })
    }, u64::from(u32::MAX), hz)));
    if old & 1 == 0 {
        unsafe { config.write_volatile(old) };
    }
    result
}

fn wait_pit() -> Option<(u64, u64)> {
    let count = PIT_HZ.div_ceil(PIT_SAMPLE_HZ) as u16;
    // SAFETY: Only the BSP uses channel 2 here, with interrupts disabled.
    unsafe {
        let old_gate = inb(0x61);
        outb(0x61, (old_gate & !2) | 1);
        outb(0x43, 0xb0);
        outb(0x42, count as u8);
        outb(0x42, (count >> 8) as u8);
        let mut saw_low = false;
        let mut finished = false;
        for _ in 0..PROBE_LIMIT {
            if inb(0x61) & 0x20 == 0 {
                saw_low = true;
            } else if saw_low {
                finished = true;
                break;
            }
            core::hint::spin_loop();
        }
        outb(0x61, old_gate);
        finished.then_some((u64::from(count), PIT_HZ))
    }
}

#[cfg(feature = "selftest")]
pub fn test_cpuid_reference() -> bool {
    cpuid_frequency(1, 100, 24_000_000, 0) == Some(2_400_000_000)
        && cpuid_frequency(1, 100, 0, 2400) == Some(2_400_000_000)
        && cpuid_frequency(0, 100, 24_000_000, 0).is_none()
        && cpuid_frequency(1, 0, 24_000_000, 0).is_none()
        && cpuid_frequency(1, 100, 0, 0).is_none()
        && cpuid_frequency(u32::MAX, 1, 0, u32::MAX).is_none()
}
