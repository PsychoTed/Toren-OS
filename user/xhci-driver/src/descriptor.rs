// SPDX-License-Identifier: MIT OR Apache-2.0

pub const DEVICE_DESCRIPTOR_SIZE: usize = 18;

pub fn ep0_max_packet(major: u8, speed: u32, advertised: Option<u8>) -> Option<u32> {
    match (major, speed, advertised) {
        (2, 1, Some(size @ (8 | 16 | 32 | 64))) => Some(u32::from(size)),
        (2, 1 | 2, None) | (2, 2, Some(8)) => Some(8),
        (2, 3, None | Some(64)) => Some(64),
        (3, 1..=15, None | Some(9)) => Some(512),
        _ => None,
    }
}

pub fn device_ids(descriptor: &[u8; DEVICE_DESCRIPTOR_SIZE]) -> Option<(u16, u16)> {
    (descriptor[0] == DEVICE_DESCRIPTOR_SIZE as u8 && descriptor[1] == 1).then(|| {
        (
            u16::from_le_bytes([descriptor[8], descriptor[9]]),
            u16::from_le_bytes([descriptor[10], descriptor[11]]),
        )
    })
}

pub const CONFIG_HEADER_SIZE: usize = 9;
pub const MAX_CONFIG_SIZE: usize = 1024;

pub fn configuration_length(bytes: &[u8]) -> Option<usize> {
    let header = bytes.get(..CONFIG_HEADER_SIZE)?;
    let total = usize::from(u16::from_le_bytes([header[2], header[3]]));
    (header[0] == CONFIG_HEADER_SIZE as u8
        && header[1] == 2
        && header[5] != 0
        && (CONFIG_HEADER_SIZE..=MAX_CONFIG_SIZE).contains(&total))
    .then_some(total)
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct InterruptIn {
    pub interface: u8,
    pub address: u8,
    pub max_packet: u16,
    pub interval: u8,
}

/// A HID interface to try in report protocol when the device has no boot
/// keyboard: its interrupt IN endpoint and report descriptor length.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct ReportInterface {
    pub endpoint: InterruptIn,
    pub report_length: u16,
}

pub const MAX_REPORT_INTERFACES: usize = 4;

#[derive(Debug, Eq, PartialEq)]
pub struct Configuration {
    pub value: u8,
    pub keyboards: u8,
    pub mice: u8,
    pub keyboard: Option<InterruptIn>,
    pub mouse: Option<InterruptIn>,
    /// HID interfaces (alternate 0) in descriptor order, boot or not.
    pub reports: [Option<ReportInterface>; MAX_REPORT_INTERFACES],
    /// HID interfaces past [`MAX_REPORT_INTERFACES`]: not tried, and the driver says so.
    pub reports_skipped: u8,
}

/// The report descriptor length a HID class descriptor (HID 1.11, 6.2.1)
/// lists, if it lists one.
fn report_descriptor_length(descriptor: &[u8]) -> Option<u16> {
    let count = usize::from(*descriptor.get(5)?);
    (0..count).find_map(|index| {
        let entry = descriptor.get(6 + index * 3..9 + index * 3)?;
        (entry[0] == 0x22).then(|| u16::from_le_bytes([entry[1], entry[2]]))
    })
}

/// Endpoint-context Interval is an exponent in microframes.
pub fn interrupt_parameters(major: u8, speed: u32, interval: u8, packet: u16) -> Option<(u8, u16)> {
    let packet = packet & 0x07ff;
    let (interval, max_packet) = match (major, speed, interval) {
        (2, 1 | 2, 1..=255) => {
            let interval = ((u32::from(interval) * 8).ilog2() as u8).clamp(3, 10);
            (interval, if speed == 2 { 8 } else { 64 })
        }
        (2, 3, 1..=16) | (3, 1..=15, 1..=16) => (interval - 1, 1024),
        _ => return None,
    };
    (packet <= max_packet).then_some((interval, packet))
}

struct Interface {
    number: u8,
    alternate: u8,
    declared: u8,
    found: usize,
}

