// SPDX-License-Identifier: MIT OR Apache-2.0
//! Time zones and calendar dates (ADR-0057). The kernel and all files have UTC. A program that
//! shows a time turns it into the user's own with this crate.
//!
//! The rules come from the IANA time zone database and are part of the program, so they are as
//! new as Toren itself. They are exact from the year 2000.
#![cfg_attr(not(test), no_std)]
#![forbid(unsafe_code)]

mod date;
mod rule;
mod tables;

use core::fmt;
use core::sync::atomic::{AtomicU16, Ordering};
pub use date::DateTime;

/// A zone of the database, such as `Europe/Stockholm`.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Zone(u16);

impl Zone {
    pub const UTC: Self = Self(0);
    pub const COUNT: u16 = tables::ZONE_RULES.len() as u16;

    /// The zone with this number, which holds only within one version of Toren.
    pub const fn from_raw(raw: u16) -> Option<Self> {
        if raw < Self::COUNT {
            Some(Self(raw))
        } else {
            None
        }
    }

    pub const fn raw(self) -> u16 {
        self.0
    }

    /// The zone with exactly this name.
    pub fn from_name(name: &str) -> Option<Self> {
        let place = tables::NAMES.lines().position(|line| line == name)?;
        Self::from_raw(place as u16)
    }

    pub fn name(self) -> &'static str {
        tables::NAMES.lines().nth(self.0.into()).unwrap_or("UTC")
    }

    /// How far the zone's clocks are ahead of UTC at `unix` seconds since 1970. Before 2000 it is
    /// what it was at the start of that year.
    pub fn offset(self, unix: i64) -> Offset {
        let unix = unix.clamp(START, date::LAST);
        let zone = usize::from(self.0);
        let history = usize::from(tables::ZONE_HISTORY[zone]);
        let (from, to) = (tables::HISTORY[history], tables::HISTORY[history + 1]);
        let past = usize::from(from)..usize::from(to);
        let changes = &tables::CHANGES[past.clone()];
        let done = changes.partition_point(|&minute| i64::from(minute) * 60 <= unix);
        // After its last change the zone follows the rule.
        if done < changes.len() {
            let quarters = tables::OFFSETS[past][done.saturating_sub(1)];
            return Offset(i32::from(quarters) * 900);
        }
        Offset(tables::RULES[usize::from(tables::ZONE_RULES[zone])].offset(unix))
    }

    /// What the zone's calendar and clocks show at `unix` seconds since 1970.
    pub fn date_time(self, unix: i64) -> DateTime {
        DateTime::from_seconds(unix.saturating_add(self.offset(unix).seconds().into()))
    }

    /// What to show as the time now. `shown` is what the kernel gives for a clock on a screen (what
    /// the computer's own clock, the RTC, shows), in seconds since midnight. `utc` is seconds since
    /// 1970, from the network or else from an RTC taken as UTC. `local_rtc`: the user says that the
    /// RTC shows the time of the zone.
    pub fn clock(self, shown: u64, utc: i64, local_rtc: bool) -> DateTime {
        // The two differ by a time zone, whole quarters of an hour, only when `utc` is from the
        // network. Otherwise by the little that the RTC gained or lost since the start.
        let apart = (shown as i64).wrapping_sub(utc).rem_euclid(86_400);
        if local_rtc && apart.min(86_400 - apart) < 450 {
            return DateTime::from_seconds(utc);
        }
        self.date_time(utc)
    }

    /// The seconds since 1970 when the zone's clocks show `local`. In the hour that comes twice in
    /// autumn it is one of the two.
    pub fn unix(self, local: DateTime) -> i64 {
        let local = local.seconds();
        let guess = local - i64::from(self.offset(local).seconds());
        local - i64::from(self.offset(guess).seconds())
    }
}

/// 2000-01-01.
const START: i64 = 946_684_800;

/// The time of a zone's clocks minus UTC. As text `+01:00`.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Offset(i32);

impl Offset {
    pub const fn seconds(self) -> i32 {
        self.0
    }
}

impl fmt::Display for Offset {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let sign = if self.0 < 0 { '-' } else { '+' };
        let minutes = self.0.unsigned_abs() / 60;
        write!(f, "{sign}{:02}:{:02}", minutes / 60, minutes % 60)
    }
}

static LOCAL: AtomicU16 = AtomicU16::new(0);

/// The zone of the user, as this program knows it: UTC until [`set_local`].
pub fn local() -> Zone {
    Zone(LOCAL.load(Ordering::Relaxed))
}

/// For the part of a program that reads the settings.
pub fn set_local(zone: Zone) {
    LOCAL.store(zone.0, Ordering::Relaxed);
}

#[cfg(test)]
mod tests {
    use super::*;

    fn at(zone: &str, unix: i64) -> String {
        let zone = Zone::from_name(zone).unwrap();
        format!("{} {}", zone.date_time(unix), zone.offset(unix))
    }

