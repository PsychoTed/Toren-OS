// SPDX-License-Identifier: MIT OR Apache-2.0
const SET_BOOT_PROTOCOL: u64 = 0x0b21;
const GET_PROTOCOL: u64 = 0x03a1;
const SETUP_STAGE: u32 = 2;
const DATA_STAGE: u32 = 3;
const STATUS_STAGE: u32 = 4;
const IOC: u32 = 1 << 5;
const IDT: u32 = 1 << 6;
const ISP: u32 = 1 << 2;
const IN: u32 = 1 << 16;

pub const SET_IDLE_ZERO: u64 = 0x0a21;
/// GET_DESCRIPTOR(Report) to an interface: bmRequestType 0x81, wValue 0x2200.
pub const GET_REPORT_DESCRIPTOR: u64 = 0x2200_0681;

pub fn context(interval: u8, packet: u16, ring: u64) -> [u32; 5] {
    let packet = u32::from(packet);
    // Interrupt IN, three retries, one packet per service interval.
    [
        u32::from(interval) << 16,
        (packet << 16) | (7 << 3) | (3 << 1),
        ring as u32 | 1,
        (ring >> 32) as u32,
        (packet << 16) | packet,
    ]
}

type Stage = (u64, u32, u32);

pub fn stages(setup: u64, length: usize, data: u64) -> [Option<Stage>; 3] {
    let request = ((length as u64) << 48) | setup;
    // The status stage goes the other way than the data.
    let (trt, data_flags, direction) = match (length, setup & 0x80 != 0) {
        (0, _) => (0, 0, IN),
        (_, true) => (3 << 16, IN | ISP, 0),
        (_, false) => (2 << 16, 0, IN),
    };

    [
        Some((request, 8, (SETUP_STAGE << 10) | IDT | trt)),
        (length != 0).then_some((data, length as u32, (DATA_STAGE << 10) | data_flags)),
        Some((0, 0, (STATUS_STAGE << 10) | IOC | direction)),
    ]
}

#[derive(Debug, PartialEq, Eq)]
pub enum Mode {
    Skip,
    Unverified,
    Verified,
}

/// None from control means a recovered STALL. Transport failures still
/// abort this slot because EP0 may no longer be safe to reuse.
pub fn activate(
    keyboard: bool,
    interface: u8,
    mut control: impl FnMut(u64, &mut [u8]) -> Result<Option<usize>, &'static str>,
) -> Result<(Mode, Option<bool>), &'static str> {
    let index = u64::from(interface) << 32;
    if control(SET_BOOT_PROTOCOL | index, &mut [])?.is_none() {
        return Ok((Mode::Skip, None));
    }
    let mut protocol = [0xff];
    let mode = match control(GET_PROTOCOL | index, &mut protocol)? {
        None => Mode::Unverified,
        Some(1) if protocol == [0] => Mode::Verified,
        _ => return Ok((Mode::Skip, None)),
    };
    let idle = if keyboard {
        Some(control(SET_IDLE_ZERO | index, &mut [])?.is_some())
    } else {
        None
    };
    Ok((mode, idle))
}

pub fn context_entries(add: u32) -> u32 {
    (u32::BITS - add.leading_zeros()).saturating_sub(1).max(1)
}

