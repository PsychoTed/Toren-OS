//! Tid sedan start, räknad i timeravbrott (100 per sekund).

use core::sync::atomic::{AtomicU64, Ordering};

pub const HZ: u64 = 100;
static TICKS: AtomicU64 = AtomicU64::new(0);

/// Anropas från timeravbrottet.
pub fn tick() {
    TICKS.fetch_add(1, Ordering::Relaxed);
}

pub fn ticks() -> u64 {
    TICKS.load(Ordering::Relaxed)
}

pub fn uptime_ms() -> u64 {
    ticks() * 1000 / HZ
}

/// Vänta. Med schemaläggaren kör andra trådar under tiden, annars sover
/// CPU:n mellan avbrotten.
#[cfg(feature = "selftest")]
pub fn sleep_ms(ms: u64) {
    crate::sched::sleep_ms(ms)
}
