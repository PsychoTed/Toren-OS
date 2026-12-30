//! Time since boot. The monotonic clock (`arch::monotonic_ns`, the calibrated TSC on
//! x86_64, the generic timer on aarch64) is the only source: no CPU's timer interrupt
//! has to run for time to pass (DOS-222). Ticks are kept as a coarse unit for
//! loops in the kernel; a program's waits end on time (`alarm`, DOS-326).

use crate::arch::DateTime;
use alloc::string::String;

pub const HZ: u64 = 100;
/// Length of one tick.
pub const NS_PER_TICK: u64 = 1_000_000_000 / HZ;

/// Ticks since the monotonic clock started. This used to count the BSP's timer
/// interrupts, so an interrupts-off section on CPU 0 stopped time for every core and
/// lost the coalesced interrupts (DOS-222).
pub fn ticks() -> u64 {
    crate::arch::monotonic_ns() / NS_PER_TICK
}

/// The first tick at which at least `ns` nanoseconds have passed from now.
pub fn tick_after_ns(ns: u64) -> u64 {
    crate::arch::monotonic_ns().saturating_add(ns).div_ceil(NS_PER_TICK)
}

/// When tick `tick` begins, in `monotonic_ns`.
pub fn start_of_tick(tick: u64) -> u64 {
    tick.saturating_mul(NS_PER_TICK)
}

pub fn uptime_ms() -> u64 {
    crate::arch::monotonic_ns() / 1_000_000
}

/// Vänta. Med schemaläggaren kör andra trådar under tiden, annars sover
/// CPU:n mellan avbrotten.
#[cfg(feature = "selftest")]
pub fn sleep_ms(ms: u64) {
    crate::sched::sleep_ms(ms)
}

/// Days from 1970-01-01 to `year`-`month`-`day` in the proleptic Gregorian calendar
/// (H. Hinnant's `days_from_civil`). The RTC only gives years 2000–2099, so no negative days.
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
pub fn unix_seconds(t: &DateTime) -> u64 {
    days_from_civil(t.year, t.month, t.day) * 86_400
        + u64::from(t.hour) * 3600
        + u64::from(t.minute) * 60
        + u64::from(t.second)
}

/// The year, month and day that is `days` after 1970-01-01 (H. Hinnant's `civil_from_days`).
fn civil_from_days(days: u64) -> (u16, u8, u8) {
    let z = days + 719_468;
    let (era, doe) = (z / 146_097, z % 146_097);
    let yoe = (doe - doe / 1460 + doe / 36_524 - doe / 146_096) / 365;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let month = if mp < 10 { mp + 3 } else { mp - 9 };
    let year = yoe + era * 400 + u64::from(month <= 2);
    (year as u16, month as u8, (doy - (153 * mp + 2) / 5 + 1) as u8)
}

/// The date and time `seconds` after 1970-01-01 00:00.
fn date_time(seconds: u64) -> DateTime {
    let (year, month, day) = civil_from_days(seconds / 86_400);
    let part = |of: u64, unit: u64| (seconds % of / unit) as u8;
    DateTime { year, month, day, hour: part(86_400, 3600), minute: part(3600, 60), second: part(60, 1) }
}

/// What the wall clock counts from; the monotonic clock carries it on, at nanosecond
/// resolution and without another CMOS access per call.
#[derive(Clone, Copy)]
struct Wall {
    unix_ns: u64,
    /// The monotonic time at which it was `unix_ns`.
    at: u64,
    /// Set from the network ([`set_wall`]) and not from the RTC.
    network: bool,
    /// Seconds from UTC to what the RTC shows ([`rtc_offset`]).
    offset: i64,
}

impl Wall {
    fn now(&self) -> u64 {
        self.unix_ns + crate::arch::monotonic_ns().saturating_sub(self.at)
    }
}

static WALL: crate::sync::Mutex<Option<Wall>> = crate::sync::Mutex::new(None);

/// 2026-12-01, and 2100-01-01: no answer from the network sets the clock outside them. The
/// first is a date before this version of Toren; an attacker who replays old time cannot go
/// further back. It may be moved forward with a release.
const EARLIEST_NS: u64 = 1_796_083_200 * 1_000_000_000;
const LATEST_NS: u64 = 4_102_444_800 * 1_000_000_000;

/// Nanoseconds since 1970-01-01 00:00 UTC (DOS-214), or `None` while the clock is not set: no
/// time from the network and no valid RTC reading (RTC broken, or none on this platform). The
/// RTC is taken as UTC: on a disk shared with Windows, which keeps local time there, it is off
/// by the time-zone offset until the network has set the clock.
pub fn unix_ns() -> Option<u64> {
    let mut wall = WALL.lock();
    if wall.is_none() {
        let t = crate::arch::rtc()?;
        *wall = Some(Wall {
            unix_ns: unix_seconds(&t) * 1_000_000_000,
            at: crate::arch::monotonic_ns(),
            network: false,
            offset: 0,
        });
    }
    wall.map(|wall| wall.now())
}

