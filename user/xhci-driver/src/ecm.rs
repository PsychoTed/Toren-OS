// SPDX-License-Identifier: MIT OR Apache-2.0
//! USB network adapters that follow the standard: CDC Ethernet Control Model (USB CDC 1.2 and
//! the ECM 1.2 subclass). Only descriptors and requests; no frame is ever looked at here
//! (docs/NETWORK.md).

use crate::descriptor::{
    CONFIG_HEADER_SIZE, InterruptIn, configuration_length, interrupt_parameters,
};

/// Configurations looked through. Common adapters have the maker's own mode first and the
/// standard one second or third.
pub const MAX_CONFIGURATIONS: u8 = 4;

/// GET_DESCRIPTOR for a configuration (USB 2.0, 9.4.3).
pub fn get_configuration(index: u8) -> u64 {
    0x0200_0680 | (u64::from(index) << 16)
}

/// The languages a device has strings in, and one of its strings.
pub const GET_LANGUAGES: u64 = 0x0300_0680;
pub fn get_string(index: u8, language: u16) -> u64 {
    GET_LANGUAGES | (u64::from(index) << 16) | (u64::from(language) << 32)
}
pub const ENGLISH: u16 = 0x0409;

pub fn set_interface(interface: u8, alternate: u8) -> u64 {
    0x0b01 | (u64::from(alternate) << 16) | (u64::from(interface) << 32)
}

/// SET_ETHERNET_PACKET_FILTER: frames to this address and broadcasts.
pub fn set_packet_filter(control: u8) -> u64 {
    0x000c_4321 | (u64::from(control) << 32)
}

/// Ethernet header, and the smallest MTU `net-service` takes.
const HEADER: u16 = 14;
const MIN_SEGMENT: u16 = 576 + HEADER;

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct Ecm {
    pub configuration: u8,
    pub control: u8,
    pub data: u8,
    /// The data interface's setting that has the endpoints.
    pub alternate: u8,
    pub bulk_in: u8,
    pub in_packet: u16,
    pub bulk_out: u8,
    pub out_packet: u16,
    /// Reports whether the cable is in.
    pub notify: Option<InterruptIn>,
    /// The string that holds the MAC address.
    pub mac_string: u8,
    pub segment: u16,
}

impl Ecm {
    /// Bytes per IP packet.
    pub fn mtu(&self) -> u32 {
        u32::from(self.segment - HEADER).min(1500)
    }
}

#[derive(Default)]
struct Control {
    number: u8,
    data: Option<u8>,
    mac_string: u8,
    segment: u16,
    notify: Option<InterruptIn>,
}

/// The first ECM function of a configuration whose length `configuration_length` accepted.
pub fn ecm(bytes: &[u8], major: u8, speed: u32) -> Option<Ecm> {
    if configuration_length(bytes)? != bytes.len() {
        return None;
    }
    let mut control: Option<Control> = None;
    // The interface being read: its number, its setting, and whether it is the data interface.
    let mut current = (0, 0, false);
    let (mut bulk_in, mut bulk_out) = (None, None);
    let mut descriptors = &bytes[CONFIG_HEADER_SIZE..];
    while !descriptors.is_empty() {
        let length = usize::from(*descriptors.first()?);
        if length < 2 {
            return None;
        }
        let (d, next) = descriptors.split_at_checked(length)?;
        descriptors = next;
        match (d[1], &mut control) {
            (4, control) => {
                let d = d.get(..9)?;
                (bulk_in, bulk_out) = (None, None);
                if d[3] == 0 && d[5..7] == [2, 6] {
                    *control = Some(Control {
                        number: d[2],
                        ..Control::default()
                    });
                }
                let data = d[5] == 0x0a
                    && control
                        .as_ref()
                        .is_some_and(|control| control.data == Some(d[2]));
                current = (d[2], d[3], data);
            }
            // Class-specific: the union names the data interface, the Ethernet descriptor the
            // address.
            (0x24, Some(control)) if current.0 == control.number => match d.get(2) {
                Some(6) if d.len() >= 5 => control.data = Some(d[4]),
                Some(0x0f) if d.len() >= 13 => {
                    control.mac_string = d[3];
                    control.segment = u16::from_le_bytes([d[8], d[9]]);
                }
                _ => {}
            },
            (5, Some(control)) => {
                let d = d.get(..7)?;
                let (address, kind) = (d[2], d[3] & 3);
                let raw = u16::from_le_bytes([d[4], d[5]]);
                if address & 0x0f == 0 {
                    continue;
                }
                if current.0 == control.number && kind == 3 && address & 0x80 != 0 {
                    // A notification is 8 bytes, 16 with the speed.
                    control.notify = interrupt_parameters(major, speed, d[6], raw)
                        .filter(|(_, packet)| *packet >= 8)
                        .map(|(interval, max_packet)| InterruptIn {
                            interface: control.number,
                            address,
                            max_packet,
                            interval,
                        });
                } else if current.2 && kind == 2 && raw & 0x07ff != 0 {
                    let entry = if address & 0x80 != 0 {
                        &mut bulk_in
                    } else {
                        &mut bulk_out
                    };
                    entry.get_or_insert((address, raw & 0x07ff));
                }
                if let (Some(input), Some(output)) = (bulk_in, bulk_out)
                    && control.mac_string != 0
                    && control.segment >= MIN_SEGMENT
                {
                    return Some(Ecm {
                        configuration: bytes[5],
                        control: control.number,
                        data: current.0,
                        alternate: current.1,
                        bulk_in: input.0,
                        in_packet: input.1,
                        bulk_out: output.0,
                        out_packet: output.1,
                        notify: control.notify.filter(|n| n.address != input.0),
                        mac_string: control.mac_string,
                        segment: control.segment,
                    });
                }
            }
            _ => {}
        }
    }
    None
}

