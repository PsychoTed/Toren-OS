//! How fast the processor runs. It starts at the speed that the firmware chose and keeps it until the operating system asks for
//! another one, and most ask for their highest: a processor that is not told otherwise stays slow for good.
//!
//! Only the speed is asked for, among those that the processor itself names. Voltages, limits of power and heat, and what the firmware
//! has turned off or locked are left alone, and so is a processor that is not known here. In a virtual machine the host decides.
//!
//! Registers: Intel SDM volume 3, "Power and Thermal Management" and volume 4; AMD APM volume 2, "Hardware Performance Monitoring and
//! Control".

use super::cpu::{cpuid, is_virtual, try_rdmsr, try_wrmsr_probe};
use super::{apic, smp::MAX_CPUS};
use core::sync::atomic::{AtomicU32, AtomicU64, Ordering};

const PLATFORM_INFO: u32 = 0xce;
const MPERF: u32 = 0xe7;
const APERF: u32 = 0xe8;
const PERF_CTL: u32 = 0x199;
const MISC_ENABLE: u32 = 0x1a0;
const TURBO_RATIO_LIMIT: u32 = 0x1ad;
const PM_ENABLE: u32 = 0x770;
const HWP_CAPABILITIES: u32 = 0x771;
const HWP_REQUEST: u32 = 0x774;
const AMD_PSTATE_CONTROL: u32 = 0xc001_0062;

/// CPUID 6: the processor chooses its speed, and can be told what it should prefer.
const HWP: u32 = 1 << 7 | 1 << 10;
/// In `PERF_CTL`: no turbo, whatever speed is asked for.
const NO_TURBO: u64 = 1 << 32;
/// Intel's processors count their speed in steps of this from Sandy Bridge on.
const STEP_MHZ: u32 = 100;

/// Whoever may be asked for a speed, and how.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum Way {
    /// The processor chooses by itself within limits (HWP).
    Limits,
    /// By a multiple of 100 MHz. Whether turbo is allowed.
    Ratio { turbo: bool },
    /// By a number in a list, where 0 is the highest, with its boost.
    List,
    None(&'static str),
}

/// Intel's Core and Xeon processors that take a ratio in `PERF_CTL`: Sandy Bridge to Comet Lake. Older ones and the Atoms have a voltage
/// in the same register. Newer ones have HWP.
pub(super) fn takes_ratio(family: u32, model: u32) -> bool {
    family == 6
        && matches!(
            model,
            0x2a | 0x2d | 0x3a | 0x3e | 0x3c | 0x3f | 0x45 | 0x46 | 0x3d | 0x47 | 0x4f | 0x56 | 0x4e | 0x5e | 0x55 | 0x8e | 0x9e | 0xa5 | 0xa6
        )
}

fn way() -> Way {
    if is_virtual() {
        return Way::None("a virtual machine");
    }
    let mut vendor = [0; 12];
    let (vendor, family, model, _) = super::cpu_signature(&mut vendor);
    let power = if cpuid(0, 0)[0] >= 6 { cpuid(6, 0) } else { [0; 4] };
    match vendor {
        // Without the preference (bit 10) it is the first version, which some Broadwells have and nobody uses. It cannot be turned off again.
        "GenuineIntel" if power[0] & HWP == HWP => Way::Limits,
        "GenuineIntel" if cpuid(1, 0)[2] & 1 << 7 == 0 => Way::None("the processor has one speed"),
        "GenuineIntel" if !takes_ratio(family, model) => Way::None("an unknown processor"),
        "GenuineIntel" => Way::Ratio { turbo: power[0] & 1 << 1 != 0 },
        "AuthenticAMD" | "HygonGenuine" if cpuid(0x8000_0000, 0)[0] >= 0x8000_0007 && cpuid(0x8000_0007, 0)[3] & 1 << 7 != 0 => Way::List,
        _ => Way::None("an unknown processor"),
    }
}

/// The highest ratio that the processor allows: with turbo that of one busy core, and it goes down by itself when more are.
fn highest_ratio(platform: u64, limits: Option<u64>, turbo: bool) -> Option<u8> {
    let steady = (platform >> 8) as u8;
    let limit = limits.map_or(0, |limits| limits as u8);
    (steady != 0).then(|| if turbo { steady.max(limit) } else { steady })
}

/// `PERF_CTL` with `ratio` instead of what `before` asks for.
fn ask_ratio(before: u64, ratio: u8, turbo: bool) -> u64 {
    let rest = before & !0xff00;
    (if turbo { rest & !NO_TURBO } else { rest }) | u64::from(ratio) << 8
}

/// `HWP_REQUEST` for all that `capabilities` name, chosen by the processor. What it prefers, speed or saving, stays.
fn ask_limits(before: u64, capabilities: u64) -> Option<u64> {
    let (highest, lowest) = (capabilities & 0xff, capabilities >> 24 & 0xff);
    // The lowest, the highest, a wished one (0: none), and the time it looks back (0: its own choice).
    (highest > lowest).then_some(before & 0xff << 24 | highest << 8 | lowest)
}

