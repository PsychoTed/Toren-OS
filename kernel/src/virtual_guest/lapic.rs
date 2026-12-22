// SPDX-License-Identifier: MIT OR Apache-2.0
//! The guest's local APIC: x2APIC registers only (reached as MSRs), one CPU, and a timer that has the
//! TSC deadline mode only. Nothing a guest writes can panic here: an access that real hardware would refuse
//! answers `Err`, and the caller gives the guest #GP.

/// The guest gets #GP.
#[derive(Debug, PartialEq, Eq)]
pub struct Refused;

pub const APIC_BASE: u32 = 0x1b;
pub const TSC_DEADLINE: u32 = 0x6e0;
const FIRST: u32 = 0x800;
const LAST: u32 = 0x83f;

/// Address, enabled, x2APIC mode and "this is the boot CPU".
const BASE_VALUE: u64 = 0xfee0_0000 | 1 << 11 | 1 << 10 | 1 << 8;
const SVR_ENABLED: u32 = 1 << 8;
const LVT_MASKED: u32 = 1 << 16;
const TIMER_DEADLINE: u32 = 2 << 17;
const TIMER_MODE: u32 = 3 << 17;
const TIMER: usize = 0;

/// 256 bits, one for each vector.
#[derive(Clone, Copy, Default)]
struct Vectors([u32; 8]);

impl Vectors {
    fn set(&mut self, vector: u8) {
        self.0[usize::from(vector >> 5)] |= 1 << (vector & 31);
    }
    fn clear(&mut self, vector: u8) {
        self.0[usize::from(vector >> 5)] &= !(1 << (vector & 31));
    }
    fn highest(&self) -> Option<u8> {
        (0..8u32).rev().find_map(|i| {
            let word = self.0[i as usize];
            (word != 0).then(|| (i * 32 + 31 - word.leading_zeros()) as u8)
        })
    }
}

pub struct LocalApic {
    task_priority: u8,
    spurious: u32,
    /// Timer, thermal, performance, LINT0, LINT1, error.
    lvt: [u32; 6],
    initial_count: u32,
    divide: u32,
    command: u64,
    requested: Vectors,
    in_service: Vectors,
    deadline: u64,
}

impl LocalApic {
    pub const fn new() -> Self {
        Self {
            task_priority: 0,
            spurious: 0xff,
            lvt: [LVT_MASKED; 6],
            initial_count: 0,
            divide: 0,
            command: 0,
            requested: Vectors([0; 8]),
            in_service: Vectors([0; 8]),
            deadline: 0,
        }
    }

    pub const fn owns(msr: u32) -> bool {
        matches!(msr, APIC_BASE | TSC_DEADLINE | FIRST..=LAST)
    }

    pub fn read(&self, msr: u32) -> Result<u64, Refused> {
        Ok(match msr {
            APIC_BASE => BASE_VALUE,
            TSC_DEADLINE => self.deadline,
            0x802 => 0,
            // Version 0x14, six local vectors.
            0x803 => 0x0005_0014,
            0x808 => self.task_priority.into(),
            0x80a => self.processor_priority().into(),
            0x80d => 1,
            0x80f => self.spurious.into(),
            0x810..=0x817 => self.in_service.0[(msr - 0x810) as usize].into(),
            // Every interrupt is edge triggered, and there are no errors to report.
            0x818..=0x81f | 0x828 => 0,
            0x820..=0x827 => self.requested.0[(msr - 0x820) as usize].into(),
            0x82f => LVT_MASKED.into(),
            0x830 => self.command,
            0x832..=0x837 => self.lvt[(msr - 0x832) as usize].into(),
            0x838 => self.initial_count.into(),
            0x839 => 0,
            0x83e => self.divide.into(),
            _ => return Err(Refused),
        })
    }

    pub fn write(&mut self, msr: u32, value: u64) -> Result<(), Refused> {
        // Only the command register and the deadline are wider than 32 bits.
        if !matches!(msr, APIC_BASE | TSC_DEADLINE | 0x830) && value >> 32 != 0 {
            return Err(Refused);
        }
        let low = value as u32;
        match msr {
            // The APIC can neither be moved nor turned off.
            APIC_BASE if value == BASE_VALUE => {}
            // Hardware ignores a deadline while the timer is in another mode.
            TSC_DEADLINE => {
                if self.lvt[TIMER] & TIMER_MODE == TIMER_DEADLINE {
                    self.deadline = value;
                }
            }
            0x808 if low <= 0xff => self.task_priority = low as u8,
            0x80b if low == 0 => {
                if let Some(vector) = self.in_service.highest() {
                    self.in_service.clear(vector);
                }
            }
            0x80f => self.spurious = low & 0x1ff,
            0x828 if low == 0 => {}
            // The corrected machine check vector is not there, but Linux may mask it.
            0x82f => {}
            0x830 => {
                self.command = value & 0xffff_ffff_000c_cfff;
                self.send(value);
            }
            0x832..=0x837 => {
                let entry = (msr - 0x832) as usize;
                if entry == TIMER && (low ^ self.lvt[TIMER]) & TIMER_MODE != 0 {
                    self.deadline = 0;
                }
                self.lvt[entry] = low & 0x0007_e7ff;
            }
            0x838 => self.initial_count = low,
            0x83e => self.divide = low & 0xb,
            0x83f if low <= 0xff => self.request(low as u8),
            _ => return Err(Refused),
        }
        Ok(())
    }

