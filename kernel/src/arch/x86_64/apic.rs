//! Avbrottsstyrning: Local APIC (timer, EOI) och I/O APIC (externa avbrott).
//! Den gamla 8259-PIC:en flyttas undan och stängs av.

use super::cpu::rdmsr;
use super::irq::{VEC_COM1, VEC_KEYBOARD, VEC_MOUSE, VEC_SPURIOUS, VEC_TIMER};
use super::port::outb;

mod calibration;
use crate::acpi;
use crate::mm::{self, MapFlags};
use core::sync::atomic::{AtomicBool, AtomicU64, Ordering};

static LAPIC: AtomicU64 = AtomicU64::new(0);
/// Mapped I/O APICs: (virtual base, first GSI, pins). The lock keeps the index/data
/// register pair of one chip from being interleaved by two cores.
static IOAPICS: crate::sync::Mutex<[Option<(u64, u32, u32)>; acpi::MAX_IOAPICS]> =
    crate::sync::Mutex::new([None; acpi::MAX_IOAPICS]);
static TIMER_COUNT: AtomicU64 = AtomicU64::new(0);
/// Calibrated TSC frequency in Hz (0 before calibration).
static TSC_HZ: AtomicU64 = AtomicU64::new(0);
/// TSC när kalibreringen var klar: nollpunkten för `monotonic_ns`.
static TSC_ZERO: AtomicU64 = AtomicU64::new(0);
/// Största tid som lämnats ut, så att tiden aldrig går bakåt mellan kärnor.
static LAST_NS: AtomicU64 = AtomicU64::new(0);

static CALIBRATION: crate::sync::Mutex<Option<calibration::Calibration>> = crate::sync::Mutex::new(None);

pub fn timer_calibration() -> Option<(&'static str, u64, u64)> {
    CALIBRATION.lock().map(|c| (c.source, c.tsc_hz, c.lapic_hz))
}

#[cfg(feature = "selftest")]
pub use calibration::{set_test_source, test_cpuid_reference, test_timer_consensus};

/// Monoton tid i nanosekunder sedan kalibreringen (TSC). Aldrig mindre än
/// ett tidigare svar, på någon kärna. 0 innan TSC mätts.
#[inline(never)]
pub fn monotonic_ns() -> u64 {
    let hz = TSC_HZ.load(Ordering::Acquire);
    if hz == 0 {
        return 0;
    }
    let elapsed = super::cpu::rdtsc().saturating_sub(TSC_ZERO.load(Ordering::Relaxed));
    let ns = elapsed_tsc_ns(elapsed, hz);
    LAST_NS.fetch_max(ns, Ordering::AcqRel).max(ns)
}

/// The TSC's value at `monotonic_ns` 0 and its rate, for programs that compute the time themselves. They never change.
/// `None` where a program could get another time than the kernel: `monotonic_ns` never goes back even if the counters of
/// two cores differ, a program's own reading would.
pub fn user_counter() -> Option<[u64; 2]> {
    let hz = TSC_HZ.load(Ordering::Acquire);
    // A virtual machine's processor often does not promise the rate, but there the TSC is a clock that others keep.
    let steady = super::cpu::has_invariant_tsc() || super::cpu::is_virtual();
    (hz != 0 && steady && IN_STEP.load(Ordering::Acquire)).then(|| [TSC_ZERO.load(Ordering::Relaxed), hz])
}

/// No core has seen the TSC of another core ahead of its own.
static IN_STEP: AtomicBool = AtomicBool::new(true);
/// How far behind another core's a core's TSC was at most, for the log.
#[cfg(feature = "selftest")]
static BEHIND: AtomicU64 = AtomicU64::new(0);

/// How many ticks a core was behind another at most, while they started.
#[cfg(feature = "selftest")]
pub fn cores_behind() -> u64 {
    BEHIND.load(Ordering::Relaxed)
}

/// The highest TSC value that a core has read in `check_step`.
static HIGHEST: AtomicU64 = AtomicU64::new(0);

