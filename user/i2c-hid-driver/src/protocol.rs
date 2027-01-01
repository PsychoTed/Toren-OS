// SPDX-License-Identifier: MIT OR Apache-2.0
//! HID over I2C (Microsoft, "HID over I2C Protocol Specification" 1.00): the HID
//! descriptor, the commands this driver sends, and input report framing. Pure: every
//! value the device sends is bounds-checked here.

/// The HID descriptor is 30 bytes (5.1.1).
pub const DESCRIPTOR_BYTES: usize = 30;
/// The largest report descriptor read (an ELAN or Synaptics precision touchpad is
/// 0.5 to 1 KiB).
pub const MAX_REPORT_DESCRIPTOR: usize = 4096;
/// The largest input report read, length field included.
pub const MAX_INPUT: usize = 512;

const OPCODE_RESET: u8 = 1;
const OPCODE_SET_REPORT: u8 = 3;
const OPCODE_SET_POWER: u8 = 8;
/// The report type of a feature report in a command (7.1.1.1).
const FEATURE: u8 = 3 << 4;
/// The largest command with a feature report of [`crate::precision::MAX_FEATURE`] bytes.
pub const MAX_COMMAND: usize = 10 + crate::precision::MAX_FEATURE;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Descriptor {
    pub report_descriptor_length: u16,
    pub report_descriptor_register: u16,
    pub input_register: u16,
    pub max_input_length: u16,
    pub command_register: u16,
    pub data_register: u16,
    pub vendor: u16,
    pub product: u16,
    pub version: u16,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum DescriptorError {
    /// `wHIDDescLength` is not 30 or `bcdVersion` is not 1.00: wrong register, or not HID.
    Header(u16, u16),
    /// A length is zero or beyond what this driver reads.
    Length,
}

fn le16(bytes: &[u8], at: usize) -> u16 {
    u16::from_le_bytes([bytes[at], bytes[at + 1]])
}

impl Descriptor {
    pub fn parse(bytes: &[u8; DESCRIPTOR_BYTES]) -> Result<Self, DescriptorError> {
        let (length, version) = (le16(bytes, 0), le16(bytes, 2));
        if usize::from(length) != DESCRIPTOR_BYTES || version != 0x0100 {
            return Err(DescriptorError::Header(length, version));
        }
        let d = Descriptor {
            report_descriptor_length: le16(bytes, 4),
            report_descriptor_register: le16(bytes, 6),
            input_register: le16(bytes, 8),
            max_input_length: le16(bytes, 10),
            command_register: le16(bytes, 16),
            data_register: le16(bytes, 18),
            vendor: le16(bytes, 20),
            product: le16(bytes, 22),
            version: le16(bytes, 24),
        };
        let report = usize::from(d.report_descriptor_length);
        let input = usize::from(d.max_input_length);
        if report == 0 || report > MAX_REPORT_DESCRIPTOR || input <= 2 || input > MAX_INPUT {
            return Err(DescriptorError::Length);
        }
        Ok(d)
    }

    /// SET_POWER (7.2.8): ON or SLEEP.
    pub fn set_power(&self, on: bool) -> [u8; 4] {
        let [lo, hi] = self.command_register.to_le_bytes();
        [lo, hi, u8::from(!on), OPCODE_SET_POWER]
    }

    /// RESET (7.2.1): the device answers with a zero-length input report.
    pub fn reset(&self) -> [u8; 4] {
        let [lo, hi] = self.command_register.to_le_bytes();
        [lo, hi, 0, OPCODE_RESET]
    }

    /// SET_REPORT (7.2.3) for the feature report `id` with `data`, in `out`. IDs from 15 on go in a byte of their own.
    pub fn set_feature<'a>(&self, id: u8, data: &[u8], out: &'a mut [u8; MAX_COMMAND]) -> &'a [u8] {
        let data = &data[..data.len().min(crate::precision::MAX_FEATURE)];
        let mut used = 0;
        let mut put = |bytes: &[u8]| {
            out[used..used + bytes.len()].copy_from_slice(bytes);
            used += bytes.len();
        };
        put(&self.command_register.to_le_bytes());
        put(&[FEATURE | id.min(15), OPCODE_SET_REPORT]);
        if id >= 15 {
            put(&[id]);
        }
        put(&self.data_register.to_le_bytes());
        // The length counts itself and the ID.
        put(&(data.len() as u16 + 3).to_le_bytes());
        put(&[id]);
        put(data);
        &out[..used]
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Input<'a> {
    /// Length 0: nothing new, or the answer to RESET (7.2.1).
    Empty,
    /// The report: report ID (if the device uses IDs) and data, without the length field.
    Report(&'a [u8]),
    /// A length that cannot be right (1, 2, or more than was read).
    Bad(u16),
}

/// Split what was read from the input register (6.1.3): a 2-byte length that counts
/// itself, then the report.
pub fn input(bytes: &[u8]) -> Input<'_> {
    if bytes.len() < 2 {
        return Input::Bad(0);
    }
    match usize::from(le16(bytes, 0)) {
        0 => Input::Empty,
        length if length <= 2 || length > bytes.len() => Input::Bad(length as u16),
        length => Input::Report(&bytes[2..length]),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// An ELAN touchpad's descriptor shape (register 1, report descriptor at 2).
    pub fn elan() -> [u8; DESCRIPTOR_BYTES] {
        let mut d = [0u8; DESCRIPTOR_BYTES];
        let words: [u16; 12] = [30, 0x0100, 0x2e0, 2, 3, 0x20, 4, 0x25, 5, 6, 0x04f3, 0x3043];
        for (i, w) in words.iter().enumerate() {
            d[i * 2..i * 2 + 2].copy_from_slice(&w.to_le_bytes());
        }
        d
    }

    #[test]
    fn parses_a_descriptor_and_builds_commands() {
        let d = Descriptor::parse(&elan()).unwrap();
        assert_eq!(d.report_descriptor_length, 0x2e0);
        assert_eq!(
            (d.input_register, d.max_input_length, d.command_register),
            (3, 0x20, 5)
        );
        assert_eq!((d.vendor, d.product), (0x04f3, 0x3043));
        assert_eq!(d.set_power(true), [5, 0, 0, 8]);
        assert_eq!(d.set_power(false), [5, 0, 1, 8]);
        assert_eq!(d.reset(), [5, 0, 0, 1]);
        let mut out = [0; MAX_COMMAND];
        assert_eq!(
            d.set_feature(3, &[3, 0], &mut out),
            [5, 0, 0x33, 3, 6, 0, 5, 0, 3, 3, 0]
        );
        assert_eq!(
            d.set_feature(0x20, &[1], &mut out),
            [5, 0, 0x3f, 3, 0x20, 6, 0, 4, 0, 0x20, 1]
        );
    }

    #[test]
    fn refuses_bad_descriptors() {
        let mut d = elan();
        d[0] = 0xff;
        assert!(matches!(
            Descriptor::parse(&d),
            Err(DescriptorError::Header(..))
        ));
        let mut d = elan();
        d[4..6].copy_from_slice(&0x2000u16.to_le_bytes());
        assert_eq!(Descriptor::parse(&d), Err(DescriptorError::Length));
        let mut d = elan();
        d[10..12].copy_from_slice(&2u16.to_le_bytes());
        assert_eq!(Descriptor::parse(&d), Err(DescriptorError::Length));
        assert!(Descriptor::parse(&[0xff; DESCRIPTOR_BYTES]).is_err());
    }

    #[test]
    fn input_framing() {
        assert_eq!(input(&[0, 0, 9, 9]), Input::Empty);
        assert_eq!(input(&[5, 0, 1, 2, 3, 9]), Input::Report(&[1, 2, 3]));
        assert_eq!(input(&[2, 0, 9]), Input::Bad(2));
        assert_eq!(input(&[7, 0, 1, 2]), Input::Bad(7));
        assert_eq!(input(&[0xff, 0xff, 1]), Input::Bad(0xffff));
        assert_eq!(input(&[1]), Input::Bad(0));
    }
}
