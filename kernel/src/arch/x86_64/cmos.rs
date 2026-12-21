//! Read-only CMOS real-time clock.

use super::port::{inb, outb};
use crate::{arch::DateTime, sync::Mutex};

const UPDATE_IN_PROGRESS: u8 = 0x80;
const STATUS_A: u8 = 0x0a;
const STATUS_B: u8 = 0x0b;
static CMOS: Mutex<()> = Mutex::new(());

fn reg(index: u8) -> u8 {
    unsafe {
        // Only select a register. Never write the CMOS data port.
        outb(0x70, index);
        inb(0x71)
    }
}

/// How long a read may wait for the CMOS lock and for an RTC update to end.
/// The update-in-progress flag is set for at most 244 us + 1984 us (MC146818
/// datasheet); the rest is margin for a vCPU that is descheduled under TCG.
const DEADLINE_NS: u64 = 10_000_000;
/// Cap on attempts for when the monotonic clock does not run yet (it reads 0
/// before TSC calibration). Each attempt is nine port reads.
const MAX_ATTEMPTS: u32 = 20_000;

/// One raw sample: seconds, minutes, hours, day, month, year, status B.
type Fields = [u8; 7];

/// Read the RTC (DOS-225). Waits out another CPU's read and an RTC update
/// instead of reporting "no RTC": `None` only after the deadline, which on a
/// working machine means the RTC is broken or absent.
pub fn read() -> Option<DateTime> {
    let start = super::monotonic_ns();
    read_with(
        || {
            // The lock covers one sample, so interrupts are off only for nine
            // port reads, and a waiting CPU spins with interrupts on.
            let _cmos = CMOS.try_lock()?;
            sample(reg)
        },
        || super::monotonic_ns().saturating_sub(start),
    )
}

/// One consistent sample, or `None` if an update was in progress at either
/// end of it.
fn sample(mut reg: impl FnMut(u8) -> u8) -> Option<Fields> {
    if reg(STATUS_A) & UPDATE_IN_PROGRESS != 0 {
        return None;
    }
    let fields = [
        reg(0),
        reg(2),
        reg(4),
        reg(7),
        reg(8),
        reg(9),
        reg(STATUS_B),
    ];
    (reg(STATUS_A) & UPDATE_IN_PROGRESS == 0).then_some(fields)
}

/// Retry `sample` (`None` = CMOS busy or update in progress) until two
/// samples in a row match, bounded by `DEADLINE_NS` of `elapsed` time and by
/// `MAX_ATTEMPTS`. Two matching samples also catch an entire update that
/// elapsed between the status checks.
fn read_with(
    mut sample: impl FnMut() -> Option<Fields>,
    mut elapsed: impl FnMut() -> u64,
) -> Option<DateTime> {
    let mut previous = None;
    for _ in 0..MAX_ATTEMPTS {
        let current = sample();
        if let Some(fields) = current
            && current == previous
        {
            return decode(fields);
        }
        previous = current;
        if elapsed() >= DEADLINE_NS {
            return None;
        }
        core::hint::spin_loop();
    }
    None
}

fn decode([second, minute, hour, day, month, year, status]: [u8; 7]) -> Option<DateTime> {
    let number = |value: u8| {
        if status & 0x04 != 0 {
            return Some(value);
        }
        let (high, low) = (value >> 4, value & 0x0f);
        (high <= 9 && low <= 9).then_some(high * 10 + low)
    };
    let pm = hour & 0x80 != 0;
    let hour = match (status & 0x02 != 0, number(hour & 0x7f)?) {
        (true, hour @ 0..=23) if !pm => hour,
        (false, hour @ 1..=12) => hour % 12 + if pm { 12 } else { 0 },
        _ => return None,
    };
    let (second, minute, day, month, year) = (
        number(second)?,
        number(minute)?,
        number(day)?,
        number(month)?,
        number(year)?,
    );
    if second > 59
        || minute > 59
        || !(1..=31).contains(&day)
        || !(1..=12).contains(&month)
        || year > 99
    {
        return None;
    }
    Some(DateTime {
        year: 2000 + u16::from(year),
        month,
        day,
        hour,
        minute,
        second,
    })
}

/// Self-test (DOS-225): the retry logic against a simulated RTC and clock,
/// so the lock and update windows are hit every run instead of by chance.
#[cfg(feature = "selftest")]
pub fn test_read_retry() -> bool {
    use core::cell::Cell;
    // A fixed time, 21:00:00 2000-01-01 in binary 24-hour mode.
    let regs = |index: u8| match index {
        STATUS_B => 6,
        4 => 21,
        7 | 8 => 1,
        _ => 0,
    };
    let clock = Cell::new(0u64);
    let tick = |ns| {
        let now = clock.get();
        clock.set(now + ns);
        now
    };

    // CMOS held by another CPU for 1000 attempts, then free.
    let mut busy = 1000;
    let lock_ok = read_with(
        || {
            if busy > 0 {
                busy -= 1;
                return None;
            }
            sample(regs)
        },
        || tick(1_000),
    )
    .is_some_and(|t| t.hour == 21);

    // Update in progress for 2.3 ms (the longest datasheet window) at 1 us
    // per status read.
    clock.set(0);
    let uip_ok = read_with(
        || {
            sample(|index| {
                if index == STATUS_A {
                    return if tick(1_000) < 2_300_000 {
                        UPDATE_IN_PROGRESS
                    } else {
                        0
                    };
                }
                regs(index)
            })
        },
        || clock.get(),
    )
    .is_some_and(|t| t.hour == 21);

    // An update that starts during a sample: that sample is discarded.
    let status_reads = Cell::new(0);
    let mid_ok = read_with(
        || {
            sample(|index| {
                if index == STATUS_A {
                    status_reads.set(status_reads.get() + 1);
                    return if status_reads.get() == 2 {
                        UPDATE_IN_PROGRESS
                    } else {
                        0
                    };
                }
                regs(index)
            })
        },
        || 0,
    )
    .is_some()
        && status_reads.get() == 6;

    // A stuck flag ends at the deadline, without data reads.
    clock.set(0);
    let mut data_reads = 0;
    let stuck_ok = read_with(
        || {
            sample(|index| {
                if index != STATUS_A {
                    data_reads += 1;
                }
                UPDATE_IN_PROGRESS
            })
        },
        || tick(100_000),
    )
    .is_none()
        && clock.get() <= DEADLINE_NS + 100_000;

    // With no clock (before TSC calibration) the attempt cap ends it.
    let mut attempts = 0;
    let capped_ok = read_with(
        || {
            attempts += 1;
            None
        },
        || 0,
    )
    .is_none()
        && attempts == MAX_ATTEMPTS;

    let decode_ok =
        [(0x12, 0, 0), (0x92, 0, 12), (23, 6, 23)]
            .into_iter()
            .all(|(raw, status, hour)| {
                decode([0, 0, raw, 1, 1, 0, status]).is_some_and(|t| t.hour == hour)
            })
            && decode([0x5a, 0, 0, 1, 1, 0, 2]).is_none()
            && decode([0, 0, 0x80, 1, 1, 0, 6]).is_none();

    lock_ok && uip_ok && mid_ok && stuck_ok && data_reads == 0 && capped_ok && decode_ok
}
