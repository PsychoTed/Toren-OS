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

    #[cfg(feature = "selftest")]
    let force_pit_retry = *TEST_SOURCE.lock() == Some("pit-retry");
    #[cfg(not(feature = "selftest"))]
    let force_pit_retry = false;

    let allowed = |name| {
        #[cfg(feature = "selftest")]
        if let Some(source) = *TEST_SOURCE.lock() {
            return source == name || (force_pit_retry && name == PIT);
        }
        let _ = name;
        true
    };
    #[cfg(feature = "selftest")]
    let delay_fixture = *TEST_SOURCE.lock() == Some("cpuid-delayed");
    #[cfg(not(feature = "selftest"))]
    let delay_fixture = false;
    #[cfg(feature = "selftest")]
    let fixture = match *TEST_SOURCE.lock() {
        Some("cpuid-fixture" | "cpuid-delayed") => Some(false),
        Some("cpuid-mismatch") => Some(true),
        _ => None,
    };
    #[cfg(not(feature = "selftest"))]
    let fixture: Option<bool> = None;

    let acpi_reference = || {
        if (allowed(PM) || fixture.is_some()) && let Some(timer) = info.pm_timer
            && let Some(sample) = pm_sample(timer, PM)
        {
            return Some(sample);
        }
        if (allowed(HPET) || fixture.is_some()) && let Some(base) = info.hpet {
            return hpet_sample(base, HPET);
        }
        None
    };
    let pit_reference = || {
        if allowed(PIT) {
            return pit_sample(PIT, force_pit_retry);
        }
        None
    };
    let cpuid_hz = || {
        if let Some(disagree) = fixture {
            // TCG lacks these leaves. Exercise the same selection and
            // cross-check with a valid ratio or an intentionally wrong one.
            let reference = acpi_reference()?;
            let numerator = if disagree { 110 } else { 100 };
            let hz = cpuid_frequency(1, numerator, u32::try_from(reference.tsc_hz / 100).ok()?, 0)?;
            return Some((hz, false));
        }
        intel_tsc_hz()
    };
    let cpuid_sample = |hz| {
        let mut index = 0;
        repeat(CPUID, AGREEMENT_PERCENT, || {
            // In the delayed fixture, model uneven VCPU scheduling gaps
            // after LAPIC starts but before the first reference snapshot.
            let mut gap = if delay_fixture { index * (hz / 1000) } else { 0 };
            index += 1;
            measure_counter(|| {
                if gap != 0 {
                    let start = rdtsc();
                    while rdtsc().wrapping_sub(start) < gap {
                        core::hint::spin_loop();
                    }
                    gap = 0;
                }
                rdtsc()
            }, u64::MAX, hz)
        })
    };
    if (allowed(CPUID) || fixture.is_some()) && let Some((hz, nominal)) = cpuid_hz()
        && let Some(mut sample) = cpuid_sample(hz)
    {
        sample.tsc_hz = hz;
        // An independent ACPI reference can expose bad CPUID data even when
        // the crystal rate was supplied directly. A nominal leaf 0x16 value
        // always needs confirmation, using PIT if neither ACPI timer works.
        let reference = acpi_reference().or_else(|| if nominal { pit_reference() } else { None });
        return match reference {
            Some(reference) if !cpuid_agrees(sample, reference) => {
                #[cfg(feature = "selftest")]
                crate::test::line(format_args!("timer_cpuid_rejected"));
                Some(reference)
            }
            Some(_) => Some(sample),
            None if !nominal => Some(sample),
            None => None,
        };
    }
    acpi_reference().or_else(pit_reference)
}