pub fn configuration(
    bytes: &[u8],
    major: u8,
    speed: u32,
    mut warn_endpoint_count: impl FnMut(u8, u8, u8, usize),
) -> Option<Configuration> {
    if configuration_length(bytes)? != bytes.len() {
        return None;
    }
    let mut configuration = Configuration {
        value: bytes[5],
        keyboards: 0,
        mice: 0,
        keyboard: None,
        mouse: None,
        reports: [None; MAX_REPORT_INTERFACES],
        reports_skipped: 0,
    };
    let mut boot_interface = None;
    // (interface number, report descriptor length once its HID
    // descriptor is seen) for the current alternate-0 HID interface.
    let mut hid_interface: Option<(u8, Option<u16>)> = None;
    let mut current: Option<Interface> = None;
    let mut finish_interface = |interface: Interface| {
        if usize::from(interface.declared) != interface.found {
            warn_endpoint_count(
                interface.number,
                interface.alternate,
                interface.declared,
                interface.found,
            );
        }
    };
    let mut descriptors = &bytes[CONFIG_HEADER_SIZE..];
    while !descriptors.is_empty() {
        let length = usize::from(*descriptors.first()?);
        if length < 2 {
            return None;
        }
        let (descriptor, next) = descriptors.split_at_checked(length)?;
        match descriptor[1] {
            2 => return None,
            4 => {
                let interface = descriptor.get(..9)?;
                if let Some(previous) = current.replace(Interface {
                    number: interface[2],
                    alternate: interface[3],
                    declared: interface[4],
                    found: 0,
                }) {
                    finish_interface(previous);
                }
                boot_interface = (interface[3] == 0
                    && interface[5..7] == [3, 1]
                    && matches!(interface[7], 1 | 2))
                .then_some((interface[2], interface[7]));
                hid_interface =
                    (interface[3] == 0 && interface[5] == 3).then_some((interface[2], None));
            }
            0x21 => {
                if let Some((_, length @ None)) = hid_interface.as_mut() {
                    *length = report_descriptor_length(descriptor).filter(|n| *n != 0);
                }
            }
            5 => {
                let endpoint = descriptor.get(..7)?;
                current.as_mut()?.found += 1;
                let address = endpoint[2];
                let raw_packet = u16::from_le_bytes([endpoint[4], endpoint[5]]);
                let interrupt_in =
                    address & 0xf0 == 0x80 && address & 0x0f != 0 && endpoint[3] & 3 == 3;
                if let Some((interface, Some(report_length))) = hid_interface
                    && interrupt_in
                    && let Some((interval, packet)) =
                        interrupt_parameters(major, speed, endpoint[6], raw_packet)
                    && packet != 0
                {
                    if let Some(slot) = configuration.reports.iter_mut().find(|r| r.is_none()) {
                        *slot = Some(ReportInterface {
                            endpoint: InterruptIn {
                                interface,
                                address,
                                max_packet: packet,
                                interval,
                            },
                            report_length,
                        });
                    } else {
                        configuration.reports_skipped =
                            configuration.reports_skipped.saturating_add(1);
                    }
                    hid_interface = None;
                }
                if let Some((interface, protocol)) = boot_interface
                    && address & 0xf0 == 0x80
                    && address & 0x0f != 0
                    && endpoint[3] & 3 == 3
                    && let Some((interval, packet)) =
                        interrupt_parameters(major, speed, endpoint[6], raw_packet)
                    && packet >= if protocol == 1 { 8 } else { 3 }
                {
                    let entry = InterruptIn {
                        interface,
                        address,
                        max_packet: packet,
                        interval,
                    };
                    if protocol == 1 {
                        configuration.keyboards += 1;
                        configuration.keyboard.get_or_insert(entry);
                    } else {
                        configuration.mice += 1;
                        configuration.mouse.get_or_insert(entry);
                    }
                    // Count at most one endpoint per boot interface.
                    boot_interface = None;
                }
            }
            _ => {}
        }
        descriptors = next;
    }
    if let Some(previous) = current {
        finish_interface(previous);
    }
    Some(configuration)
}

