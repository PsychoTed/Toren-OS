// SPDX-License-Identifier: MIT OR Apache-2.0
//! The devices the guest finds: a serial port, a network card, a pipe for a USB device, one for the Wi-Fi network's name and password,
//! one for firmware, one for sound, one for graphics, memory that comes and goes, and an I/O APIC. Everything else answers as an empty bus does.

use super::growth::Growth;
use super::ioapic::{self, IoApic};
use super::net::Net;
use super::pci::{Passed, Pci};
use super::port::Port;
use super::uart::{self, Uart};
use super::virtio;

/// What an access led to.
#[derive(Debug, Default, PartialEq, Eq)]
pub struct Effect {
    /// The guest printed this byte.
    pub printed: Option<u8>,
    /// Give the guest this interrupt.
    pub vector: Option<u8>,
    /// A real card has to get this write too.
    pub passed: Option<Passed>,
}

pub struct Devices {
    ioapic: IoApic,
    uart: Uart,
    pub net: Net,
    pub pci: Pci,
    pub usb: Port,
    pub wifi: Port,
    pub firmware: Port,
    pub sound: Port,
    pub graphics: Port,
    pub growth: Growth,
}

/// Where Linux finds the network card and the pipes, and their interrupt lines. It is told on its command line
/// ([`CARDS`]).
const NET: u64 = 0xd000_0000;
const NET_LINE: usize = 5;
const USB: u64 = 0xd000_1000;
const USB_LINE: usize = 6;
const WIFI: u64 = 0xd000_2000;
const WIFI_LINE: usize = 7;
const FIRMWARE: u64 = 0xd000_3000;
const FIRMWARE_LINE: usize = 8;
const SOUND: u64 = 0xd000_4000;
const SOUND_LINE: usize = 9;
const GRAPHICS: u64 = 0xd000_5000;
const GRAPHICS_LINE: usize = 10;
const GROWTH: u64 = 0xd000_6000;
const GROWTH_LINE: usize = 11;
/// What the network guest is told of, and what the sound guest and the graphics guest are.
pub const CARDS: &str = "virtio_mmio.device=0x200@0xd0000000:5 \
    virtio_mmio.device=0x200@0xd0001000:6 virtio_mmio.device=0x200@0xd0002000:7 \
    virtio_mmio.device=0x200@0xd0003000:8";
pub const SOUND_CARDS: &str = "virtio_mmio.device=0x200@0xd0004000:9";
pub const GRAPHICS_CARDS: &str =
    "virtio_mmio.device=0x200@0xd0005000:10 virtio_mmio.device=0x200@0xd0006000:11";
/// A card that is lent has its registers below this, or from [`FREE`] to the I/O APIC.
#[cfg(target_os = "none")]
pub const FIRST: u64 = NET;
/// The first address above them.
pub const FREE: u64 = 0xe000_0000;
/// The guest's end of the cable between it and Toren. Nobody else sees it.
const NET_ADDRESS: [u8; 6] = [2, 0, 0, 0, 0, 1];
const _: () = assert!(virtio::SIZE == 0x200 && NET == 0xd000_0000 && NET_LINE == 5);
const _: () = assert!(GROWTH + virtio::SIZE <= FREE && FREE < ioapic::ADDRESS);

/// The old timer chip's speaker channel. Linux counts it down to measure the clock, and gives up at once only
/// if it reads as finished.
const TIMER_CHANNEL_2: u16 = 0x42;
/// The old clock's data. As ones it says that it is being set, and Linux asks again for up to 8 seconds. As zeros it
/// gives a date without a meaning, which nothing in the guest uses.
const CLOCK_DATA: u16 = 0x71;

impl Devices {
    pub fn new() -> Self {
        Self {
            ioapic: IoApic::new(),
            uart: Uart::new(),
            net: Net::new(NET_ADDRESS),
            pci: Pci::new(),
            usb: Port::new("usb"),
            wifi: Port::new("wifi"),
            firmware: Port::new("firmware"),
            sound: Port::new("sound"),
            graphics: Port::new("graphics"),
            growth: Growth::new(),
        }
    }

    fn uart_register(port: u16, width: usize) -> Option<u16> {
        port.checked_sub(uart::PORT)
            .filter(|register| *register < uart::PORTS && width == 1)
    }

    pub fn port_read(&mut self, port: u16, width: usize) -> u32 {
        match Self::uart_register(port, width) {
            Some(register) => self.uart.read(register).into(),
            None if self.pci.owns(port) => self.pci.read(port, width),
            None if matches!(port, TIMER_CHANNEL_2 | CLOCK_DATA) => 0,
            None => u32::MAX,
        }
    }

    pub fn port_write(&mut self, port: u16, width: usize, value: u32) -> Effect {
        let Some(register) = Self::uart_register(port, width) else {
            let passed = if self.pci.owns(port) {
                self.pci.write(port, width, value)
            } else {
                None
            };
            return Effect {
                passed,
                ..Effect::default()
            };
        };
        let effect = self.uart.write(register, value as u8);
        Effect {
            printed: effect.sent,
            vector: effect
                .raise
                .then(|| self.ioapic.raise(uart::LINE))
                .flatten(),
            passed: None,
        }
    }