/// Compare this core's TSC with those of the cores that do the same now. What another core has read before is never higher
/// than what this one reads next, if both are in step.
pub fn check_step() {
    let seen = HIGHEST.load(Ordering::Acquire);
    let now = super::cpu::rdtsc_after_loads();
    if now < seen {
        IN_STEP.store(false, Ordering::Release);
        #[cfg(feature = "selftest")]
        BEHIND.fetch_max(seen - now, Ordering::Relaxed);
    }
    HIGHEST.fetch_max(now, Ordering::AcqRel);
}

fn elapsed_tsc_ns(ticks: u64, hz: u64) -> u64 {
    // Preserve fractional ticks per millisecond, including rates below 1 kHz.
    u64::try_from(u128::from(ticks) * 1_000_000_000 / u128::from(hz)).unwrap_or(u64::MAX)
}

#[cfg(feature = "selftest")]
pub(super) fn test_tsc_conversion() -> bool {
    [1, 999, 1000, 1001, 2_500_000_000].into_iter().all(|hz| {
        elapsed_tsc_ns(0, hz) == 0
            && elapsed_tsc_ns(hz - 1, hz) < 1_000_000_000
            && elapsed_tsc_ns(hz, hz) == 1_000_000_000
    }) && elapsed_tsc_ns(u64::MAX, 1) == u64::MAX
}

/// TSC-tick per millisekund, eller 0 om det inte mätts än. För tidsgränser
/// som måste fungera med avbrott avstängda (där timerns tick inte räknas).
pub fn tsc_per_ms() -> u64 {
    match TSC_HZ.load(Ordering::Acquire) {
        0 => 0,
        hz => (hz / 1000).max(1),
    }
}

const LAPIC_ID: u32 = 0x20;
const LAPIC_TPR: u32 = 0x80;
const LAPIC_EOI: u32 = 0xB0;
const LAPIC_SVR: u32 = 0xF0;
const LAPIC_LVT_TIMER: u32 = 0x320;
const LAPIC_TIMER_INIT: u32 = 0x380;
const LAPIC_TIMER_CURRENT: u32 = 0x390;
const LAPIC_TIMER_DIV: u32 = 0x3E0;
const LAPIC_ICR_LOW: u32 = 0x300;
const LAPIC_ICR_HIGH: u32 = 0x310;

fn lapic_read(off: u32) -> u32 {
    unsafe { core::ptr::read_volatile((LAPIC.load(Ordering::Relaxed) + off as u64) as *const u32) }
}

fn lapic_write(off: u32, v: u32) {
    unsafe { core::ptr::write_volatile((LAPIC.load(Ordering::Relaxed) + off as u64) as *mut u32, v) };
}

fn ioapic_write(base: u64, reg: u32, v: u32) {
    // SAFETY: `base` is an I/O APIC's register page, mapped uncached at boot for good.
    unsafe {
        core::ptr::write_volatile(base as *mut u32, reg);
        core::ptr::write_volatile((base + 0x10) as *mut u32, v);
    }
}

fn ioapic_read(base: u64, reg: u32) -> u32 {
    // SAFETY: as in `ioapic_write`.
    unsafe {
        core::ptr::write_volatile(base as *mut u32, reg);
        core::ptr::read_volatile((base + 0x10) as *const u32)
    }
}

/// Redirection entry bits (low word).
pub(super) const RTE_ACTIVE_LOW: u32 = 1 << 13;
pub(super) const RTE_LEVEL: u32 = 1 << 15;
pub(super) const RTE_MASKED: u32 = 1 << 16;
/// In the high word: the rest of it is the number of an entry of the IOMMU's.
const RTE_REMAPPED: u32 = 1 << 16;

/// Run `f` with the base and redirection register of `gsi`'s pin, under the lock.
fn with_pin<T>(gsi: u32, f: impl FnOnce(u64, u32) -> T) -> Option<T> {
    let chips = IOAPICS.lock();
    let (base, first, _) = chips.iter().flatten().copied()
        .find(|&(_, first, pins)| gsi >= first && gsi - first < pins)?;
    Some(f(base, 0x10 + 2 * (gsi - first)))
}

/// Whether an I/O APIC has a pin for `gsi`.
pub(super) fn has_gsi(gsi: u32) -> bool {
    with_pin(gsi, |_, _| ()).is_some()
}

