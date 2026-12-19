// SPDX-License-Identifier: MIT OR Apache-2.0
//! The ACPI query protocol, between `acpi-server` and the drivers that need firmware
//! facts it found (ADR-0035). Today one question: "which HID-over-I2C devices hang off the
//! I2C controller at PCI device D, function F of the root bus, and how is that controller
//! timed?", asked by `i2c-hid-driver` (issue #334).
//!
//! The kernel gives `acpi-server` the receive side of one endpoint (`acpi`) and the number
//! of drivers it started with the send side; the server answers that many questions after
//! its scan, then exits. Every value comes from firmware AML: the driver treats the answer
//! as untrusted input (bounds-checked here, plausibility-checked in the driver).
//!
//! Request (8 bytes): `TI2Q`, version, PCI device, PCI function, 0.
//! Reply: a 32-byte header, then [`DEVICE_BYTES`] per device (at most [`MAX_DEVICES`]):
//!
//! | header offset | field |
//! |---|---|
//! | 0 | `TI2R` |
//! | 4 | version |
//! | 5 | device count |
//! | 6 | 1 if a controller with that `_ADR` was found |
//! | 8 | 4 x (HCNT, LCNT, SDA hold) as `u16`: `SSCN`, `FMCN`, `FPCN`, `HSCN`; HCNT 0 = none |
//!
//! | device offset | field |
//! |---|---|
//! | 0 | 7- or 10-bit address (`u16`) |
//! | 2 | flags ([`TEN_BIT`] ...) |
//! | 4 | bus speed in Hz (`u32`) |
//! | 8 | HID descriptor register (`u16`, from `_DSM` function 1) |
//! | 12 | interrupt (GSI, `u32`) |
//! | 16 | `_HID`, ASCII, zero-padded (8 bytes) |

pub const VERSION: u8 = 1;
pub const REQUEST_BYTES: usize = 8;
pub const HEADER_BYTES: usize = 32;
pub const DEVICE_BYTES: usize = 32;
pub const MAX_DEVICES: usize = 8;
pub const MAX_REPLY: usize = HEADER_BYTES + MAX_DEVICES * DEVICE_BYTES;

/// 10-bit addressing.
pub const TEN_BIT: u8 = 1;
/// `_STA` says present and enabled (or there is no `_STA`).
pub const PRESENT: u8 = 1 << 1;
/// `hid_descriptor` came from `_DSM`.
pub const DESCRIPTOR_KNOWN: u8 = 1 << 2;
/// `gsi` is valid.
pub const HAS_IRQ: u8 = 1 << 3;
/// The interrupt is level-triggered.
pub const IRQ_LEVEL: u8 = 1 << 4;
/// The interrupt is active-low.
pub const IRQ_ACTIVE_LOW: u8 = 1 << 5;
/// The device interrupts through a GPIO pin (`GpioInt`), not a GSI.
pub const GPIO_IRQ: u8 = 1 << 6;