/// Ask for the highest speed, on this CPU. The MHz asked for, if known, or why nothing was asked.
fn ask() -> Result<u32, &'static str> {
    const NOT_THERE: &str = "a register is missing";
    match way() {
        Way::None(why) => Err(why),
        Way::List => try_wrmsr_probe(AMD_PSTATE_CONTROL, 0).then_some(0).ok_or(NOT_THERE),
        Way::Ratio { turbo } => {
            if try_rdmsr(MISC_ENABLE).ok_or(NOT_THERE)? & 1 << 16 == 0 {
                return Err("the firmware has turned it off");
            }
            let platform = try_rdmsr(PLATFORM_INFO).ok_or(NOT_THERE)?;
            let ratio = highest_ratio(platform, try_rdmsr(TURBO_RATIO_LIMIT), turbo).ok_or("no speeds are named")?;
            let before = try_rdmsr(PERF_CTL).ok_or(NOT_THERE)?;
            try_wrmsr_probe(PERF_CTL, ask_ratio(before, ratio, turbo)).then_some(u32::from(ratio) * STEP_MHZ).ok_or(NOT_THERE)
        }
        Way::Limits => {
            if !try_wrmsr_probe(PM_ENABLE, 1) {
                return Err(NOT_THERE);
            }
            let capabilities = try_rdmsr(HWP_CAPABILITIES).ok_or(NOT_THERE)?;
            let before = try_rdmsr(HWP_REQUEST).ok_or(NOT_THERE)?;
            let wanted = ask_limits(before, capabilities).ok_or("no speeds are named")?;
            // These steps are not of 100 MHz on every processor.
            try_wrmsr_probe(HWP_REQUEST, wanted).then_some(0).ok_or(NOT_THERE)
        }
    }
}

/// What one CPU has measured. Only that CPU writes.
struct Measured {
    actual: AtomicU64,
    steady: AtomicU64,
    now: AtomicU32,
    at_start: AtomicU32,
    asked: AtomicU32,
}

static MEASURED: [Measured; MAX_CPUS] = [const {
    Measured {
        actual: AtomicU64::new(0),
        steady: AtomicU64::new(0),
        now: AtomicU32::new(0),
        at_start: AtomicU32::new(0),
        asked: AtomicU32::new(0),
    }
}; MAX_CPUS];

/// The MHz of CPU `cpu`, 0 where not known: in its last working time, before Toren asked for more, and what it asked for.
pub fn speeds(cpu: usize) -> [u32; 3] {
    MEASURED.get(cpu).map_or([0; 3], |m| [&m.now, &m.at_start, &m.asked].map(|speed| speed.load(Ordering::Relaxed)))
}

/// Both counters stand still while the CPU rests: one goes with its speed, the other always at that of the TSC.
fn counters() -> Option<[u64; 2]> {
    let there = !is_virtual() && cpuid(0, 0)[0] >= 6 && cpuid(6, 0)[2] & 1 != 0;
    there.then(|| Some([try_rdmsr(APERF)?, try_rdmsr(MPERF)?])).flatten()
}

fn mhz(actual: u64, steady: u64, tsc_per_ms: u64) -> u32 {
    let per_ms = u128::from(actual) * u128::from(tsc_per_ms) / u128::from(steady.max(1));
    u32::try_from(per_ms / 1000).unwrap_or(0)
}

/// Measure this CPU's speed for a millisecond, then ask for the highest. Once on each CPU while it starts, with interrupts off.
pub(super) fn start(cpu: usize) {
    let (Some(m), per_ms) = (MEASURED.get(cpu), apic::tsc_per_ms()) else { return };
    let before = counters();
    if before.is_some() {
        let until = super::cpu::rdtsc().saturating_add(per_ms);
        while super::cpu::rdtsc() < until {
            core::hint::spin_loop();
        }
    }
    let after = counters();
    if let (Some(before), Some(after)) = (before, after) {
        let [actual, steady] = [0, 1].map(|i| after[i].wrapping_sub(before[i]));
        m.at_start.store(mhz(actual, steady, per_ms), Ordering::Relaxed);
    }
    let asked = ask();
    m.asked.store(asked.unwrap_or(0), Ordering::Relaxed);
    if let Some([actual, steady]) = counters() {
        m.actual.store(actual, Ordering::Relaxed);
        // Not 0: from now on `tick` measures.
        m.steady.store(steady.max(1), Ordering::Relaxed);
    }
    if cpu == 0 {
        let at_start = m.at_start.load(Ordering::Relaxed);
        match asked {
            Ok(0) => crate::println!("Processor speed: {at_start} MHz from the firmware, the highest is asked for"),
            Ok(wanted) => crate::println!("Processor speed: {at_start} MHz from the firmware, {wanted} MHz is asked for"),
            Err(why) => crate::println!("Processor speed: as the firmware left it ({why})"),
        }
    }
}