/// Program `gsi`'s redirection entry: `low` (vector and the `RTE_*` bits) to the core
/// with Local APIC ID `dest`. Masked first, so a half-written entry never fires. True if
/// the entry reads back as written.
pub(super) fn program_gsi(gsi: u32, low: u32, dest: u32) -> bool {
    let chip = IOAPICS.lock().iter().position(|chip| {
        chip.is_some_and(|(_, first, pins)| gsi >= first && gsi - first < pins)
    });
    let Some(chip) = chip else { return false };
    // With an IOMMU that checks interrupts the pin names an entry of the IOMMU's, not a CPU.
    let Some(high) = super::iommu::pin(chip, low as u8, low & RTE_LEVEL != 0, dest) else {
        mask_gsi(gsi, true);
        return false;
    };
    let kept = if high & RTE_REMAPPED != 0 { u32::MAX } else { 0xff << 24 };
    with_pin(gsi, |base, reg| {
        ioapic_write(base, reg, ioapic_read(base, reg) | RTE_MASKED);
        ioapic_write(base, reg + 1, high);
        ioapic_write(base, reg, low);
        ioapic_read(base, reg) & 0x1_afff == low & 0x1_afff && ioapic_read(base, reg + 1) & kept == high & kept
    }).unwrap_or(false)
}

/// Mask or unmask `gsi`'s pin. True if the mask bit reads back as asked.
pub(super) fn mask_gsi(gsi: u32, masked: bool) -> bool {
    with_pin(gsi, |base, reg| {
        let low = ioapic_read(base, reg);
        ioapic_write(base, reg, if masked { low | RTE_MASKED } else { low & !RTE_MASKED });
        (ioapic_read(base, reg) & RTE_MASKED != 0) == masked
    }).unwrap_or(false)
}

/// Where a newer I/O APIC takes the vector of an interrupt that has been handled.
const IOAPIC_EOI: u64 = 0x40;

/// Let a pin that goes by level fire again, before it is unmasked. Without an IOMMU of AMD's the
/// CPU's end of interrupt has done it.
pub(super) fn end_level(gsi: u32) {
    let chip = IOAPICS.lock().iter().position(|chip| chip.is_some_and(|(_, first, pins)| gsi >= first && gsi - first < pins));
    if !chip.is_some_and(super::iommu::ends_by_hand) {
        return;
    }
    with_pin(gsi, |base, reg| {
        // Version 0x20 and later have the register (82093AA and its successors).
        if ioapic_read(base, 1) & 0xff >= 0x20 {
            let vector = ioapic_read(base, reg) & 0xff;
            // SAFETY: as in `ioapic_write`: a register of the I/O APIC, under its lock.
            unsafe { core::ptr::write_volatile((base + IOAPIC_EOI) as *mut u32, vector) }
        }
    });
}

/// `gsi`'s redirection entry, low word (self-tests).
#[cfg(feature = "selftest")]
pub(super) fn read_gsi(gsi: u32) -> Option<u32> {
    with_pin(gsi, ioapic_read)
}

/// The highest GSI of any I/O APIC (self-tests).
#[cfg(feature = "selftest")]
pub(super) fn last_gsi() -> Option<u32> {
    IOAPICS.lock().iter().flatten().map(|&(_, first, pins)| first + pins - 1).max()
}

pub fn eoi() {
    lapic_write(LAPIC_EOI, 0);
}

/// Den här kärnans Local APIC-ID.
pub fn lapic_id() -> u32 {
    lapic_read(LAPIC_ID) >> 24
}

/// Skicka ett avbrott (IPI) till alla andra kärnor.
pub fn send_ipi_all_but_self(vector: u8) {
    // Vänta tills ett tidigare IPI levererats (bit 12, leveransstatus).
    while lapic_read(LAPIC_ICR_LOW) & (1 << 12) != 0 {
        core::hint::spin_loop();
    }
    lapic_write(LAPIC_ICR_HIGH, 0);
    // Kortform "alla utom mig" (bit 18–19), fast leverans, nivå aktiv (bit 14).
    lapic_write(LAPIC_ICR_LOW, (0b11 << 18) | (1 << 14) | vector as u32);
}

