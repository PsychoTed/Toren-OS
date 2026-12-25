// SPDX-License-Identifier: MIT OR Apache-2.0
//! From the kernel's answers (`sys_info` kinds 6, 14 and 15, docs/ABI.md "System information") to one list.

use crate::viewer::Source;
use alloc::string::String;
use alloc::vec::Vec;
use libtoren::sysinfo::{Record, Records, kind};

/// Where an entry comes from, or whom it is about.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Origin {
    Kernel,
    /// A driver or a system service.
    Service,
    Program,
    /// The hardware log, whoever wrote the line.
    Hardware,
}

/// Event numbers and field keys (docs/ABI.md, "Structured events from the kernel").
pub mod event {
    /// Their names, in the order of their numbers, from 1.
    pub const NAMES: [&str; 13] = [
        "BOOT_COMPLETE",
        "CPU_EXCEPTION",
        "KERNEL_PANIC",
        "MEMORY_ALLOCATION_FAILED",
        "SELFTEST_FINISHED",
        "WX_AUDIT_FAILED",
        "SETTING_CHANGED",
        "MEMORY_RECLAIMED",
        "SMP_STARTED",
        "USER_FAULT",
        "MEMORY_REVOKED",
        "WALLPAPER_UNAVAILABLE",
        "PROGRAM_PANICKED",
    ];
    pub const KEYS: [&str; 23] = [
        "version",
        "mem_free_kib",
        "boot_ms",
        "vector",
        "rip",
        "address",
        "reason",
        "requested",
        "available",
        "passed",
        "total",
        "violations",
        "setting",
        "value",
        "file",
        "line",
        "reclaimed_kib",
        "cpus",
        "expected",
        "pid",
        "object",
        "pages",
        "program",
    ];
    /// The most fields that one event has.
    pub const FIELDS: usize = 6;
    pub const WARNING: u16 = 2;
    pub const ERROR: u16 = 3;
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Value {
    Number(u64),
    Address(u64),
    Text(String),
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum What {
    /// A line of a log.
    Line(String),
    Event {
        id: u32,
        severity: u16,
        /// The number of each field's key, and its value.
        fields: Vec<(u16, Value)>,
    },
    /// So many lines of a log are gone here.
    Gone(u64),
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Entry {
    /// Since the start of the computer.
    pub ms: u64,
    pub origin: Origin,
    /// The program that wrote it, or that it is about. Empty for the kernel.
    pub program: String,
    pub pid: u64,
    pub what: What,
}

impl Entry {
    /// Something went wrong: a crash, or an event of the kernel from warning up.
    pub fn problem(&self) -> bool {
        matches!(self.what, What::Event { severity, .. } if severity >= event::WARNING)
    }

    pub fn field(&self, key: &str) -> Option<&Value> {
        let What::Event { fields, .. } = &self.what else {
            return None;
        };
        let named = |number: u16| name(&event::KEYS, u32::from(number)) == key;
        let found = fields.iter().find(|(number, _)| named(*number));
        found.map(|(_, value)| value)
    }

    pub fn text(&self, key: &str) -> Option<&str> {
        match self.field(key) {
            Some(Value::Text(text)) => Some(text),
            _ => None,
        }
    }

    pub fn number(&self, key: &str) -> Option<u64> {
        match self.field(key) {
            Some(Value::Number(number)) => Some(*number),
            _ => None,
        }
    }
}

/// The name with this number, from 1. A newer kernel can have more of them.
pub fn name(names: &[&'static str], number: u32) -> &'static str {
    let index = number.checked_sub(1).map(|index| index as usize);
    index
        .and_then(|index| names.get(index).copied())
        .unwrap_or("?")
}

/// How much there has been in each log since the start.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Totals {
    pub events: u64,
    pub system: u64,
    pub hardware: u64,
}

impl Totals {
    pub fn read(source: &mut impl Source) -> Option<Self> {
        let mut total = |kind, from| {
            let (answer, _) = source.read(kind, from)?;
            let sum = Records::new(answer).find(|record| record.tag == 1)?;
            Some(sum.u64(0))
        };
        Some(Self {
            events: total(kind::EVENTS, 0)?,
            // Past the end: no lines, only how many there are.
            system: total(kind::SYSTEM_LOG, u64::MAX)?,
            hardware: total(kind::HARDWARE_LOG, u64::MAX)?,
        })
    }

    /// How much has come since `before`.
    pub fn since(&self, before: &Self) -> Self {
        Self {
            events: self.events.saturating_sub(before.events),
            system: self.system.saturating_sub(before.system),
            hardware: self.hardware.saturating_sub(before.hardware),
        }
    }
}

#[derive(Debug, Default)]
pub struct Logs {
    /// Oldest first.
    pub entries: Vec<Entry>,
    pub totals: Totals,
    /// What could not be written because a log was busy.
    pub lost: u64,
    pub hardware_on: bool,
}

impl Logs {
    /// Everything that the kernel still has. `None` without the right to read it.
    pub fn read(source: &mut impl Source) -> Option<Self> {
        let mut logs = Self::default();
        logs.events(source)?;
        let (total, _) = logs.lines(source, kind::SYSTEM_LOG)?;
        logs.totals.system = total;
        let (total, on) = logs.lines(source, kind::HARDWARE_LOG)?;
        logs.totals.hardware = total;
        logs.hardware_on = on;
        // Each log is in order, and those of the same millisecond stay so.
        logs.entries.sort_by_key(|entry| entry.ms);
        Some(logs)
    }

    fn events(&mut self, source: &mut impl Source) -> Option<()> {
        let (answer, _) = source.read(kind::EVENTS, 0)?;
        for record in Records::new(answer) {
            match record.tag {
                1 => {
                    self.totals.events = record.u64(0);
                    self.lost += record.u64(8);
                }
                2 => self.entries.push(self::event(&record)),
                _ => {}
            }
        }
        Some(())
    }

    /// The lines of one log. How many there have been, and whether it is on.
    fn lines(&mut self, source: &mut impl Source, kind: u64) -> Option<(u64, bool)> {
        let mut next = 1;
        let mut lost = 0;
        loop {
            let from = next;
            let (answer, cut) = source.read(kind, from)?;
            let mut sum = (0, false);
            for record in Records::new(answer) {
                if record.tag == 1 {
                    sum = (record.u64(0), record.u64(16) != 0);
                    lost = record.u64(8);
                }
                if record.tag != 2 {
                    continue;
                }
                let line = line(&record, kind);
                let gone = record.u64(0).saturating_sub(next);
                if gone > 0 {
                    self.entries.push(Entry {
                        what: What::Gone(gone),
                        program: String::new(),
                        pid: 0,
                        origin: match line.origin {
                            Origin::Hardware => Origin::Hardware,
                            _ => Origin::Kernel,
                        },
                        ..line
                    });
                }
                next = record.u64(0) + 1;
                self.entries.push(line);
            }
            // One answer can be too small for all of them; the sum is then in the last one.
            if !cut || next == from {
                self.lost += lost;
                return Some(sum);
            }
        }
    }
}

fn line(record: &Record<'_>, kind: u64) -> Entry {
    let pid = u64::from(record.u32(16));
    let source = record.str(24, 24);
    Entry {
        ms: record.u64(8),
        origin: match (kind, pid) {
            (kind::HARDWARE_LOG, _) => Origin::Hardware,
            (_, 0) => Origin::Kernel,
            _ => Origin::Service,
        },
        program: match pid {
            0 => String::new(),
            _ => source.into(),
        },
        pid,
        what: What::Line(record.str(48, record.u32(20) as usize).into()),
    }
}

fn event(record: &Record<'_>) -> Entry {
    let count = usize::from(record.u16(6)).min(event::FIELDS);
    let field = |index: usize| {
        let at = 24 + 32 * index;
        let value = match record.u16(at + 2) {
            2 => Value::Address(record.u64(at + 8)),
            3 => Value::Text(record.str(at + 8, 24).into()),
            _ => Value::Number(record.u64(at + 8)),
        };
        (record.u16(at), value)
    };
    let mut entry = Entry {
        ms: record.u64(8),
        origin: match record.u32(20) {
            1 => Origin::Service,
            2 => Origin::Program,
            _ => Origin::Kernel,
        },
        program: String::new(),
        pid: 0,
        what: What::Event {
            id: record.u32(0),
            severity: record.u16(4),
            fields: (0..count).map(field).collect(),
        },
    };
    entry.program = entry.text("program").unwrap_or_default().into();
    entry.pid = entry.number("pid").unwrap_or(0);
    entry
}
