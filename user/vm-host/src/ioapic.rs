// SPDX-License-Identifier: MIT OR Apache-2.0
//! The guest's I/O APIC: 24 inputs, edge triggered, for one CPU.

pub const ADDRESS: u64 = 0xfec0_0000;
pub const SIZE: u64 = 0x1000;
pub const INPUTS: usize = 24;
const MASKED: u64 = 1 << 16;
/// Delivery status and "accepted by the CPU" are the hardware's own.
const READ_ONLY: u64 = 1 << 12 | 1 << 14;

pub struct IoApic {
    selected: u8,
    entries: [u64; INPUTS],
}

impl IoApic {
    pub const fn new() -> Self {
        Self {
            selected: 0,
            entries: [MASKED; INPUTS],
        }
    }

    pub fn read(&self, offset: u64) -> u32 {
        match (offset, self.selected) {
            (0, register) => register.into(),
            (0x10, 0 | 2) => 0,
            (0x10, 1) => (INPUTS as u32 - 1) << 16 | 0x11,
            (0x10, register) => self.entry(register).map_or(u32::MAX, |(i, high)| {
                (self.entries[i] >> if high { 32 } else { 0 }) as u32
            }),
            _ => u32::MAX,
        }
    }

    pub fn write(&mut self, offset: u64, value: u32) {
        match offset {
            0 => self.selected = value as u8,
            0x10 => {
                if let Some((i, high)) = self.entry(self.selected) {
                    let entry = &mut self.entries[i];
                    *entry = if high {
                        *entry & 0xffff_ffff | u64::from(value) << 32
                    } else {
                        *entry & !0xffff_ffff | u64::from(value) & 0x1_ffff & !READ_ONLY
                    };
                }
            }
            _ => {}
        }
    }

    fn entry(&self, register: u8) -> Option<(usize, bool)> {
        let index = usize::from(register.checked_sub(0x10)?);
        (index / 2 < INPUTS).then_some((index / 2, index % 2 == 1))
    }

    /// Input `line` went up: the vector to give the CPU, unless the guest has masked it.
    pub fn raise(&self, line: usize) -> Option<u8> {
        let entry = *self.entries.get(line)?;
        // Fixed or lowest priority: the others (NMI, INIT and so on) are not offered.
        (entry & MASKED == 0 && entry >> 8 & 7 <= 1).then_some(entry as u8)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_programmed_input_gives_its_vector() {
        let mut apic = IoApic::new();
        assert_eq!(apic.raise(4), None);
        apic.write(0, 0x18);
        apic.write(0x10, 0x31);
        assert_eq!(apic.raise(4), Some(0x31));
        assert_eq!(apic.read(0x10), 0x31);
        apic.write(0x10, 0x1_0031);
        assert_eq!(apic.raise(4), None);
        apic.write(0x10, 0x431);
        assert_eq!(apic.raise(4), None);
        apic.write(0, 1);
        assert_eq!(apic.read(0x10), 0x17_0011);
    }

    #[test]
    fn no_access_can_panic() {
        let mut apic = IoApic::new();
        for register in 0..=0xffff {
            for offset in [0, 4, 0x10, 0x14, 0xfff, u64::MAX] {
                apic.write(0, register);
                apic.write(offset, u32::MAX);
                apic.read(offset);
            }
        }
        assert_eq!(apic.raise(INPUTS), None);
    }
}