/// Send interrupt `vector` to the core with Local APIC ID `apic_id` (fixed
/// delivery, physical destination). Waits for an earlier IPI to be
/// delivered first, as `send_ipi_all_but_self` does.
pub fn send_ipi(apic_id: u32, vector: u8) {
    while lapic_read(LAPIC_ICR_LOW) & (1 << 12) != 0 {
        core::hint::spin_loop();
    }
    lapic_write(LAPIC_ICR_HIGH, apic_id << 24);
    lapic_write(LAPIC_ICR_LOW, (1 << 14) | vector as u32);
}

/// Skicka ett NMI till kärnan med Local APIC-ID `apic_id` (panik: stoppa
/// övriga kärnor). Ett NMI kommer fram även med avbrott avstängda. Väntar
/// en begränsad tid på att ett tidigare IPI levererats, och tar inga lås.
pub fn send_nmi(apic_id: u32) {
    for _ in 0..1_000_000 {
        if lapic_read(LAPIC_ICR_LOW) & (1 << 12) == 0 {
            break;
        }
        core::hint::spin_loop();
    }
    lapic_write(LAPIC_ICR_HIGH, apic_id << 24);
    // Leveransläge NMI (0b100, bit 8–10), nivå aktiv, fysisk destination.
    lapic_write(LAPIC_ICR_LOW, (0b100 << 8) | (1 << 14));
}

/// Slå på den här kärnans Local APIC och timer (AP). Samma timerinställning
/// som BSP, som redan kalibrerat den. Varje kärna ser sin egen Local APIC på
/// samma adress.
pub fn init_ap() {
    lapic_write(LAPIC_TPR, 0);
    lapic_write(LAPIC_SVR, 0x100 | VEC_SPURIOUS as u32);
    lapic_write(LAPIC_TIMER_DIV, 0x3);
    lapic_write(LAPIC_LVT_TIMER, VEC_TIMER as u32 | (1 << 17));
    lapic_write(LAPIC_TIMER_INIT, TIMER_COUNT.load(Ordering::Relaxed) as u32);
}

/// Timerns fördröjning: hur långt timern hunnit räkna sedan den löste ut,
/// när hanteraren väl körs (summa, största, antal). Bara information: under
/// QEMU utan KVM är siffrorna brusiga och används inte som gräns.
static LAT_SUM: AtomicU64 = AtomicU64::new(0);
static LAT_MAX: AtomicU64 = AtomicU64::new(0);
static LAT_N: AtomicU64 = AtomicU64::new(0);

/// Anropas först i timerhanteraren.
pub fn sample_timer_latency() {
    let period = TIMER_COUNT.load(Ordering::Relaxed);
    let current = lapic_read(LAPIC_TIMER_CURRENT) as u64;
    if period == 0 || current > period {
        return;
    }
    let ticks = period - current;
    LAT_SUM.fetch_add(ticks, Ordering::Relaxed);
    LAT_MAX.fetch_max(ticks, Ordering::Relaxed);
    LAT_N.fetch_add(1, Ordering::Relaxed);
}

/// (medel, största) fördröjning i mikrosekunder, och antal mätningar.
pub fn timer_latency_us() -> (u64, u64, u64) {
    let per_10ms = TIMER_COUNT.load(Ordering::Relaxed).max(1);
    let n = LAT_N.load(Ordering::Relaxed);
    let us = |t: u64| t * 10_000 / per_10ms;
    (us(LAT_SUM.load(Ordering::Relaxed) / n.max(1)), us(LAT_MAX.load(Ordering::Relaxed)), n)
}

fn disable_pic() {
    unsafe {
        // Flytta PIC:ens vektorer till 0x20-0x2F (så falska avbrott inte ser ut
        // som CPU-undantag) och maskera alla linjer.
        outb(0x20, 0x11);
        outb(0xA0, 0x11);
        outb(0x21, 0x20);
        outb(0xA1, 0x28);
        outb(0x21, 4);
        outb(0xA1, 2);
        outb(0x21, 1);
        outb(0xA1, 1);
        outb(0x21, 0xFF);
        outb(0xA1, 0xFF);
    }
}

fn route(info: &acpi::Info, irq: u8, vector: u8, dest: u32) -> bool {
    let (gsi, flags) = info.gsi_for_irq(irq);
    let mut low = vector as u32;
    if flags & 0b11 == 0b11 {
        low |= RTE_ACTIVE_LOW;
    }
    if (flags >> 2) & 0b11 == 0b11 {
        low |= RTE_LEVEL;
    }
    program_gsi(gsi, low, dest)
}

