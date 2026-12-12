//! Avbrottsstyrning: Local APIC (timer, EOI) och I/O APIC (externa avbrott).
//! Den gamla 8259-PIC:en flyttas undan och stängs av.

use super::cpu::rdmsr;
use super::irq::{VEC_COM1, VEC_KEYBOARD, VEC_MOUSE, VEC_SPURIOUS, VEC_TIMER};
use super::port::{inb, outb};
use crate::acpi;
use crate::mm::{self, MapFlags};
use core::sync::atomic::{AtomicU64, Ordering};

static LAPIC: AtomicU64 = AtomicU64::new(0);
static IOAPIC: AtomicU64 = AtomicU64::new(0);
static TIMER_COUNT: AtomicU64 = AtomicU64::new(0);
/// TSC-tick per millisekund, mätt mot PIT vid start (0 = inte mätt).
static TSC_PER_MS: AtomicU64 = AtomicU64::new(0);
/// TSC när kalibreringen var klar: nollpunkten för `monotonic_ns`.
static TSC_ZERO: AtomicU64 = AtomicU64::new(0);
/// Största tid som lämnats ut, så att tiden aldrig går bakåt mellan kärnor.
static LAST_NS: AtomicU64 = AtomicU64::new(0);

/// Monoton tid i nanosekunder sedan kalibreringen (TSC). Aldrig mindre än
/// ett tidigare svar, på någon kärna. 0 innan TSC mätts.
pub fn monotonic_ns() -> u64 {
    let per_ms = TSC_PER_MS.load(Ordering::Relaxed);
    if per_ms == 0 {
        return 0;
    }
    let d = super::cpu::rdtsc().saturating_sub(TSC_ZERO.load(Ordering::Relaxed));
    let ns = (d as u128 * 1_000_000 / per_ms as u128).min(u64::MAX as u128) as u64;
    LAST_NS.fetch_max(ns, Ordering::AcqRel).max(ns)
}

/// TSC-tick per millisekund, eller 0 om det inte mätts än. För tidsgränser
/// som måste fungera med avbrott avstängda (där timerns tick inte räknas).
pub fn tsc_per_ms() -> u64 {
    TSC_PER_MS.load(Ordering::Relaxed)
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

fn ioapic_write(reg: u32, v: u32) {
    let base = IOAPIC.load(Ordering::Relaxed);
    unsafe {
        core::ptr::write_volatile(base as *mut u32, reg);
        core::ptr::write_volatile((base + 0x10) as *mut u32, v);
    }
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

/// Mät hur många APIC-timertick (och TSC-tick) som går på 10 ms, med PIT:ens
/// kanal 2 som facit.
///
/// **Felet får bara gå åt säkra hållet.** Båda räknarna startas *före* PIT:en,
/// så ett avbrott i mätningen (t.ex. att en virtuell kärna inte får köra på
/// värden) bara kan göra mätvärdet för stort: längre tidsgränser och en
/// långsammare timer, aldrig kortare. PIT:en startar när räknevärdets höga
/// byte skrivs: på riktig hårdvara därför att grinden redan är öppen, i QEMU
/// därför att grinden inte används alls i läge 0 (räkningen startar när
/// värdet laddas, `pit_load_count`). Tidigare lästes TSC först efter att
/// värdet laddats, och ett avbrott där gav för få TSC-tick per ms: i CI med
/// 20 virtuella kärnor blev 2 s tidsgräns för shootdown då en bråkdel av det.
///
/// Tre mätningar, den minsta gäller: avbrott kan bara lägga till tid.
fn calibrate() -> u32 {
    let mut best: Option<(u64, u32)> = None;
    for _ in 0..3 {
        let (tsc, lapic) = calibrate_once();
        if best.is_none_or(|(t, _)| tsc < t) {
            best = Some((tsc, lapic));
        }
    }
    let (tsc, lapic) = best.unwrap_or((0, 1));
    TSC_ZERO.store(super::cpu::rdtsc(), Ordering::Relaxed);
    TSC_PER_MS.store(tsc / 10, Ordering::Relaxed);
    lapic
}

/// En mätning: (TSC-tick, APIC-timertick) på 10 ms enligt PIT:en.
fn calibrate_once() -> (u64, u32) {
    // SAFETY: PIT kanal 2 och port 0x61 används bara här, vid start och med
    // avbrott avstängda.
    let tsc = unsafe {
        let gate = inb(0x61) & 0xFC;
        outb(0x61, gate | 1); // grind öppen, högtalare av
        outb(0x43, 0xB0); // kanal 2, läge 0 (utgången låg tills räkningen är klar)
        let count: u16 = 11932; // 1 193 182 Hz / 100
        outb(0x42, count as u8);
        lapic_write(LAPIC_TIMER_DIV, 0x3); // dela med 16
        lapic_write(LAPIC_TIMER_INIT, u32::MAX);
        let tsc0 = super::cpu::rdtsc();
        outb(0x42, (count >> 8) as u8); // startar PIT:en
        while inb(0x61) & 0x20 == 0 {
            core::hint::spin_loop();
        }
        let tsc = super::cpu::rdtsc() - tsc0;
        outb(0x61, gate);
        tsc
    };
    let elapsed = u32::MAX - lapic_read(LAPIC_TIMER_CURRENT);
    lapic_write(LAPIC_TIMER_INIT, 0);
    (tsc, elapsed)
}

fn route(info: &acpi::Info, irq: u8, vector: u8, dest: u32) {
    let (gsi, flags) = info.gsi_for_irq(irq);
    let mut low = vector as u32;
    if flags & 0b11 == 0b11 {
        low |= 1 << 13; // aktiv låg
    }
    if (flags >> 2) & 0b11 == 0b11 {
        low |= 1 << 15; // nivåstyrd
    }
    let reg = 0x10 + 2 * (gsi - info.ioapic_gsi_base);
    ioapic_write(reg + 1, dest << 24);
    ioapic_write(reg, low);
}

pub fn init(info: &acpi::Info) {
    disable_pic();

    let phys = rdmsr(0x1B) & 0x000f_ffff_ffff_f000;
    // Utan LAPIC finns ingen timer och inga avbrott: stoppa med tydligt besked.
    let lapic = mm::map_phys(phys, 4096, MapFlags::MMIO).expect("LAPIC cannot be mapped uncached");
    LAPIC.store(lapic as u64, Ordering::Relaxed);
    lapic_write(LAPIC_TPR, 0);
    lapic_write(LAPIC_SVR, 0x100 | VEC_SPURIOUS as u32);

    // Timer: periodisk, 100 Hz.
    let per_10ms = calibrate().max(1);
    TIMER_COUNT.store(per_10ms as u64, Ordering::Relaxed);
    lapic_write(LAPIC_TIMER_DIV, 0x3);
    lapic_write(LAPIC_LVT_TIMER, VEC_TIMER as u32 | (1 << 17));
    lapic_write(LAPIC_TIMER_INIT, per_10ms);

    // Externa avbrott via I/O APIC till den här processorn.
    if info.ioapic_addr != 0 {
        let ioapic = mm::map_phys(info.ioapic_addr, 4096, MapFlags::MMIO).expect("I/O APIC cannot be mapped uncached");
        IOAPIC.store(ioapic as u64, Ordering::Relaxed);
        let me = lapic_read(LAPIC_ID) >> 24;
        route(info, 1, VEC_KEYBOARD, me);
        route(info, 4, VEC_COM1, me);
        route(info, 12, VEC_MOUSE, me);
    }
}
