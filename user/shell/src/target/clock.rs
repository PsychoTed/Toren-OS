// SPDX-License-Identifier: MIT OR Apache-2.0
//! `ver`, `time`/`date` and `uptime`, with `--json`.
//!
//! The version comes in the shell's arguments; the boot loader, the screen,
//! the timer calibration and the RTC date come as binary records from
//! `sys_info` (kinds `PLATFORM` and `CLOCK`, ABI 0.30). JSON keys and values
//! are those the kernel shell used.

use super::info::json_flag;
use super::{BRIGHT, NORMAL, Shell, Spaced};
use crate::text::Msg;
use core::fmt::Write;
use libtoren::sysinfo::{Record, kind};
use libtoren::wall_clock_get;
use toren_settings::Zone;
use toren_time::DateTime;

macro_rules! out {
    ($s:expr, $($arg:tt)*) => {{ let _ = write!($s.out, $($arg)*); }};
}

/// The `CLOCK` record's fields (docs/ABI.md, "System information").
#[derive(Clone, Copy, Default)]
struct Clock {
    uptime_ms: u64,
    tsc_hz: u64,
    lapic_hz: u64,
    source: [u8; 16],
    /// UTC, or what the RTC shows; `None` while the clock is not set.
    date: Option<DateTime>,
    /// The date is from the network and not from the RTC (ABI 0.63).
    network: bool,
}

impl Clock {
    fn read(r: &Record<'_>) -> Clock {
        let mut source = [0u8; 16];
        let s = r.str(24, 16).as_bytes();
        source[..s.len()].copy_from_slice(s);
        Clock {
            uptime_ms: r.u64(0),
            tsc_hz: r.u64(8),
            lapic_hz: r.u64(16),
            source,
            date: matches!(r.u8(47), 1 | 2).then(|| DateTime {
                year: r.u16(40).into(),
                month: r.u8(42),
                day: r.u8(43),
                hour: r.u8(44),
                minute: r.u8(45),
                second: r.u8(46),
            }),
            network: r.u8(47) == 2,
        }
    }

    /// The timer's calibration source; "" if it was not calibrated.
    fn source(&self) -> &str {
        let n = self
            .source
            .iter()
            .position(|&b| b == 0)
            .unwrap_or(self.source.len());
        core::str::from_utf8(&self.source[..n]).unwrap_or("")
    }
}

/// ISO 8601: a `T` between the date and the time.
struct Iso(DateTime);

impl core::fmt::Display for Iso {
    fn fmt(&self, f: &mut core::fmt::Formatter<'_>) -> core::fmt::Result {
        let mut text = Small::default();
        write!(text, "{}", self.0)?;
        let (date, time) = text.as_str().split_once(' ').unwrap_or_default();
        write!(f, "{date}T{time}")
    }
}

impl Shell {
    /// The `CLOCK` record, if the kernel gives one.
    fn clock(&mut self) -> Option<Clock> {
        let mut clock = None;
        self.info(kind::CLOCK, 0, |_, mut records, _| {
            clock = records.find(|r| r.tag == 1).map(|r| Clock::read(&r));
        });
        clock
    }

    pub(super) fn ver(&mut self, args: &str) {
        let (json, args) = json_flag(args);
        if json {
            return self.ver_json();
        }
        if args == "-a" {
            out!(
                self,
                "Toren OS {} {} {}\n",
                self.version,
                self.arch,
                self.t(Msg::UnameNote)
            );
            return;
        }
        out!(
            self,
            "{BRIGHT}Toren OS {} {}{NORMAL} ({})  [{}]\n",
            self.t(Msg::Version),
            self.version,
            self.commit,
            self.arch
        );
        out!(self, "CPU: {}\n", Spaced(&self.cpu));
    }

    fn ver_json(&mut self) {
        let (version, arch) = (self.version, self.arch);
        self.info(kind::PLATFORM, 0, |s, mut records, _| {
            let platform = records.find(|r| r.tag == 1);
            s.json(|j| {
                j.begin_obj()
                    .field_str("os", "Toren OS")
                    .field_str("version", version.as_str())
                    .field_str("arch", arch.as_str());
                j.key("bootloader");
                match platform.filter(|r| !r.str(16, 32).is_empty()) {
                    Some(r) => j
                        .begin_obj()
                        .field_str("name", r.str(16, 32))
                        .field_str("version", r.str(48, 32))
                        .end_obj(),
                    None => j.null(),
                };
                j.key("screen");
                match platform.filter(|r| r.u32(4) != 0) {
                    Some(r) => j
                        .begin_obj()
                        .field_u64("width", r.u32(4).into())
                        .field_u64("height", r.u32(8).into())
                        .field_u64("columns", r.u32(80).into())
                        .field_u64("rows", r.u32(84).into())
                        .end_obj(),
                    None => j.null(),
                };
                j.end_obj();
            });
        });
    }