/// The status change endpoint of a hub (class 9, USB 2.0 11.12.1): the
/// interrupt IN endpoint of its alternate-0 interface. `None` when the
/// configuration has no hub interface.
pub fn hub_endpoint(bytes: &[u8], major: u8, speed: u32) -> Option<InterruptIn> {
    if configuration_length(bytes)? != bytes.len() {
        return None;
    }
    let mut hub_interface = None;
    let mut descriptors = &bytes[CONFIG_HEADER_SIZE..];
    while !descriptors.is_empty() {
        let length = usize::from(*descriptors.first()?);
        if length < 2 {
            return None;
        }
        let (descriptor, next) = descriptors.split_at_checked(length)?;
        match descriptor[1] {
            4 => {
                let interface = descriptor.get(..9)?;
                hub_interface = (interface[3] == 0 && interface[5] == 9).then_some(interface[2]);
            }
            5 => {
                let endpoint = descriptor.get(..7)?;
                let address = endpoint[2];
                if let Some(interface) = hub_interface
                    && address & 0xf0 == 0x80
                    && address & 0x0f != 0
                    && endpoint[3] & 3 == 3
                    && let Some((interval, packet)) = interrupt_parameters(
                        major,
                        speed,
                        endpoint[6],
                        u16::from_le_bytes([endpoint[4], endpoint[5]]),
                    )
                    && packet != 0
                {
                    return Some(InterruptIn {
                        interface,
                        address,
                        max_packet: packet,
                        interval,
                    });
                }
            }
            _ => {}
        }
        descriptors = next;
    }
    None
}