/// The date and time, and whether they came from the network: then they are UTC. Otherwise it
/// is what the RTC shows now.
pub fn date() -> Option<(DateTime, bool)> {
    let wall = WALL.lock().filter(|wall| wall.network);
    match wall {
        Some(wall) => Some((date_time(wall.now() / 1_000_000_000), true)),
        None => crate::arch::rtc().map(|t| (t, false)),
    }
}

/// Seconds since midnight for a clock on the screen: what the RTC shows, or would show if it
/// went right. Without an RTC it is UTC. The programs know
/// the time zone (ADR-0057), the kernel does not.
pub fn seconds_of_day() -> Option<u64> {
    let wall = WALL.lock().filter(|wall| wall.network);
    let seconds = match wall {
        Some(wall) => (wall.now() / 1_000_000_000).saturating_add_signed(wall.offset),
        None => unix_seconds(&crate::arch::rtc()?),
    };
    Some(seconds % 86_400)
}

/// How far an RTC that shows `rtc` is ahead of `utc` on purpose, in seconds: Windows keeps
/// local time in it. Whole hours with an RTC that is up to ten minutes wrong, the zones in
/// between with one that is up to two minutes wrong. Anything else is no time zone: 0.
fn rtc_offset(rtc: u64, utc: u64) -> i64 {
    let ahead = rtc as i64 - utc as i64;
    if ahead.abs() > 14 * 3600 + 600 {
        return 0;
    }
    for (step, wrong) in [(3600, 600), (900, 120)] {
        let offset = (ahead + step / 2).div_euclid(step) * step;
        if (ahead - offset).abs() <= wrong {
            return offset;
        }
    }
    0
}

/// `wall_clock_set` (ABI 0.63, ADR-0056): at the monotonic time `at` it was `unix_ns`. Only
/// for the holder of the `clock` capability, the network service. The RTC is left alone. A
/// step of a second or more is a line in the log.
pub fn set_wall(unix_ns: u64, at: u64) -> bool {
    if !(EARLIEST_NS..LATEST_NS).contains(&unix_ns) || at > crate::arch::monotonic_ns() {
        return false;
    }
    let before = self::unix_ns();
    let mut wall = Wall { unix_ns, at, network: true, offset: 0 };
    let now = wall.now();
    if let Some(rtc) = crate::arch::rtc() {
        wall.offset = rtc_offset(unix_seconds(&rtc), now / 1_000_000_000);
    }
    let first = WALL.lock().replace(wall).is_none_or(|old| !old.network);
    let step = before.map(|before| (now as i64 - before as i64) / 1_000_000_000);
    if first || step != Some(0) {
        let t = date_time(now / 1_000_000_000);
        let (y, mo, d, h, mi, s) = (t.year, t.month, t.day, t.hour, t.minute, t.second);
        let was = match step {
            None => String::from("it was not set"),
            Some(0) => String::from("it was right"),
            Some(step) if step > 0 => alloc::format!("it was {step} s behind"),
            Some(step) => alloc::format!("it was {} s ahead", step.unsigned_abs()),
        };
        crate::println!("Clock: set from the network to {y:04}-{mo:02}-{d:02} {h:02}:{mi:02}:{s:02} UTC, {was}");
    }
    true
}

/// Self-test: the date arithmetic at known points, and a live reading after 2024.
#[cfg(feature = "selftest")]
pub fn test_unix_time() -> bool {
    let at = |year, month, day, hour, minute, second| DateTime {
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
    // And back, over leap days and the end of a century.
    for seconds in [0, 951_782_399, 951_782_400, 1_797_597_296, 1_835_481_599, 4_102_444_799] {
        ok &= unix_seconds(&date_time(seconds)) == seconds;
    }
    // An RTC in local time (an hour ahead, 5.5 hours ahead, 8 behind; a little wrong as well),
    // and one that is only wrong.
    const UTC: u64 = 1_797_597_296;
    ok &= rtc_offset(UTC + 3600 + 300, UTC) == 3600
        && rtc_offset(UTC + 19_800 - 60, UTC) == 19_800
        && rtc_offset(UTC - 28_800, UTC) == -28_800
        && rtc_offset(UTC - 5, UTC) == 0
        && rtc_offset(UTC + 1500, UTC) == 0
        && rtc_offset(UTC - 86_400 * 365, UTC) == 0;
    // The retry logic against a simulated RTC: lock held, update in progress (DOS-225).
    #[cfg(target_arch = "x86_64")]
    {
        ok &= crate::arch::test_rtc_retry();
    }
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
