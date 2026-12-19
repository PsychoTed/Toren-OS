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

/// Days from 1970-01-01 to `year`-`month`-`day` in the proleptic Gregorian calendar
/// (H. Hinnant's `days_from_civil`). The RTC only gives years 2000–2099, so no negative days.
#[cfg_attr(not(target_arch = "x86_64"), allow(dead_code))]
pub fn days_from_civil(year: u16, month: u8, day: u8) -> u64 {
    let y = u64::from(year) - u64::from(month <= 2);
    let era = y / 400;
    let yoe = y - era * 400;
    let m = u64::from(month);
    let doy = (153 * (if m > 2 { m - 3 } else { m + 9 }) + 2) / 5 + u64::from(day) - 1;
    let doe = yoe * 365 + yoe / 4 - yoe / 100 + doy;
    era * 146_097 + doe - 719_468
}

/// Seconds since 1970-01-01 00:00 for an RTC reading, taken as UTC.
#[cfg_attr(not(target_arch = "x86_64"), allow(dead_code))]
pub fn unix_seconds(t: &crate::arch::DateTime) -> u64 {
    days_from_civil(t.year, t.month, t.day) * 86_400
        + u64::from(t.hour) * 3600
        + u64::from(t.minute) * 60
        + u64::from(t.second)
}

/// The RTC reading the wall clock counts from: (Unix ns, monotonic ns when it was read).
/// Read once; after that the monotonic clock carries it, at nanosecond resolution and
/// without another CMOS access per call.
#[cfg_attr(not(target_arch = "x86_64"), allow(dead_code))]
static WALL_BASE: crate::sync::Mutex<Option<(u64, u64)>> = crate::sync::Mutex::new(None);

/// Nanoseconds since 1970-01-01 00:00 UTC (DOS-214), or `None` while no valid RTC reading
/// exists yet (CMOS busy, or no RTC on this platform). The RTC is taken as UTC: a disk
/// shared with Windows, which keeps local time there, is off by the time-zone offset.
#[cfg_attr(not(target_arch = "x86_64"), allow(dead_code))]
pub fn unix_ns() -> Option<u64> {
    let mut base = WALL_BASE.lock();
    if base.is_none() {
        let t = crate::arch::rtc()?;
        *base = Some((
            unix_seconds(&t) * 1_000_000_000,
            crate::arch::monotonic_ns(),
        ));
    }
    let (wall, at) = (*base)?;
    Some(wall + crate::arch::monotonic_ns().saturating_sub(at))
}

/// Self-test: the date arithmetic at known points, and a live reading after 2024.
#[cfg(feature = "selftest")]
pub fn test_unix_time() -> bool {
    let at = |year, month, day, hour, minute, second| crate::arch::DateTime {
        year,
        month,
        day,
        hour,
        minute,
        second,
    };
    let mut ok = days_from_civil(2000, 1, 1) == 10_957
        && days_from_civil(2000, 3, 1) == 11_017
        && unix_seconds(&at(2026, 12, 18, 12, 34, 56)) == 1_797_597_296
        && unix_seconds(&at(2099, 12, 31, 23, 59, 59)) == 4_102_444_799;
    // QEMU's RTC follows the host clock; real machines should be past 2024 too.
    match unix_ns() {
        Some(ns) => {
            let later = unix_ns().unwrap_or(0);
            ok &= ns > 1_704_067_200 * 1_000_000_000 && later >= ns;
        }
        None => ok &= cfg!(not(target_arch = "x86_64")),
    }
    ok
}