pub fn short_packet_length(requested: usize, residual: u32) -> Option<usize> {
    (residual != 0).then_some(())?;
    requested.checked_sub(residual as usize)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn high_speed_configuration(bytes: &[u8]) -> Option<Configuration> {
        configuration(bytes, 2, 3, |_, _, _, _| {})
    }

    #[test]
    fn validates_device_descriptor_and_packet_sizes() {
        let mut descriptor = [0; DEVICE_DESCRIPTOR_SIZE];
        descriptor[..2].copy_from_slice(&[18, 1]);
        descriptor[8..12].copy_from_slice(&[0x27, 0x06, 0x01, 0xab]);
        assert_eq!(device_ids(&descriptor), Some((0x0627, 0xab01)));
        descriptor[1] = 2;
        assert_eq!(device_ids(&descriptor), None);
        assert_eq!(ep0_max_packet(2, 1, None), Some(8));
        assert_eq!(ep0_max_packet(2, 1, Some(32)), Some(32));
        assert_eq!(ep0_max_packet(2, 2, Some(64)), None);
        assert_eq!(ep0_max_packet(3, 4, Some(9)), Some(512));
        assert_eq!(ep0_max_packet(3, 4, Some(64)), None);
    }

    #[test]
    fn rejects_unbounded_and_truncated_configurations() {
        let mut bytes = [
            9, 2, 25, 0, 1, 1, 0, 0x80, 50, 9, 4, 0, 0, 1, 3, 1, 1, 0, 7, 5, 0x81, 3, 8, 0, 10,
        ];
        assert_eq!(
            high_speed_configuration(&bytes),
            Some(Configuration {
                value: 1,
                keyboards: 1,
                mice: 0,
                keyboard: Some(InterruptIn {
                    interface: 0,
                    address: 0x81,
                    max_packet: 8,
                    interval: 9
                }),
                mouse: None,
                reports: [None; MAX_REPORT_INTERFACES],
                reports_skipped: 0,
            })
        );
        assert_eq!(high_speed_configuration(&bytes[..24]), None);
        bytes[9] = 0;
        assert_eq!(high_speed_configuration(&bytes), None);
        bytes[3] = 0xff;
        assert_eq!(configuration_length(&bytes), None);
        bytes[2] = 0;
        bytes[3] = 4;
        assert_eq!(configuration_length(&bytes), Some(MAX_CONFIG_SIZE));
    }

    #[test]
    fn rejects_malformed_subdescriptors() {
        let base = [
            9, 2, 25, 0, 1, 1, 0, 0x80, 50, 9, 4, 0, 0, 1, 3, 1, 1, 0, 7, 5, 0x81, 3, 8, 0, 10,
        ];
        for (index, value) in [(9, 17), (9, 8), (18, 6), (10, 2)] {
            let mut bytes = base;
            bytes[index] = value;
            assert!(
                high_speed_configuration(&bytes).is_none(),
                "accepted byte {index}={value}"
            );
        }
    }

    #[test]
    fn boot_hid_requires_interrupt_in_on_the_same_default_interface() {
        let mut bytes = [
            9, 2, 41, 0, 2, 1, 0, 0x80, 50, 9, 4, 0, 0, 1, 3, 1, 1, 0, 7, 5, 0x01, 3, 8, 0, 10, 9,
            4, 1, 0, 1, 3, 1, 2, 0, 7, 5, 0x82, 3, 4, 0, 10,
        ];
        let cfg = high_speed_configuration(&bytes).unwrap();
        assert_eq!(cfg.keyboard, None);
        assert_eq!(cfg.mouse.unwrap().interface, 1);
        bytes[28] = 1; // Nondefault alternate setting of interface 1.
        assert_eq!(high_speed_configuration(&bytes).unwrap().mouse, None);
        bytes[28] = 0;
        bytes[37] = 2; // Bulk IN, not interrupt IN.
        assert_eq!(high_speed_configuration(&bytes).unwrap().mouse, None);
    }

    #[test]
    fn reports_endpoint_count_mismatch_and_keeps_boot_interfaces() {
        let bytes = [
            9, 2, 41, 0, 2, 1, 0, 0x80, 50, 9, 4, 3, 0, 0, 3, 1, 1, 0, 7, 5, 0x81, 3, 8, 0x10, 7,
            9, 4, 4, 0, 2, 3, 1, 2, 0, 7, 5, 0x82, 3, 4, 0, 7,
        ];
        let mut warnings = Vec::new();
        let cfg = configuration(&bytes, 2, 3, |i, alt, declared, found| {
            warnings.push((i, alt, declared, found))
        })
        .unwrap();
        assert_eq!(warnings, [(3, 0, 0, 1), (4, 0, 2, 1)]);
        assert_eq!(cfg.keyboard.unwrap().max_packet, 8);
        assert_eq!(cfg.mouse.unwrap().interval, 6);
    }

    /// Shape of the Surface Touch Cover 2 (045e:07a7) configuration: 84
    /// bytes, three HID interfaces without boot subclass, each with a HID
    /// descriptor and one interrupt IN endpoint (full speed).
    fn report_only_configuration() -> Vec<u8> {
        let mut bytes = vec![9, 2, 84, 0, 3, 1, 0, 0xa0, 50];
        for (interface, endpoint, length) in
            [(0u8, 0x81u8, 0x3fu8), (1, 0x82, 0xd1), (2, 0x83, 0x22)]
        {
            bytes.extend_from_slice(&[9, 4, interface, 0, 1, 3, 0, 0, 0]);
            bytes.extend_from_slice(&[9, 0x21, 0x11, 0x01, 0, 1, 0x22, length, 0x01]);
            bytes.extend_from_slice(&[7, 5, endpoint, 3, 64, 0, 1]);
        }
        bytes
    }

    #[test]
    fn hid_interfaces_past_the_limit_are_counted() {
        let mut bytes = vec![9, 2, 0, 0, 0, 1, 0, 0x80, 50];
        let interfaces = MAX_REPORT_INTERFACES as u8 + 2;
        for n in 0..interfaces {
            bytes.extend([9, 4, n, 0, 1, 3, 0, 0, 0]);
            bytes.extend([9, 0x21, 0x11, 1, 0, 1, 0x22, 64, 0]);
            bytes.extend([7, 5, 0x81 + n, 3, 8, 0, 4]);
        }
        let total = bytes.len() as u16;
        bytes[2..4].copy_from_slice(&total.to_le_bytes());
        bytes[4] = interfaces;
        let config = high_speed_configuration(&bytes).unwrap();
        assert!(config.reports.iter().all(Option::is_some));
        assert_eq!(config.reports_skipped, 2);
    }

    #[test]
    fn report_protocol_interfaces_are_listed_with_descriptor_lengths() {
        let bytes = report_only_configuration();
        assert_eq!(bytes.len(), 84);
        let cfg = configuration(&bytes, 2, 1, |_, _, _, _| {}).unwrap();
        assert_eq!((cfg.keyboards, cfg.mice), (0, 0));
        let lengths: Vec<_> = cfg
            .reports
            .iter()
            .flatten()
            .map(|r| r.report_length)
            .collect();
        assert_eq!(lengths, [0x13f, 0x1d1, 0x122]);
        let first = cfg.reports[0].unwrap().endpoint;
        assert_eq!(
            (
                first.interface,
                first.address,
                first.max_packet,
                first.interval
            ),
            (0, 0x81, 64, 3)
        );
        assert_eq!(cfg.reports[3], None);
    }

    #[test]
    fn hid_descriptor_without_report_entry_or_truncated_is_ignored() {
        let mut bytes = report_only_configuration();
        bytes[9 + 9 + 6] = 0x23; // Physical descriptor only.
        bytes[9 + 25 + 9 + 5] = 0; // No class descriptors listed.
        let cfg = configuration(&bytes, 2, 1, |_, _, _, _| {}).unwrap();
        assert_eq!(cfg.reports.iter().flatten().count(), 1);
        assert_eq!(cfg.reports[0].unwrap().endpoint.interface, 2);
        // bNumDescriptors larger than the descriptor holds.
        let mut bytes = report_only_configuration();
        bytes[9 + 9 + 5] = 9;
        let cfg = configuration(&bytes, 2, 1, |_, _, _, _| {}).unwrap();
        assert_eq!(cfg.reports[0].unwrap().report_length, 0x13f);
        bytes[9 + 9 + 6] = 0x23;
        let cfg = configuration(&bytes, 2, 1, |_, _, _, _| {}).unwrap();
        assert_eq!(cfg.reports.iter().flatten().count(), 2);
    }

    #[test]
    fn finds_the_hub_status_change_endpoint() {
        // QEMU usb-hub (full speed): interface 0 class 9, EP 1 IN, 1 byte, 255 ms.
        let hub = [
            9, 2, 25, 0, 1, 1, 0, 0xe0, 0, //
            9, 4, 0, 0, 1, 9, 0, 0, 0, //
            7, 5, 0x81, 3, 2, 0, 0xff,
        ];
        assert_eq!(
            hub_endpoint(&hub, 2, 1),
            Some(InterruptIn {
                interface: 0,
                address: 0x81,
                max_packet: 2,
                interval: 10,
            })
        );
        // High-speed hub, bInterval 12 (2^11 microframes).
        let mut hs = hub;
        hs[24] = 12;
        assert_eq!(hub_endpoint(&hs, 2, 3).map(|e| e.interval), Some(11));
        // Not a hub (HID class 3), or the endpoint is bulk.
        let mut hid = hub;
        hid[14] = 3;
        assert_eq!(hub_endpoint(&hid, 2, 1), None);
        let mut bulk = hub;
        bulk[21] = 2;
        assert_eq!(hub_endpoint(&bulk, 2, 1), None);
        // Truncated configuration.
        assert_eq!(hub_endpoint(&hub[..20], 2, 1), None);
    }

    #[test]
    fn converts_interrupt_parameters_by_speed() {
        assert_eq!(interrupt_parameters(2, 1, 1, 64), Some((3, 64)));
        assert_eq!(interrupt_parameters(2, 1, 3, 64), Some((4, 64)));
        assert_eq!(interrupt_parameters(2, 2, 255, 8), Some((10, 8)));
        assert_eq!(interrupt_parameters(2, 2, 1, 9), None);
        assert_eq!(interrupt_parameters(2, 1, 0, 64), None);
        assert_eq!(interrupt_parameters(2, 3, 1, 0x1400), Some((0, 1024)));
        assert_eq!(interrupt_parameters(2, 3, 16, 64), Some((15, 64)));
        assert_eq!(interrupt_parameters(2, 3, 17, 64), None);
        assert_eq!(interrupt_parameters(3, 4, 4, 64), Some((3, 64)));
        assert_eq!(interrupt_parameters(3, 4, 0, 64), None);
    }

    #[test]
    fn rejects_inconsistent_short_packet_residuals() {
        assert_eq!(short_packet_length(64, 46), Some(18));
        assert_eq!(short_packet_length(64, 64), Some(0));
        assert_eq!(short_packet_length(64, 65), None);
        assert_eq!(short_packet_length(64, 0), None);
    }
}