    pub fn memory_read(&mut self, address: u64, width: usize) -> u64 {
        match Self::ioapic_register(address, width) {
            Some(offset) => self.ioapic.read(offset).into(),
            None => {
                if let Some(offset) = Self::card(NET, address) {
                    self.net.read(offset, width).into()
                } else if let Some(offset) = Self::card(USB, address) {
                    self.usb.read(offset, width).into()
                } else if let Some(offset) = Self::card(WIFI, address) {
                    self.wifi.read(offset, width).into()
                } else if let Some(offset) = Self::card(FIRMWARE, address) {
                    self.firmware.read(offset, width).into()
                } else if let Some(offset) = Self::card(SOUND, address) {
                    self.sound.read(offset, width).into()
                } else if let Some(offset) = Self::card(GRAPHICS, address) {
                    self.graphics.read(offset, width).into()
                } else if let Some(offset) = Self::card(GROWTH, address) {
                    self.growth.read(offset, width).into()
                } else {
                    self.pci.memory_read(address, width).unwrap_or(u64::MAX)
                }
            }
        }
    }

    /// Answers `true` if the guest wants something of the network card or a pipe.
    pub fn memory_write(&mut self, address: u64, width: usize, value: u64) -> bool {
        if let Some(offset) = Self::ioapic_register(address, width) {
            self.ioapic.write(offset, value as u32);
        } else if let Some(offset) = Self::card(NET, address) {
            return self.net.write(offset, width, value as u32);
        } else if let Some(offset) = Self::card(USB, address) {
            return self.usb.write(offset, width, value as u32);
        } else if let Some(offset) = Self::card(WIFI, address) {
            return self.wifi.write(offset, width, value as u32);
        } else if let Some(offset) = Self::card(FIRMWARE, address) {
            return self.firmware.write(offset, width, value as u32);
        } else if let Some(offset) = Self::card(SOUND, address) {
            return self.sound.write(offset, width, value as u32);
        } else if let Some(offset) = Self::card(GRAPHICS, address) {
            return self.graphics.write(offset, width, value as u32);
        } else if let Some(offset) = Self::card(GROWTH, address) {
            return self.growth.write(offset, width, value as u32);
        }
        false
    }

    /// The interrupts to give the guest after a card was used, if they have something to say. One too many does no
    /// harm.
    pub fn interrupts(&self) -> impl Iterator<Item = u8> {
        [
            (self.net.interrupt(), NET_LINE),
            (self.usb.interrupt(), USB_LINE),
            (self.wifi.interrupt(), WIFI_LINE),
            (self.firmware.interrupt(), FIRMWARE_LINE),
            (self.sound.interrupt(), SOUND_LINE),
            (self.graphics.interrupt(), GRAPHICS_LINE),
            (self.growth.interrupt(), GROWTH_LINE),
        ]
        .into_iter()
        .filter_map(|(news, line)| news.then(|| self.ioapic.raise(line)).flatten())
    }

    fn card(at: u64, address: u64) -> Option<u64> {
        address
            .checked_sub(at)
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
                vector: None,
                passed: None,
            }
        );
        // "Ready to send" enabled.
        assert_eq!(devices.port_write(uart::PORT + 1, 1, 2).vector, Some(0x30));
        assert_eq!(
            devices.port_write(uart::PORT, 1, b'B'.into()),
            Effect {
                printed: Some(b'B'),
                vector: Some(0x30),
                passed: None,
            }
        );
    }

    #[test]
    fn the_cards_are_where_linux_is_told() {
        let cards = CARDS
            .split(' ')
            .chain([SOUND_CARDS])
            .chain(GRAPHICS_CARDS.split(' '));
        for (card, queues) in cards.zip([2, 6, 6, 6, 6, 6, 1]) {
            let (address, line) = card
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
            assert_eq!(devices.interrupts().count(), 0);
            let mut write = |offset, value: u32| {
                devices.memory_write(address + offset, 4, value.into());
            };
            // A look at a queue in memory that is not there: the card stops, and says so.
            let mut nowhere = crate::memory::tests::Ram(Vec::new());
            if queues == 1 {
                crate::virtio::tests::start::<1>(&mut write, 0);
                devices.growth.answer(&mut nowhere);
            } else if queues == 2 {
                crate::virtio::tests::start::<2>(&mut write, 0);
                let frame = &mut [0; super::super::net::FRAME_MAX];
                assert_eq!(devices.net.sent(&mut nowhere, frame), None);
            } else {
                crate::virtio::tests::start::<6>(&mut write, 2);
                devices.usb.control(&mut nowhere);
                devices.wifi.control(&mut nowhere);
                devices.firmware.control(&mut nowhere);
                devices.sound.control(&mut nowhere);
                devices.graphics.control(&mut nowhere);
            }
            assert_eq!(devices.interrupts().collect::<Vec<_>>(), [0x41]);
        }
    }

    #[test]
    fn nothing_is_where_there_is_no_device() {
        let mut devices = Devices::new();
        assert_eq!(devices.port_read(0xcf8, 4), u32::MAX);
        assert_eq!(devices.port_read(TIMER_CHANNEL_2, 1), 0);
        assert_eq!(devices.port_read(CLOCK_DATA, 1), 0);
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