/// At this CPU's timer interrupt: its speed since the last time, once it has worked for 20 ms.
pub(super) fn tick() {
    let Some(m) = MEASURED.get(crate::arch::cpu_index()) else { return };
    let before = m.steady.load(Ordering::Relaxed);
    if before == 0 {
        return;
    }
    // `start` has read both here.
    let [actual, steady] = [APERF, MPERF].map(super::cpu::rdmsr);
    let (worked, per_ms) = (steady.wrapping_sub(before), apic::tsc_per_ms());
    if worked < per_ms.saturating_mul(20) {
        return;
    }
    m.now.store(mhz(actual.wrapping_sub(m.actual.load(Ordering::Relaxed)), worked, per_ms), Ordering::Relaxed);
    m.actual.store(actual, Ordering::Relaxed);
    m.steady.store(steady.max(1), Ordering::Relaxed);
}

/// What this CPU is told to prefer when it chooses its speed by itself: 0 is speed and 255 saving.
#[cfg(feature = "selftest")]
pub fn preference() -> Option<u8> {
    (way() == Way::Limits).then(|| crate::sync::without_interrupts(|| try_rdmsr(HWP_REQUEST)).map(|request| (request >> 24) as u8)).flatten()
}

/// For the hardware test, to compare them: every CPU prefers `what` from now on. False if one of them does not.
#[cfg(feature = "selftest")]
pub fn prefer(what: u8) -> bool {
    static CHANGED: AtomicU32 = AtomicU32::new(0);
    if way() != Way::Limits {
        return false;
    }
    CHANGED.store(0, Ordering::Release);
    let cpus = super::smp::online_count();
    for cpu in 0..cpus {
        let change = move || {
            let changed = crate::sync::without_interrupts(|| {
                try_rdmsr(HWP_REQUEST).is_some_and(|request| try_wrmsr_probe(HWP_REQUEST, request & !(0xff << 24) | u64::from(what) << 24))
            });
            CHANGED.fetch_add(u32::from(changed), Ordering::AcqRel);
        };
        if crate::sched::spawn_on(cpu, "speed", change).is_err() {
            return false;
        }
    }
    let deadline = crate::arch::monotonic_ns() + 1_000_000_000;
    while CHANGED.load(Ordering::Acquire) as usize != cpus && crate::arch::monotonic_ns() < deadline {
        crate::sched::sleep_ms(1);
    }
    CHANGED.load(Ordering::Acquire) as usize == cpus
}

/// For the hardware test: how fast two programs answer each other with the firmware's preference and with two that want more speed (#1384).
#[cfg(feature = "selftest")]
pub fn compare() {
    let Some(before) = preference() else {
        crate::test::line(format_args!("speed_choice none"));
        return;
    };
    let limits = crate::sync::without_interrupts(|| (try_rdmsr(HWP_CAPABILITIES), try_rdmsr(HWP_REQUEST)));
    crate::test::line(format_args!("speed_choice limits={limits:x?}"));
    for what in [before, 0x40, 0, before] {
        let chosen = prefer(what);
        crate::sched::sleep_ms(100);
        let same = crate::usertest::ipc_roundtrip_us(0, 0);
        let mhz = speeds(0)[0];
        let cross = crate::usertest::ipc_roundtrip_us(0, 1);
        crate::test::line(format_args!("speed_choice prefer={what:#04x} chosen={chosen} ipc_us same={same:?} cross={cross:?} mhz={mhz}"));
    }
}

#[cfg(feature = "selftest")]
pub fn test() -> bool {
    /// Of the x2APIC, which Toren leaves off: reading it is a fault.
    const NOT_READABLE: u32 = 0x802;
    // A Core i5-4200U: 1.6 GHz, 2.6 with turbo.
    let (platform, limits) = (0x0008_0838_f301_1000, 0x1717_1717_1717_171a);
    let faults = crate::sync::without_interrupts(|| [try_rdmsr(NOT_READABLE).is_none(), !try_wrmsr_probe(NOT_READABLE, 0), try_rdmsr(0x10).is_none()]);
    crate::test::line(format_args!("clock_speed faults={faults:?}"));
    // QEMU without KVM ("TCGT") has no faults for registers that are missing.
    let emulated = is_virtual() && cpuid(0x4000_0000, 0)[1] == u32::from_le_bytes(*b"TCGT");
    (emulated || faults == [true, true, false])
        && highest_ratio(platform, Some(limits), true) == Some(26)
        && highest_ratio(platform, Some(limits), false) == Some(16)
        && highest_ratio(platform, None, true) == Some(16)
        && highest_ratio(0, Some(limits), true).is_none()
        && ask_ratio(NO_TURBO | 0x0812, 26, true) == 0x1a12
        && ask_ratio(NO_TURBO | 0x0800, 16, false) == NO_TURBO | 0x1000
        && ask_limits(0x80_12_34_56, 0x01_08_15_2a) == Some(0x80_00_2a_01)
        && ask_limits(0x8000_0000, 0).is_none()
        && takes_ratio(6, 0x45)
        && !takes_ratio(6, 0x37)
        && mhz(26_000, 16_000, 1_600_000) == 2600
        && mhz(1, 0, 0) == 0
}