/// One `SSCN`/`FMCN`/... package: SCL high count, low count, SDA hold (controller clocks).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Timing {
    pub hcnt: u16,
    pub lcnt: u16,
    pub hold: u16,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct I2cHid {
    pub address: u16,
    pub flags: u8,
    pub speed: u32,
    pub hid_descriptor: u16,
    pub gsi: u32,
    pub hid: [u8; 8],
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Answer {
    pub controller_found: bool,
    pub timings: [Option<Timing>; 4],
    pub count: usize,
    pub devices: [I2cHid; MAX_DEVICES],
}

impl Answer {
    pub fn devices(&self) -> &[I2cHid] {
        &self.devices[..self.count]
    }
}

pub fn encode_request(device: u8, function: u8) -> [u8; REQUEST_BYTES] {
    [b'T', b'I', b'2', b'Q', VERSION, device, function, 0]
}

/// `(device, function)` of a well-formed request.
pub fn decode_request(bytes: &[u8]) -> Option<(u8, u8)> {
    match bytes {
        [b'T', b'I', b'2', b'Q', VERSION, device, function, 0] if *device < 32 && *function < 8 => {
            Some((*device, *function))
        }
        _ => None,
    }
}

fn put16(out: &mut [u8], at: usize, value: u16) {
    out[at..at + 2].copy_from_slice(&value.to_le_bytes());
}

fn get16(bytes: &[u8], at: usize) -> u16 {
    u16::from_le_bytes([bytes[at], bytes[at + 1]])
}

/// The reply's length in `out` (which must hold [`MAX_REPLY`] bytes).
pub fn encode_reply(answer: &Answer, out: &mut [u8; MAX_REPLY]) -> usize {
    out.fill(0);
    out[..4].copy_from_slice(b"TI2R");
    out[4] = VERSION;
    let count = answer.count.min(MAX_DEVICES);
    out[5] = count as u8;
    out[6] = u8::from(answer.controller_found);
    for (index, timing) in answer.timings.iter().enumerate() {
        let timing = timing.unwrap_or_default();
        let at = 8 + index * 6;
        put16(out, at, timing.hcnt);
        put16(out, at + 2, timing.lcnt);
        put16(out, at + 4, timing.hold);
    }
    for (index, device) in answer.devices[..count].iter().enumerate() {
        let at = HEADER_BYTES + index * DEVICE_BYTES;
        put16(out, at, device.address);
        out[at + 2] = device.flags;
        out[at + 4..at + 8].copy_from_slice(&device.speed.to_le_bytes());
        put16(out, at + 8, device.hid_descriptor);
        out[at + 12..at + 16].copy_from_slice(&device.gsi.to_le_bytes());
        out[at + 16..at + 24].copy_from_slice(&device.hid);
    }
    HEADER_BYTES + count * DEVICE_BYTES
}

pub fn decode_reply(bytes: &[u8]) -> Option<Answer> {
    if bytes.len() < HEADER_BYTES || &bytes[..4] != b"TI2R" || bytes[4] != VERSION {
        return None;
    }
    let count = usize::from(bytes[5]);
    if count > MAX_DEVICES || bytes.len() != HEADER_BYTES + count * DEVICE_BYTES {
        return None;
    }
    let mut answer = Answer {
        controller_found: bytes[6] == 1,
        count,
        ..Answer::default()
    };
    for (index, timing) in answer.timings.iter_mut().enumerate() {
        let at = 8 + index * 6;
        let value = Timing {
            hcnt: get16(bytes, at),
            lcnt: get16(bytes, at + 2),
            hold: get16(bytes, at + 4),
        };
        *timing = (value.hcnt != 0).then_some(value);
    }
    for (index, device) in answer.devices[..count].iter_mut().enumerate() {
        let at = HEADER_BYTES + index * DEVICE_BYTES;
        *device = I2cHid {
            address: get16(bytes, at),
            flags: bytes[at + 2],
            speed: u32::from_le_bytes(bytes[at + 4..at + 8].try_into().ok()?),
            hid_descriptor: get16(bytes, at + 8),
            gsi: u32::from_le_bytes(bytes[at + 12..at + 16].try_into().ok()?),
            hid: bytes[at + 16..at + 24].try_into().ok()?,
        };
    }
    Some(answer)
}

/// The `_HID` field as text (up to the first zero byte; `?` if not ASCII).
pub fn hid_text(hid: &[u8; 8]) -> &str {
    let len = hid.iter().position(|&b| b == 0).unwrap_or(hid.len());
    core::str::from_utf8(&hid[..len])
        .ok()
        .filter(|s| s.bytes().all(|b| b.is_ascii_graphic()))
        .unwrap_or("?")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn request_round_trip_and_limits() {
        assert_eq!(decode_request(&encode_request(0x15, 1)), Some((0x15, 1)));
        assert_eq!(decode_request(&encode_request(32, 0)), None);
        assert_eq!(decode_request(&encode_request(0, 8)), None);
        assert_eq!(decode_request(&encode_request(1, 1)[..7]), None);
    }

    #[test]
    fn reply_round_trip() {
        let mut answer = Answer {
            controller_found: true,
            count: 1,
            ..Answer::default()
        };
        answer.timings[1] = Some(Timing {
            hcnt: 0x80,
            lcnt: 0x110,
            hold: 0x30,
        });
        answer.devices[0] = I2cHid {
            address: 0x15,
            flags: PRESENT | DESCRIPTOR_KNOWN | HAS_IRQ | IRQ_LEVEL | IRQ_ACTIVE_LOW,
            speed: 400_000,
            hid_descriptor: 1,
            gsi: 95,
            hid: *b"ELAN1200",
        };
        let mut out = [0; MAX_REPLY];
        let len = encode_reply(&answer, &mut out);
        assert_eq!(len, HEADER_BYTES + DEVICE_BYTES);
        let back = decode_reply(&out[..len]).unwrap();
        assert_eq!(back, answer);
        assert_eq!(hid_text(&back.devices[0].hid), "ELAN1200");
    }

    #[test]
    fn malformed_replies_are_refused() {
        let mut out = [0; MAX_REPLY];
        let len = encode_reply(&Answer::default(), &mut out);
        assert!(decode_reply(&out[..len]).is_some());
        assert!(decode_reply(&out[..len - 1]).is_none());
        out[5] = 1;
        assert!(decode_reply(&out[..len]).is_none());
        out[5] = 9;
        assert!(decode_reply(&out).is_none());
        assert_eq!(hid_text(&[b'A', 0xff, 0, 0, 0, 0, 0, 0]), "?");
    }
}