pub fn owns_control_trb(pointer: u64, setup: u64, data: Option<u64>, status: u64) -> bool {
    pointer == setup || data == Some(pointer) || pointer == status
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct KeyboardReport {
    pub modifiers: u8,
    pub keys: [u8; 6],
}

pub fn keyboard_report(bytes: [u8; 8]) -> Option<KeyboardReport> {
    let [modifiers, _, a, b, c, d, e, f] = bytes;
    let keys = [a, b, c, d, e, f];
    // The HID error usages invalidate the entire key array.
    (!keys.iter().any(|key| (1..=3).contains(key))).then_some(KeyboardReport { modifiers, keys })
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct MouseReport {
    pub buttons: u8,
    pub x: i8,
    pub y: i8,
}

pub fn mouse_report(bytes: [u8; 3]) -> MouseReport {
    MouseReport {
        buttons: bytes[0] & 7,
        x: bytes[1] as i8,
        y: bytes[2] as i8,
    }
}

pub fn interrupt_length(packet: usize, residual: u32) -> Option<usize> {
    packet.checked_sub(residual as usize)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn report_descriptor_request_is_standard_get_descriptor_to_interface() {
        let [request_type, request, index, kind, ..] = GET_REPORT_DESCRIPTOR.to_le_bytes();
        // bmRequestType IN|standard|interface, GET_DESCRIPTOR, Report (0x22) index 0.
        assert_eq!([request_type, request, index, kind], [0x81, 6, 0, 0x22]);
        let [first, ..] = stages(GET_REPORT_DESCRIPTOR | (2 << 32), 300, 0);
        let (setup, _, _) = first.unwrap();
        assert_eq!(setup.to_le_bytes(), [0x81, 6, 0, 0x22, 2, 0, 0x2c, 0x01]);
    }

    #[test]
    fn boot_reports_reject_keyboard_errors_and_keep_signed_mouse_motion() {
        for error in 1..=3 {
            assert_eq!(keyboard_report([2, 0, 4, error, 0, 0, 0, 0]), None);
        }
        assert_eq!(
            keyboard_report([2, 0, 4, 0, 0, 0, 0, 0]),
            Some(KeyboardReport {
                modifiers: 2,
                keys: [4, 0, 0, 0, 0, 0]
            })
        );
        assert_eq!(
            mouse_report([0xf9, 0xfd, 4]),
            MouseReport {
                buttons: 1,
                x: -3,
                y: 4
            }
        );
    }

    #[test]
    fn interrupt_residual_is_bounded_by_the_buffer() {
        assert_eq!(interrupt_length(8, 0), Some(8));
        assert_eq!(interrupt_length(8, 3), Some(5));
        assert_eq!(interrupt_length(8, 9), None);
    }

    #[test]
    fn slot_without_interrupt_endpoints_retains_ep0() {
        assert_eq!(context_entries(1), 1);
        assert_eq!(context_entries(1 | (1 << 3)), 3);
        assert_eq!(context_entries(1 | (1 << 31)), 31);
    }

    #[test]
    fn stall_on_data_trb_belongs_to_pending_in_request() {
        // Setup sits before the link and the remaining stages wrap to slot zero.
        assert!(owns_control_trb(0x1000, 0x10e0, Some(0x1000), 0x1010));
        assert!(!owns_control_trb(0x1000, 0x10e0, None, 0x1010));
        assert!(!owns_control_trb(0x10f0, 0x10e0, Some(0x1000), 0x1010));
    }

    #[test]
    fn interrupt_context_preserves_high_address_and_sets_dcs() {
        assert_eq!(
            context(6, 8, 0x1_0000_0e00),
            [6 << 16, 0x8003e, 0xe01, 1, 0x80008]
        );
    }

    #[test]
    fn no_data_has_only_setup_and_in_status() {
        assert_eq!(
            stages(0x0003_0000_0a21, 0, 0),
            [
                Some((0x0003_0000_0a21, 8, 0x840)),
                None,
                Some((0, 0, 0x11020))
            ]
        );
    }

    #[test]
    fn data_to_the_device_has_its_own_directions() {
        let [setup, data, status] = stages(0x0000_0000_05c0, 4, 0x1000);
        assert_eq!(setup.unwrap().2, 0x30840);
        assert_eq!(data, Some((0x1000, 4, 0x10c04)));
        assert_eq!(status.unwrap().2, 0x1020);
        let [setup, data, status] = stages(0x0000_0000_0540, 4, 0x1000);
        assert_eq!(setup, Some((0x0004_0000_0000_0540, 8, 0x20840)));
        assert_eq!(data, Some((0x1000, 4, 0xc00)));
        assert_eq!(status.unwrap().2, 0x11020);
    }

    #[test]
    fn recovered_stalls_are_request_specific() {
        for (stall, expected) in [(0, Mode::Skip), (1, Mode::Unverified), (2, Mode::Verified)] {
            let mut calls = vec![];
            let result = activate(true, 3, |request, buf| {
                calls.push(request);
                buf.fill(0);
                Ok((calls.len() != stall + 1).then_some(buf.len()))
            })
            .unwrap();
            assert_eq!(
                result,
                (expected, if stall == 0 { None } else { Some(stall != 2) })
            );
            assert_eq!(
                calls,
                [0x3_0000_0b21, 0x3_0000_03a1, 0x3_0000_0a21][..if stall == 0 { 1 } else { 3 }]
            );
        }
        assert!(activate(false, 0, |_, _| Err("reset failed")).is_err());
    }
}
