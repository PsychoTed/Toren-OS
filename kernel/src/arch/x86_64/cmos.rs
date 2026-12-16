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

pub fn read() -> Option<DateTime> {
    let _cmos = CMOS.try_lock()?;
    read_with(reg)
}

fn read_with(mut reg: impl FnMut(u8) -> u8) -> Option<DateTime> {
    let mut snapshot = || {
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
    };
    // Bounded retries with interrupts disabled. Two matching samples also
    // catch an entire update that elapsed between the status checks.
    let mut previous = None;
    for _ in 0..4 {
        let current = snapshot();
        if let Some(fields) = current
            && current == previous
        {
            return decode(fields);
        }
        previous = current;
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

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn decodes_midnight_noon_and_binary_24_hour_time() {
        for (raw, status, expected) in [(0x12, 0, 0), (0x92, 0, 12), (23, 6, 23)] {
            assert_eq!(decode([0, 0, raw, 1, 1, 0, status]).unwrap().hour, expected);
        }
        assert!(decode([0x5a, 0, 0, 1, 1, 0, 2]).is_none());
        assert!(decode([0, 0, 0x80, 1, 1, 0, 6]).is_none());
    }

    #[test]
    fn update_in_progress_is_bounded_and_skips_data_reads() {
        let mut reads = 0;
        assert!(
            read_with(|index| {
                assert_eq!(index, STATUS_A);
                reads += 1;
                UPDATE_IN_PROGRESS
            })
            .is_none()
        );
        assert_eq!(reads, 4);
    }

    #[test]
    fn retries_when_the_update_starts_during_a_sample() {
        let mut status_reads = 0;
        let dt = read_with(|index| match index {
            STATUS_A => {
                status_reads += 1;
                if status_reads == 2 {
                    UPDATE_IN_PROGRESS
                } else {
                    0
                }
            }
            STATUS_B => 6,
            4 => 21,
            7 | 8 => 1,
            _ => 0,
        })
        .unwrap();
        assert_eq!(status_reads, 6);
        assert_eq!(dt.hour, 21);
    }
}