/// A USB mass-storage interface with the Bulk-Only Transport (class 8, SCSI transparent
/// command set 6, protocol 0x50): its bulk IN and OUT endpoints.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct BulkOnly {
    pub interface: u8,
    pub bulk_in: u8,
    pub in_packet: u16,
    pub bulk_out: u8,
    pub out_packet: u16,
}

/// The first Bulk-Only interface (alternate 0) of a configuration whose length
/// `configuration_length` accepted, with one bulk endpoint each way. UAS
/// (protocol 0x62) and other command sets are not used.
pub fn mass_storage(bytes: &[u8]) -> Option<BulkOnly> {
    if configuration_length(bytes)? != bytes.len() {
        return None;
    }
    let mut interface: Option<u8> = None;
    let (mut bulk_in, mut bulk_out) = (None, None);
    let mut descriptors = &bytes[CONFIG_HEADER_SIZE..];
    while !descriptors.is_empty() {
        let length = usize::from(*descriptors.first()?);
        if length < 2 {
            return None;
        }
        let (descriptor, next) = descriptors.split_at_checked(length)?;
        match descriptor[1] {
            4 => {
                if let (Some(number), Some(i), Some(o)) = (interface, bulk_in, bulk_out) {
                    return Some(found(number, i, o));
                }
                let d = descriptor.get(..9)?;
                interface = (d[3] == 0 && d[5..8] == [8, 6, 0x50]).then_some(d[2]);
                (bulk_in, bulk_out) = (None, None);
            }
            5 if interface.is_some() => {
                let e = descriptor.get(..7)?;
                let packet = u16::from_le_bytes([e[4], e[5]]) & 0x07ff;
                if e[3] & 3 == 2 && e[2] & 0x0f != 0 && packet != 0 {
                    let slot = if e[2] & 0x80 != 0 {
                        &mut bulk_in
                    } else {
                        &mut bulk_out
                    };
                    slot.get_or_insert((e[2], packet));
                }
            }
            _ => {}
        }
        descriptors = next;
    }
    fn found(interface: u8, i: (u8, u16), o: (u8, u16)) -> BulkOnly {
        BulkOnly {
            interface,
            bulk_in: i.0,
            in_packet: i.1,
            bulk_out: o.0,
            out_packet: o.1,
        }
    }
    Some(found(interface?, bulk_in?, bulk_out?))
}

#[cfg(test)]
mod mass_storage_tests {
    use super::*;

    /// A typical USB stick: one interface 8/6/0x50, bulk IN 0x81 and OUT 0x02, 512 bytes.
    const STICK: &[u8] = &[
        9, 2, 32, 0, 1, 1, 0, 0x80, 50, //
        9, 4, 0, 0, 2, 8, 6, 0x50, 0, //
        7, 5, 0x81, 2, 0, 2, 0, //
        7, 5, 0x02, 2, 0, 2, 0,
    ];

    #[test]
    fn finds_bulk_only() {
        assert_eq!(
            mass_storage(STICK),
            Some(BulkOnly {
                interface: 0,
                bulk_in: 0x81,
                in_packet: 512,
                bulk_out: 2,
                out_packet: 512
            })
        );
    }

    #[test]
    fn ignores_uas_and_missing_endpoints() {
        let mut uas = STICK.to_vec();
        uas[16] = 0x62;
        assert_eq!(mass_storage(&uas), None);
        let mut one = STICK[..25].to_vec();
        one[2] = 25;
        assert_eq!(mass_storage(&one), None);
    }
}
