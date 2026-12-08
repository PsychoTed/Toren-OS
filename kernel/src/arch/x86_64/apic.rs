//! Avbrottsstyrning: Local APIC (timer, EOI) och I/O APIC (externa avbrott).
//! Den gamla 8259-PIC:en flyttas undan och stängs av.

use super::cpu::rdmsr;
use super::irq::{VEC_COM1, VEC_KEYBOARD, VEC_SPURIOUS, VEC_TIMER};
use super::port::{inb, outb};
use crate::acpi;
use crate::mm::{self, MapFlags};
use core::sync::atomic::{AtomicU64, Ordering};

static LAPIC: AtomicU64 = AtomicU64::new(0);
static IOAPIC: AtomicU64 = AtomicU64::new(0);
static TIMER_COUNT: AtomicU64 = AtomicU64::new(0);

const LAPIC_ID: u32 = 0x20;
const LAPIC_TPR: u32 = 0x80;
const LAPIC_EOI: u32 = 0xB0;
const LAPIC_SVR: u32 = 0xF0;
const LAPIC_LVT_TIMER: u32 = 0x320;
const LAPIC_TIMER_INIT: u32 = 0x380;
const LAPIC_TIMER_CURRENT: u32 = 0x390;
const LAPIC_TIMER_DIV: u32 = 0x3E0;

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

/// Mät hur många APIC-timertick som går på 10 ms, med PIT:ens kanal 2 som facit.
fn calibrate() -> u32 {
    unsafe {
        let gate = inb(0x61) & 0xFC;
        outb(0x61, gate); // grind av, högtalare av
        outb(0x43, 0xB0); // kanal 2, läge 0
        let count: u16 = 11932; // 1 193 182 Hz / 100
        outb(0x42, count as u8);
        outb(0x42, (count >> 8) as u8);
        lapic_write(LAPIC_TIMER_DIV, 0x3); // dela med 16
        lapic_write(LAPIC_TIMER_INIT, u32::MAX);
        outb(0x61, gate | 1); // starta
        while inb(0x61) & 0x20 == 0 {
            core::hint::spin_loop();
        }
    }
    let elapsed = u32::MAX - lapic_read(LAPIC_TIMER_CURRENT);
    lapic_write(LAPIC_TIMER_INIT, 0);
    elapsed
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
    LAPIC.store(mm::map_phys(phys, 4096, MapFlags::MMIO) as u64, Ordering::Relaxed);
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
        IOAPIC.store(mm::map_phys(info.ioapic_addr, 4096, MapFlags::MMIO) as u64, Ordering::Relaxed);
        let me = lapic_read(LAPIC_ID) >> 24;
        route(info, 1, VEC_KEYBOARD, me);
        route(info, 4, VEC_COM1, me);
    }
}