    #[test]
    fn every_zone_agrees_with_another_implementation() {
        let (start, end, sample, expected) = tables::CHECK;
        let mut value = 0xCBF2_9CE4_8422_2325_u64;
        for zone in (0..Zone::COUNT).map(|n| Zone::from_raw(n).unwrap()) {
            for step in 0..(end - start) / sample {
                let quarters = zone.offset(start + step * sample).seconds() / 900;
                value = (value ^ u64::from(quarters as u8)).wrapping_mul(0x100_0000_01B3);
            }
        }
        assert_eq!(value, expected);
    }

    #[test]
    fn summer_time_starts_and_ends_on_the_second() {
        // 2026-03-29 and 2026-10-25, 01:00 UTC.
        for (unix, shown) in [
            (1_774_745_999, "2026-03-29 01:59:59 +01:00"),
            (1_774_746_000, "2026-03-29 03:00:00 +02:00"),
            (1_792_889_999, "2026-10-25 02:59:59 +02:00"),
            (1_792_890_000, "2026-10-25 02:00:00 +01:00"),
        ] {
            assert_eq!(at("Europe/Stockholm", unix), shown);
        }
        // 2026-04-04 16:00 UTC: autumn in Sydney.
        assert_eq!(
            at("Australia/Sydney", 1_775_318_399),
            "2026-04-05 02:59:59 +11:00"
        );
        assert_eq!(
            at("Australia/Sydney", 1_775_318_400),
            "2026-04-05 02:00:00 +10:00"
        );
    }

    #[test]
    fn changes_that_the_rule_does_not_give() {
        // Before 2007 New York changed in April.
        assert_eq!(
            at("America/New_York", 1_142_510_400),
            "2006-03-16 07:00:00 -05:00"
        );
        assert_eq!(
            at("America/New_York", 1_773_662_400),
            "2026-03-16 08:00:00 -04:00"
        );
        // Moscow had +04:00 from 2011 to 2014.
        assert_eq!(
            at("Europe/Moscow", 1_356_998_400),
            "2013-01-01 04:00:00 +04:00"
        );
        assert_eq!(at("Asia/Kathmandu", 0), "1970-01-01 05:45:00 +05:45");
        assert_eq!(at("UTC", 0), "1970-01-01 00:00:00 +00:00");
    }

    #[test]
    fn names_and_numbers_go_both_ways() {
        assert_eq!(tables::NAMES.lines().count(), usize::from(Zone::COUNT));
        assert_eq!(Zone::from_name("UTC"), Some(Zone::UTC));
        for number in 0..Zone::COUNT {
            let zone = Zone::from_raw(number).unwrap();
            assert_eq!(Zone::from_name(zone.name()), Some(zone));
        }
        assert_eq!(Zone::from_raw(Zone::COUNT), None);
        for wrong in ["", "Stockholm", "europe/stockholm", "Europe/Stockholm\n"] {
            assert_eq!(Zone::from_name(wrong), None);
        }
    }

    #[test]
    fn the_clock_with_an_rtc_in_local_time() {
        let zone = Zone::from_name("Europe/Stockholm").unwrap();
        let clock = |shown, utc, local| zone.clock(shown, utc, local).to_string();
        // 23:30 UTC, in winter and in summer.
        let (winter, summer) = (1_798_068_600, 1_782_948_600);
        let night = 23 * 3600 + 1800;
        for local in [false, true] {
            // The network set the clock, and the RTC shows local time.
            assert_eq!(clock(1800, winter, local), "2026-12-24 00:30:00");
            assert_eq!(clock(5400, summer, local), "2026-07-02 01:30:00");
        }
        // An RTC in UTC, also a second later.
        assert_eq!(clock(night, winter, false), "2026-12-24 00:30:00");
        assert_eq!(clock(night + 1, winter, false), "2026-12-24 00:30:00");
        // Not set from the network yet: an RTC in local time is all there is to go by.
        assert_eq!(clock(night, winter, true), "2026-12-23 23:30:00");
        assert_eq!(clock(night + 60, winter, true), "2026-12-23 23:30:00");
    }

    #[test]
    fn local_time_back_to_utc() {
        for name in ["Europe/Stockholm", "America/St_Johns", "Australia/Sydney"] {
            let zone = Zone::from_name(name).unwrap();
            // Every hour for two years: only the hour that comes twice can be the other one.
            let twice = (1_767_225_600..1_830_297_600)
                .step_by(3600)
                .filter(|&unix| {
                    let back = zone.unix(zone.date_time(unix));
                    assert!(back == unix || zone.date_time(back) == zone.date_time(unix));
                    back != unix
                })
                .count();
            assert!(twice <= 2, "{name}: {twice}");
        }
    }

    #[test]
    fn dates_far_away_do_not_overflow() {
        for zone in (0..Zone::COUNT).map(|n| Zone::from_raw(n).unwrap()) {
            for unix in [i64::MIN, -1, i64::MAX] {
                zone.date_time(unix);
            }
        }
        assert_eq!(
            Zone::UTC.date_time(i64::MAX).to_string(),
            "9999-12-31 23:59:59"
        );
    }
}