    /// An interrupt command. There is one CPU, so only a fixed interrupt that reaches itself does anything.
    fn send(&mut self, value: u64) {
        let itself = match value >> 18 & 3 {
            0 => {
                let target = (value >> 32) as u32;
                let logical = value & 1 << 11 != 0;
                target == u32::MAX || if logical { target >> 16 == 0 && target & 1 != 0 } else { target == 0 }
            }
            1 | 2 => true,
            _ => false,
        };
        if itself && value >> 8 & 7 == 0 {
            self.request(value as u8);
        }
    }

    /// Ask for an interrupt. Vectors below 16 do not exist.
    pub fn request(&mut self, vector: u8) {
        if vector >= 16 {
            self.requested.set(vector);
        }
    }

    /// The time the timer fires, in the guest's TSC, if it is running.
    pub fn deadline(&self) -> Option<u64> {
        (self.deadline != 0).then_some(self.deadline)
    }

    /// Fires the timer when its time has come.
    pub fn tick(&mut self, tsc: u64) {
        if self.deadline != 0 && tsc >= self.deadline {
            self.deadline = 0;
            if self.lvt[TIMER] & LVT_MASKED == 0 && self.spurious & SVR_ENABLED != 0 {
                self.request(self.lvt[TIMER] as u8);
            }
        }
    }

    fn processor_priority(&self) -> u8 {
        let service = self.in_service.highest().unwrap_or(0) & 0xf0;
        if self.task_priority & 0xf0 >= service { self.task_priority } else { service }
    }

    /// The vector to deliver next, if the priorities allow one now.
    pub fn pending(&self) -> Option<u8> {
        let vector = self.requested.highest()?;
        (self.spurious & SVR_ENABLED != 0 && vector & 0xf0 > self.processor_priority() & 0xf0).then_some(vector)
    }

    /// The CPU has taken `vector`.
    pub fn accept(&mut self, vector: u8) {
        self.requested.clear(vector);
        self.in_service.set(vector);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn enabled() -> LocalApic {
        let mut apic = LocalApic::new();
        apic.write(0x80f, 0x1ff).unwrap();
        apic
    }

    #[test]
    fn delivers_by_priority_and_waits_for_the_end() {
        let mut apic = enabled();
        apic.request(0x31);
        apic.request(0x52);
        assert_eq!(apic.pending(), Some(0x52));
        apic.accept(0x52);
        assert_eq!(apic.pending(), None);
        assert_eq!(apic.read(0x812), Ok(1 << 18));
        apic.request(0x61);
        assert_eq!(apic.pending(), Some(0x61));
        apic.accept(0x61);
        apic.write(0x80b, 0).unwrap();
        assert_eq!(apic.pending(), None);
        apic.write(0x80b, 0).unwrap();
        assert_eq!(apic.pending(), Some(0x31));
        apic.write(0x808, 0x30).unwrap();
        assert_eq!(apic.pending(), None);
    }

    #[test]
    fn the_timer_fires_once_in_deadline_mode_only() {
        let mut apic = enabled();
        apic.write(TSC_DEADLINE, 100).unwrap();
        assert_eq!(apic.deadline(), None);
        apic.write(0x832, u64::from(TIMER_DEADLINE | 0xec)).unwrap();
        apic.write(TSC_DEADLINE, 100).unwrap();
        apic.tick(99);
        assert_eq!((apic.pending(), apic.deadline()), (None, Some(100)));
        apic.tick(100);
        assert_eq!((apic.pending(), apic.deadline()), (Some(0xec), None));
        assert_eq!(apic.read(TSC_DEADLINE), Ok(0));
        apic.write(TSC_DEADLINE, 200).unwrap();
        apic.write(0x832, 0xec).unwrap();
        assert_eq!(apic.deadline(), None);
    }

    #[test]
    fn commands_reach_only_this_cpu() {
        for (command, arrives) in [
            (0x40, true),
            (0x40 | 1 << 32, false),
            (0x40 | 1 << 11 | 1 << 32, true),
            (0x40 | 1 << 18, true),
            (0x40 | 3 << 18, false),
            (0x40 | 5 << 8, false),
            (0x40 | 0xffff_ffff << 32, true),
        ] {
            let mut apic = enabled();
            apic.write(0x830, command).unwrap();
            assert_eq!(apic.pending().is_some(), arrives, "{command:#x}");
        }
    }

    #[test]
    fn no_access_can_panic() {
        let mut apic = enabled();
        for msr in (0..0x20).chain(0x6d0..0x6f0).chain(0x7f0..0x850) {
            for value in [0, 1, 15, 0xff, 0x1ff, u32::MAX as u64, 1 << 32, u64::MAX, BASE_VALUE] {
                let write = apic.write(msr, value);
                let read = apic.read(msr);
                assert!(LocalApic::owns(msr) || (write.is_err() && read.is_err()));
                apic.tick(u64::MAX);
                if let Some(vector) = apic.pending() {
                    apic.accept(vector);
                }
            }
        }
        assert_eq!(apic.write(APIC_BASE, 0xfee0_0900), Err(Refused));
        assert_eq!(apic.read(APIC_BASE), Ok(BASE_VALUE));
    }
}