pub fn init(info: &acpi::Info, trace: bool) {
    disable_pic();

    let phys = rdmsr(0x1B) & 0x000f_ffff_ffff_f000;
    // Utan LAPIC finns ingen timer och inga avbrott: stoppa med tydligt besked.
    let lapic = mm::map_phys(phys, 4096, MapFlags::MMIO).expect("LAPIC cannot be mapped uncached");
    LAPIC.store(lapic as u64, Ordering::Relaxed);
    lapic_write(LAPIC_TPR, 0);
    lapic_write(LAPIC_SVR, 0x100 | VEC_SPURIOUS as u32);

    // Timer: periodisk, 100 Hz.
    let result = calibration::calibrate(info).unwrap_or_else(|| {
        crate::panic::bug_with(crate::panic::Bug::TimerCalibrationFailed, format_args!("no reliable CPU, ACPI or PIT clock source"))
    });
    let per_10ms = u32::try_from(result.lapic_hz / 100).expect("validated LAPIC frequency");
    TSC_ZERO.store(super::cpu::rdtsc(), Ordering::Relaxed);
    TSC_HZ.store(result.tsc_hz, Ordering::Release);
    *CALIBRATION.lock() = Some(result);
    crate::println!("Timer: {} TSC={} Hz LAPIC/16={} Hz", result.source, result.tsc_hz, result.lapic_hz);
    if trace { crate::println!("Boot: LAPIC timer programming begin"); }
    TIMER_COUNT.store(per_10ms as u64, Ordering::Relaxed);
    lapic_write(LAPIC_TIMER_DIV, 0x3);
    lapic_write(LAPIC_LVT_TIMER, VEC_TIMER as u32 | (1 << 17));
    lapic_write(LAPIC_TIMER_INIT, per_10ms);

    if trace { crate::println!("Boot: LAPIC timer programming done"); }
    // Externa avbrott via I/O APIC till den här processorn.
    if info.ioapic_count != 0 {
        for (slot, &(phys, first)) in IOAPICS.lock().iter_mut().zip(&info.ioapics[..info.ioapic_count]) {
            if trace { crate::println!("Boot: I/O APIC mapping begin addr={:#x}", phys); }
            let base = mm::map_phys(phys, 4096, MapFlags::MMIO).expect("I/O APIC cannot be mapped uncached") as u64;
            // IOAPICVER bits 16-23: the last redirection entry.
            let pins = (ioapic_read(base, 1) >> 16 & 0xff) + 1;
            *slot = Some((base, first, pins));
        }
        let me = lapic_read(LAPIC_ID) >> 24;
        if trace { crate::println!("Boot: I/O APIC serial route begin"); }
        route(info, 4, VEC_COM1, me);
        if trace { crate::println!("Boot: I/O APIC serial route done"); }
    }
}

/// Program the pins that are in use again, after `change` in how interrupts reach the CPUs.
pub(super) fn reroute(change: impl FnOnce()) {
    let info = acpi::info();
    let lines = [(4, VEC_COM1), (1, VEC_KEYBOARD), (12, VEC_MOUSE)].map(|(irq, vector)| {
        let gsi = info.gsi_for_irq(irq).0;
        let used = with_pin(gsi, ioapic_read).is_some_and(|low| low & RTE_MASKED == 0);
        if used {
            mask_gsi(gsi, true);
        }
        (irq, vector, used)
    });
    change();
    for (irq, vector, used) in lines {
        if used && !route(&info, irq, vector, lapic_id()) {
            crate::println!("I/O APIC: interrupt line {irq} is lost");
        }
    }
    // A line that rose meanwhile does not rise again until its device has been read.
    crate::sync::without_interrupts(|| {
        super::serial::irq();
        super::keyboard::irq();
    });
}

pub fn route_ps2(info: &acpi::Info) {
    if info.ioapic_count != 0 {
        let me = lapic_read(LAPIC_ID) >> 24;
        route(info, 1, VEC_KEYBOARD, me);
        route(info, 12, VEC_MOUSE, me);
        // A byte that came before the route holds its line up: read it, or the line never rises again.
        super::keyboard::irq();
    }
}