fn cpuid_agrees(candidate: Calibration, reference: Calibration) -> bool {
    candidate.tsc_hz.abs_diff(reference.tsc_hz) <= reference.tsc_hz / 50
        && candidate.lapic_hz.abs_diff(reference.lapic_hz) <= reference.lapic_hz / 50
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

const AGREEMENT_PERCENT: u64 = 1;
// PIT is a one-shot reference. Delayed polling can only measure an
// interval longer than the programmed one, so allow more timing jitter.
const PIT_AGREEMENT_PERCENT: u64 = 5;
const QUORUM: usize = 4;

fn within_percent(min: u64, max: u64, percent: u64) -> bool {
    max - min <= min * percent / 100
}

fn repeat(
    source: &'static str,
    tolerance: u64,
    mut sample: impl FnMut() -> Option<(u64, u64)>,
) -> Option<Calibration> {
    let samples = core::array::from_fn(|_| sample());
    let (tsc_hz, lapic_hz) = consensus(samples, tolerance)?;
    Some(Calibration { source, tsc_hz, lapic_hz })
}

/// Find the largest set with a bounded spread on both clocks. An agreement
/// based only on distance from a central sample could admit twice the
/// intended spread. Seven observations keep the subset search small.
fn consensus(
    samples: [Option<(u64, u64)>; SAMPLE_ATTEMPTS],
    tolerance: u64,
) -> Option<(u64, u64)> {
    let mut best = None;
    let mut best_count = QUORUM - 1;
    for mask in 1u32..(1 << SAMPLE_ATTEMPTS) {
        let count = mask.count_ones() as usize;
        if count <= best_count {
            continue;
        }
        let mut tsc = [0; SAMPLE_ATTEMPTS];
        let mut lapic = [0; SAMPLE_ATTEMPTS];
        let mut valid = 0;
        for (index, sample) in samples.iter().enumerate() {
            if mask & (1 << index) != 0 && let Some((t, l)) = sample {
                tsc[valid] = *t;
                lapic[valid] = *l;
                valid += 1;
            }
        }
        if valid != count {
            continue;
        }
        let (tsc, lapic) = (&mut tsc[..count], &mut lapic[..count]);
        tsc.sort_unstable();
        lapic.sort_unstable();
        if within_percent(tsc[0], tsc[count - 1], tolerance)
            && within_percent(lapic[0], lapic[count - 1], tolerance)
        {
            let median = |values: &[u64]| u64::midpoint(values[(count - 1) / 2], values[count / 2]);
            best = Some((median(tsc), median(lapic)));
            best_count = count;
        }
    }
    best
}

fn measure_pit() -> Option<(u64, u64)> {
    lapic_write(LAPIC_TIMER_DIV, 0x3); // Divide by 16.
    let start = rdtsc();
    lapic_write(LAPIC_TIMER_INIT, u32::MAX);
    let reference = wait_pit();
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

#[derive(Clone, Copy)]
struct Snapshot {
    reference: u64,
    span: u64,
    tsc: u64,
    lapic: u32,
}

fn snapshot(read: &mut impl FnMut() -> u64, mask: u64) -> Snapshot {
    let before = read();
    // Keep the TSC read inside the reference bracket even on CPUs that
    // would otherwise execute RDTSC ahead of the surrounding loads.
    let (lo, hi): (u32, u32);
    unsafe {
        core::arch::asm!("lfence", "rdtsc", "lfence",
            out("eax") lo, out("edx") hi, options(nostack, preserves_flags));
    }
    let tsc = (u64::from(hi) << 32) | u64::from(lo);
    let lapic = lapic_read(LAPIC_TIMER_CURRENT);
    let span = read().wrapping_sub(before) & mask;
    Snapshot { reference: before.wrapping_add(span / 2) & mask, span, tsc, lapic }
}

fn measure_counter(mut read: impl FnMut() -> u64, mask: u64, hz: u64) -> Option<(u64, u64)> {
    lapic_write(LAPIC_TIMER_DIV, 0x3);
    lapic_write(LAPIC_TIMER_INIT, u32::MAX);
    let start = snapshot(&mut read, mask);
    let target = hz.div_ceil(SAMPLE_HZ);
    let end = (0..PROBE_LIMIT).find_map(|_| {
        let elapsed = read().wrapping_sub(start.reference) & mask;
        if elapsed >= target {
            return Some(snapshot(&mut read, mask));
        }
        core::hint::spin_loop();
        None
    });
    lapic_write(LAPIC_TIMER_INIT, 0);
    counter_rates(start, end?, mask, hz)
}

fn counter_rates(start: Snapshot, end: Snapshot, mask: u64, hz: u64) -> Option<(u64, u64)> {
    let ticks = end.reference.wrapping_sub(start.reference) & mask;
    let maximum = (hz / MAX_SAMPLE_HZ).min(mask / 4);
    // Each bracket may span at most 0.2% of the measured interval.
    // A descheduled VCPU between snapshot reads must not turn a single
    // sample into a plausible-looking but inaccurate frequency.
    if ticks == 0 || ticks > maximum || end.lapic == 0
        || start.span > ticks / 500 || end.span > ticks / 500
    {
        return None;
    }
    let tsc = end.tsc.checked_sub(start.tsc)?.checked_mul(hz)? / ticks;
    let lapic = u64::from(start.lapic.checked_sub(end.lapic)?).checked_mul(hz)? / ticks;
    (plausible_tsc(tsc) && (10_000..=1_000_000_000).contains(&lapic)).then_some((tsc, lapic))
}

fn pm_sample(timer: PmTimer, source: &'static str) -> Option<Calibration> {
    let mask = (1u64 << timer.bits) - 1;
    match timer.register {
        TimerRegister::Port(port) => repeat(source, AGREEMENT_PERCENT, || {
            // SAFETY: The FADT supplies a validated dword I/O register.
            measure_counter(|| u64::from(unsafe { inl(port) }), mask, PM_HZ)
        }),
        TimerRegister::Mmio(base) => {
            let pointer = mm::map_phys(base, 4, MapFlags::MMIO).ok()?.cast::<u32>();
            // SAFETY: The parser checks alignment and the mapping covers the register.
            repeat(source, AGREEMENT_PERCENT, || measure_counter(|| {
                u64::from(unsafe { pointer.read_volatile() })
            }, mask, PM_HZ))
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
    let result = repeat(source, AGREEMENT_PERCENT, || measure_counter(|| {
        u64::from(unsafe { counter.read_volatile() })
    }, u64::from(u32::MAX), hz));
    if old & 1 == 0 {
        unsafe { config.write_volatile(old) };
    }
    result
}

fn pit_sample(source: &'static str, force_retry: bool) -> Option<Calibration> {
    const WINDOWS: usize = 3;
    for window in 1..=WINDOWS {
        let samples = core::array::from_fn(|_| {
            if force_retry && window == 1 { None } else { measure_pit() }
        });
        if let Some((tsc_hz, lapic_hz)) = consensus(samples, PIT_AGREEMENT_PERCENT) {
            return Some(Calibration { source, tsc_hz, lapic_hz });
        }

        let valid = samples.iter().flatten().count();
        let reason = if valid < QUORUM { "too few valid samples" } else { "no 5% quorum" };
        let outcome = if window < WINDOWS { "retrying" } else { "giving up" };
        crate::println!("Timer: PIT window {window}/{WINDOWS} rejected ({reason}, {valid}/{SAMPLE_ATTEMPTS} valid); {outcome}");
    }
    None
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

#[cfg(feature = "selftest")]
fn test_counter_snapshots() -> bool {
    let mask = (1 << 24) - 1;
    let start = Snapshot { reference: mask - 4_999, span: 2, tsc: 20_000_000, lapic: 1_000_000 };
    let end = Snapshot { reference: 5_000, span: 2, tsc: 45_000_000, lapic: 375_000 };
    let slow = Snapshot { span: 21, ..end };
    counter_rates(start, end, mask, 1_000_000) == Some((2_500_000_000, 62_500_000))
        && counter_rates(start, slow, mask, 1_000_000).is_none()
}

#[cfg(feature = "selftest")]
pub fn test_timer_consensus() -> bool {
    let good = [
        Some((10_000, 20_000)), Some((10_030, 20_040)),
        Some((10_060, 20_080)), Some((10_090, 20_120)),
        Some((12_000, 20_000)), Some((10_000, 18_000)), None,
    ];
    let mut too_few = good;
    too_few[0] = None;
    let mut pit = good;
    pit[3] = Some((10_200, 20_400));
    let reference = Calibration { source: "acpi-pm", tsc_hz: 10_000, lapic_hz: 20_000 };
    let mut cpuid = reference;
    cpuid.tsc_hz = 10_200;
    let boundary_accepted = cpuid_agrees(cpuid, reference);
    cpuid.tsc_hz = 10_201;
    super::test_tsc_conversion()
        && test_counter_snapshots()
        && consensus(good, AGREEMENT_PERCENT) == Some((10_045, 20_060))
        && consensus(too_few, AGREEMENT_PERCENT).is_none()
        && consensus(pit, AGREEMENT_PERCENT).is_none()
        && consensus(pit, PIT_AGREEMENT_PERCENT) == Some((10_045, 20_060))
        && boundary_accepted && !cpuid_agrees(cpuid, reference)
}
