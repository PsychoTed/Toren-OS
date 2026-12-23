// SPDX-License-Identifier: MIT OR Apache-2.0
//! The rule that a zone follows year after year (what POSIX writes in `TZ`).

use crate::date::{days_from_civil, year_of};

/// A day in each year and a time on it: month, week (5 = the last), weekday (0 = Sunday) and
/// minute, which may be before or after that day.
pub struct Day(pub u8, pub u8, pub u8, pub i16);

impl Day {
    /// Seconds since 1970 on the local clock.
    fn seconds(&self, year: i64) -> i64 {
        let &Day(month, week, weekday, minute) = self;
        let first = days_from_civil(year, month.into(), 1);
        // 1970-01-01 was a Thursday (4).
        let ahead = (i64::from(weekday) - 4 - first).rem_euclid(7);
        let mut day = first + ahead + 7 * (i64::from(week) - 1);
        let next = match month {
            12 => days_from_civil(year + 1, 1, 1),
            _ => days_from_civil(year, i64::from(month) + 1, 1),
        };
        while day >= next {
            day -= 7;
        }
        day * 86_400 + i64::from(minute) * 60
    }
}

/// Minutes from UTC in standard time and in summer time, and when each year summer time starts
/// (on the clock of standard time) and ends (on the clock of summer time).
pub struct Rule(pub i16, pub i16, pub Option<Day>, pub Option<Day>);

impl Rule {
    /// Seconds from UTC at `unix` seconds since 1970.
    pub fn offset(&self, unix: i64) -> i32 {
        let standard = i64::from(self.0) * 60;
        let summer = i64::from(self.1) * 60;
        let (Some(start), Some(end)) = (&self.2, &self.3) else {
            return standard as i32;
        };
        let year = year_of(unix + standard);
        let start = start.seconds(year) - standard;
        let end = end.seconds(year) - summer;
        let on = if start < end {
            (start..end).contains(&unix)
        } else {
            // South of the equator the year begins and ends in summer.
            !(end..start).contains(&unix)
        };
        (if on { summer } else { standard }) as i32
    }
}
