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
}