/// A string descriptor with an address: twelve hexadecimal digits in UTF-16.
pub const MAC_STRING_SIZE: usize = 2 + 12 * 2;

pub fn mac_address(string: &[u8]) -> Option<[u8; 6]> {
    let string: &[u8; MAC_STRING_SIZE] = string.try_into().ok()?;
    if string[..2] != [MAC_STRING_SIZE as u8, 3] {
        return None;
    }
    let mut mac = [0; 6];
    for (index, unit) in string[2..].as_chunks::<2>().0.iter().enumerate() {
        let digit = char::from_u32(u32::from(u16::from_le_bytes(*unit)))?;
        mac[index / 2] = mac[index / 2] << 4 | digit.to_digit(16)? as u8;
    }
    // A group address or none at all cannot be the sender of a frame.
    (mac[0] & 1 == 0 && mac != [0; 6]).then_some(mac)
}

/// A notification's first four bytes: `Some(up)` when it is NETWORK_CONNECTION.
pub fn connection(first: [u8; 4], length: usize) -> Option<bool> {
    (length >= 8 && first[..2] == [0xa1, 0]).then_some(first[2] != 0)
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The layout of QEMU's `usb-net`, with the packets of a high-speed adapter.
    const ADAPTER: &[u8] = &[
        9, 2, 80, 0, 2, 1, 7, 0xc0, 50, //
        9, 4, 0, 0, 1, 2, 6, 0, 0, //
        5, 0x24, 0, 0x10, 1, //
        5, 0x24, 6, 0, 1, //
        13, 0x24, 0x0f, 5, 0, 0, 0, 0, 0xea, 5, 0, 0, 0, //
        7, 5, 0x81, 3, 16, 0, 9, //
        9, 4, 1, 0, 0, 0x0a, 0, 0, 0, //
        9, 4, 1, 1, 2, 0x0a, 0, 0, 0, //
        7, 5, 0x82, 2, 0, 2, 0, //
        7, 5, 0x02, 2, 0, 2, 0,
    ];

    fn parse(bytes: &[u8]) -> Option<Ecm> {
        ecm(bytes, 2, 3)
    }

    #[test]
    fn finds_the_data_setting_that_has_endpoints() {
        let found = parse(ADAPTER).unwrap();
        assert_eq!(
            found,
            Ecm {
                configuration: 1,
                control: 0,
                data: 1,
                alternate: 1,
                bulk_in: 0x82,
                in_packet: 512,
                bulk_out: 2,
                out_packet: 512,
                notify: Some(InterruptIn {
                    interface: 0,
                    address: 0x81,
                    max_packet: 16,
                    interval: 8,
                }),
                mac_string: 5,
                segment: 1514,
            }
        );
        assert_eq!(found.mtu(), 1500);
    }

    #[test]
    fn damaged_and_foreign_descriptors_are_refused() {
        for end in 0..ADAPTER.len() {
            assert_eq!(parse(&ADAPTER[..end]), None);
        }
        let changed = |offset: usize, value: u8| {
            let mut bytes = ADAPTER.to_vec();
            bytes[offset] = value;
            parse(&bytes)
        };
        assert_eq!(changed(15, 2), None, "a modem is not a network adapter");
        assert_eq!(changed(27, 2), None, "the union names another interface");
        assert_eq!(changed(31, 0), None, "no address string");
        assert_eq!(changed(37, 1), None, "frames too short for IP");
        assert_eq!(changed(18, 0), None, "a descriptor of no length");
        assert_eq!(changed(43, 2).unwrap().notify, None);
        // Every single-byte change must end without a panic, and never give endpoint 0.
        for offset in 0..ADAPTER.len() {
            for value in 0..=255 {
                if let Some(found) = changed(offset, value) {
                    assert!(found.bulk_in & 0x8f > 0x80 && found.bulk_out & 0x8f != 0);
                    assert!(found.mtu() >= 576 && found.in_packet != 0 && found.out_packet != 0);
                }
            }
        }
    }

    #[test]
    fn reads_the_address_string() {
        let string = |text: &str| {
            let mut bytes = vec![2 + 2 * text.len() as u8, 3];
            bytes.extend(text.encode_utf16().flat_map(u16::to_le_bytes));
            bytes
        };
        assert_eq!(
            mac_address(&string("40a1B2c3D4e5")),
            Some([0x40, 0xa1, 0xb2, 0xc3, 0xd4, 0xe5])
        );
        for bad in [
            "",
            "40a1b2c3d4e",
            "40a1b2c3d4g5",
            "010203040506",
            "000000000000",
        ] {
            assert_eq!(mac_address(&string(bad)), None, "{bad}");
        }
    }

    #[test]
    fn requests_and_notifications() {
        // bmRequestType, bRequest, wValue, wIndex as in the setup packet.
        assert_eq!(
            get_configuration(1).to_le_bytes()[..6],
            [0x80, 6, 1, 2, 0, 0]
        );
        assert_eq!(
            get_string(5, ENGLISH).to_le_bytes()[..6],
            [0x80, 6, 5, 3, 9, 4]
        );
        assert_eq!(set_interface(1, 2).to_le_bytes()[..6], [1, 11, 2, 0, 1, 0]);
        assert_eq!(
            set_packet_filter(3).to_le_bytes()[..6],
            [0x21, 0x43, 0x0c, 0, 3, 0]
        );
        assert_eq!(connection([0xa1, 0, 1, 0], 8), Some(true));
        assert_eq!(connection([0xa1, 0, 0, 0], 8), Some(false));
        assert_eq!(connection([0xa1, 0x2a, 0, 0], 16), None);
        assert_eq!(connection([0xa1, 0, 1, 0], 4), None);
    }
}