    /// `time`/`date`: the date and time in the user's zone, and whether they are from the network;
    /// only the time if the kernel gives no date (older ABI).
    pub(super) fn time(&mut self, args: &str) {
        let (json, _) = json_flag(args);
        let clock = self.clock().unwrap_or_default();
        let zone = self.zone();
        // Seconds since 1970. Before the network has set the clock there is only the RTC.
        let unix = clock.date.map(|date| match date {
            date if !clock.network && self.local_rtc() => zone.unix(date),
            date => date.seconds(),
        });
        let from = match clock.network {
            true => self.t(Msg::FromNetwork),
            false => "",
        };
        if json {
            return self.json(|j| {
                j.begin_obj().key("utc");
                match unix {
                    Some(unix) => {
                        let mut iso = Small::default();
                        let _ = write!(iso, "{}Z", Iso(DateTime::from_seconds(unix)));
                        j.str(iso.as_str());
                        let mut iso = Small::default();
                        let _ = write!(iso, "{}{}", Iso(zone.date_time(unix)), zone.offset(unix));
                        j.field_str("local", iso.as_str())
                    }
                    None => j.null().key("local").null(),
                };
                j.field_str("timezone", zone.name());
                j.field_str("source", if clock.network { "network" } else { "rtc" });
                j.end_obj();
            });
        }
        match (unix, wall_clock_get()) {
            (Some(unix), _) if zone == Zone::UTC => {
                out!(self, "{} UTC{from}\n", zone.date_time(unix));
            }
            (Some(unix), _) => out!(
                self,
                "{} {} {}{from}\n",
                zone.date_time(unix),
                zone.offset(unix),
                zone.name()
            ),
            (None, Ok(s)) => out!(
                self,
                "{:02}:{:02}:{:02} (RTC)\n",
                s / 3600,
                s / 60 % 60,
                s % 60
            ),
            (None, Err(_)) => out!(self, "{}\n", self.t(Msg::NoClock)),
        }
    }

    pub(super) fn uptime(&mut self, args: &str) {
        let (json, _) = json_flag(args);
        let clock = self.clock().unwrap_or_else(|| Clock {
            uptime_ms: libtoren::clock_get().unwrap_or(0) / 1_000_000,
            ..Clock::default()
        });
        if json {
            return self.json(|j| {
                j.begin_obj().field_u64("uptime_ms", clock.uptime_ms);
                if !clock.source().is_empty() {
                    j.field_str("timer_source", clock.source())
                        .field_u64("tsc_hz", clock.tsc_hz)
                        .field_u64("lapic_div16_hz", clock.lapic_hz);
                }
                j.end_obj();
            });
        }
        let s = clock.uptime_ms / 1000;
        out!(
            self,
            "{} {} h {} min {} s\n",
            self.t(Msg::Uptime),
            s / 3600,
            s / 60 % 60,
            s % 60
        );
        if !clock.source().is_empty() {
            out!(
                self,
                "{}: {} TSC={} Hz LAPIC/16={} Hz\n",
                self.t(Msg::TimerCalibration),
                clock.source(),
                clock.tsc_hz,
                clock.lapic_hz
            );
        }
    }
}

/// A short text built with `write!`.
#[derive(Default)]
struct Small {
    buf: [u8; 32],
    len: usize,
}

impl Small {
    fn as_str(&self) -> &str {
        core::str::from_utf8(&self.buf[..self.len]).unwrap_or("")
    }
}

impl Write for Small {
    fn write_str(&mut self, s: &str) -> core::fmt::Result {
        let end = self
            .len
            .checked_add(s.len())
            .filter(|&e| e <= self.buf.len())
            .ok_or(core::fmt::Error)?;
        self.buf[self.len..end].copy_from_slice(s.as_bytes());
        self.len = end;
        Ok(())
    }
}
