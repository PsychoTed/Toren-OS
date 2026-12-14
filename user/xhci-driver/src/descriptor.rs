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

#[derive(Debug, Eq, PartialEq)]
pub struct Configuration {
    pub value: u8,
    pub keyboards: u8,
    pub mice: u8,
}

pub fn configuration(bytes: &[u8]) -> Option<Configuration> {
    if configuration_length(bytes)? != bytes.len() {
        return None;
    }
    let mut configuration = Configuration {
        value: bytes[5],
        keyboards: 0,
        mice: 0,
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
                if interface[3] == 0 && interface[5..7] == [3, 1] {
                    match interface[7] {
                        1 => configuration.keyboards += 1,
                        2 => configuration.mice += 1,
                        _ => {}
                    }
                }
            }
            5 if length < 7 => return None,
            _ => {}
        }
        descriptors = next;
    }
    Some(configuration)
}

pub fn short_packet_length(requested: usize, residual: u32) -> Option<usize> {
    (residual != 0).then_some(())?;
    requested.checked_sub(residual as usize)
}

#[cfg(test)]
mod tests {
    use super::*;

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
        let mut bytes = [9, 2, 18, 0, 1, 1, 0, 0x80, 50, 9, 4, 0, 0, 1, 3, 1, 1, 0];
        assert_eq!(
            configuration(&bytes),
            Some(Configuration {
                value: 1,
                keyboards: 1,
                mice: 0
            })
        );
        assert_eq!(configuration(&bytes[..17]), None);
        bytes[9] = 0;
        assert_eq!(configuration(&bytes), None);
        bytes[3] = 0xff;
        assert_eq!(configuration_length(&bytes), None);
        bytes[2] = 0;
        bytes[3] = 4;
        assert_eq!(configuration_length(&bytes), Some(MAX_CONFIG_SIZE));
    }

    #[test]
    fn rejects_inconsistent_short_packet_residuals() {
        assert_eq!(short_packet_length(64, 46), Some(18));
        assert_eq!(short_packet_length(64, 64), Some(0));
        assert_eq!(short_packet_length(64, 65), None);
        assert_eq!(short_packet_length(64, 0), None);
    }
}
