// SPDX-License-Identifier: MIT OR Apache-2.0
//! The devices the guest finds: a serial port and an I/O APIC. Everything else answers as an empty bus does.

use super::ioapic::{self, IoApic};
use super::uart::{self, Uart};

/// What an access led to.
#[derive(Debug, Default, PartialEq, Eq)]
pub struct Effect {
    /// The guest printed this byte.
    pub printed: Option<u8>,
    /// Give the guest this interrupt.
    pub vector: Option<u8>,
}

pub struct Devices {
    ioapic: IoApic,
    uart: Uart,
}

/// The old timer chip's speaker channel. Linux counts it down to measure the clock, and gives up at once only
/// if it reads as finished.
const TIMER_CHANNEL_2: u16 = 0x42;

impl Devices {
    pub const fn new() -> Self {
        Self {
            ioapic: IoApic::new(),
            uart: Uart::new(),
        }
    }

    fn uart_register(port: u16, width: usize) -> Option<u16> {
        port.checked_sub(uart::PORT)
            .filter(|register| *register < uart::PORTS && width == 1)
    }

    pub fn port_read(&mut self, port: u16, width: usize) -> u32 {
        match Self::uart_register(port, width) {
            Some(register) => self.uart.read(register).into(),
            None if port == TIMER_CHANNEL_2 => 0,
            None => u32::MAX,
        }
    }

    pub fn port_write(&mut self, port: u16, width: usize, value: u32) -> Effect {
        let Some(register) = Self::uart_register(port, width) else {
            return Effect::default();
        };
        let effect = self.uart.write(register, value as u8);
        Effect {
            printed: effect.sent,
            vector: effect
                .raise
                .then(|| self.ioapic.raise(uart::LINE))
                .flatten(),
        }
    }

    pub fn memory_read(&mut self, address: u64, width: usize) -> u64 {
        match Self::ioapic_register(address, width) {
            Some(offset) => self.ioapic.read(offset).into(),
            None => u64::MAX,
        }
    }

    pub fn memory_write(&mut self, address: u64, width: usize, value: u64) {
        if let Some(offset) = Self::ioapic_register(address, width) {
            self.ioapic.write(offset, value as u32);
        }
    }

    fn ioapic_register(address: u64, width: usize) -> Option<u64> {
        address
            .checked_sub(ioapic::ADDRESS)
            .filter(|offset| *offset < ioapic::SIZE && width == 4)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn printing_raises_the_programmed_interrupt() {
        let mut devices = Devices::new();
        // Input 4 of the I/O APIC gives vector 0x30.
        devices.memory_write(ioapic::ADDRESS, 4, 0x18);
        devices.memory_write(ioapic::ADDRESS + 0x10, 4, 0x30);
        assert_eq!(devices.memory_read(ioapic::ADDRESS + 0x10, 4), 0x30);
        assert_eq!(
            devices.port_write(uart::PORT, 1, 0x141),
            Effect {
                printed: Some(b'A'),
                vector: None
            }
        );
        // "Ready to send" enabled.
        assert_eq!(devices.port_write(uart::PORT + 1, 1, 2).vector, Some(0x30));
        assert_eq!(
            devices.port_write(uart::PORT, 1, b'B'.into()),
            Effect {
                printed: Some(b'B'),
                vector: Some(0x30)
            }
        );
    }

    #[test]
    fn nothing_is_where_there_is_no_device() {
        let mut devices = Devices::new();
        assert_eq!(devices.port_read(0xcf8, 4), u32::MAX);
        assert_eq!(devices.port_read(TIMER_CHANNEL_2, 1), 0);
        assert_eq!(devices.memory_read(0xfee0_0000, 4), u64::MAX);
        assert_eq!(devices.port_write(0x80, 1, 0), Effect::default());
        for address in [
            0,
            ioapic::ADDRESS - 1,
            ioapic::ADDRESS + ioapic::SIZE,
            u64::MAX,
        ] {
            for width in 0..9 {
                devices.memory_write(address, width, u64::MAX);
                devices.memory_read(address, width);
            }
        }
        for port in 0..=u16::MAX {
            for width in [1, 2, 4] {
                devices.port_read(port, width);
                devices.port_write(port, width, u32::MAX);
            }
        }
    }
}
