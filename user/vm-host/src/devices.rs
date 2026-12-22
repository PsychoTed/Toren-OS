// SPDX-License-Identifier: MIT OR Apache-2.0
//! The devices the guest finds: a serial port, a network card and an I/O APIC. Everything else answers as an empty bus does.

use super::ioapic::{self, IoApic};
use super::net::Net;
use super::uart::{self, Uart};
use super::virtio;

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
    pub net: Net,
}

/// Where Linux finds the network card, and its interrupt line. It is told on its command line ([`CARDS`]).
const NET: u64 = 0xd000_0000;
const NET_LINE: usize = 5;
pub const CARDS: &str = "virtio_mmio.device=0x200@0xd0000000:5";
/// The guest's end of the cable between it and Toren. Nobody else sees it.
const NET_ADDRESS: [u8; 6] = [2, 0, 0, 0, 0, 1];
const _: () = assert!(virtio::SIZE == 0x200 && NET == 0xd000_0000 && NET_LINE == 5);

/// The old timer chip's speaker channel. Linux counts it down to measure the clock, and gives up at once only
/// if it reads as finished.
const TIMER_CHANNEL_2: u16 = 0x42;

impl Devices {
    pub fn new() -> Self {
        Self {
            ioapic: IoApic::new(),
            uart: Uart::new(),
            net: Net::new(NET_ADDRESS),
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
            None => match Self::net_register(address) {
                Some(offset) => self.net.read(offset, width).into(),
                None => u64::MAX,
            },
        }
    }

    /// Answers `true` if the network card may have frames from the guest: [`Net::sent`].
    pub fn memory_write(&mut self, address: u64, width: usize, value: u64) -> bool {
        if let Some(offset) = Self::ioapic_register(address, width) {
            self.ioapic.write(offset, value as u32);
        } else if let Some(offset) = Self::net_register(address) {
            return self.net.write(offset, width, value as u32);
        }
        false
    }

    /// The interrupt to give the guest after the network card was used, if it has something to say. One
    /// too many does no harm.
    pub fn net_interrupt(&self) -> Option<u8> {
        self.net
            .interrupt()
            .then(|| self.ioapic.raise(NET_LINE))
            .flatten()
    }

    fn net_register(address: u64) -> Option<u64> {
        address
            .checked_sub(NET)
            .filter(|offset| *offset < virtio::SIZE)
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
    fn the_network_card_is_where_linux_is_told() {
        let (address, line) = CARDS
            .strip_prefix("virtio_mmio.device=0x200@0x")
            .and_then(|place| place.split_once(':'))
            .unwrap();
        let address = u64::from_str_radix(address, 16).unwrap();
        let line: u64 = line.parse().unwrap();
        let mut devices = Devices::new();
        // The input's vector: 0x41.
        devices.memory_write(ioapic::ADDRESS, 4, 0x10 + 2 * line);
        devices.memory_write(ioapic::ADDRESS + 0x10, 4, 0x41);
        assert_eq!(
            devices.memory_read(address, 4),
            u32::from_le_bytes(*b"virt").into()
        );
        assert_eq!(devices.net_interrupt(), None);
        crate::virtio::tests::start::<2>(
            |offset, value| {
                devices.memory_write(address + offset, 4, value.into());
            },
            0,
        );
        // A look at a queue in memory that is not there: the card stops, and says so.
        let nowhere = crate::memory::tests::Ram(Vec::new());
        assert_eq!(
            devices
                .net
                .sent(&mut { nowhere }, &mut [0; super::super::net::FRAME_MAX]),
            None
        );
        assert_eq!(devices.net_interrupt(), Some(0x41));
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
            NET,
            NET + 0x105,
            NET + virtio::SIZE,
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
