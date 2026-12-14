// SPDX-License-Identifier: MIT OR Apache-2.0

pub const PORT_POWER_CONTROL: u32 = 1 << 3;
pub const PORT_POWER: u32 = 1 << 9;
const PORT_RW_STATE: u32 = (0xf << 5) | PORT_POWER | (3 << 14) | (7 << 25);
const SUPPORTED_PROTOCOL: u32 = 2;
const USB_PROTOCOL_NAME: u32 = u32::from_le_bytes(*b"USB ");
const MAX_CAPABILITIES: usize = 64;
pub const MAX_PORTS: usize = u8::MAX as usize;

pub fn power_write(hccparams1: u32, portsc: u32) -> Option<u32> {
    // Keep only RWS fields. In particular, writing back PED or the
    // change flags would clear state, and reset/link strobes must stay zero.
    (hccparams1 & PORT_POWER_CONTROL != 0 && portsc & PORT_POWER == 0)
        .then_some((portsc & PORT_RW_STATE) | PORT_POWER)
}

pub fn protocols(
    mut offset: u64,
    port_count: usize,
    mut read: impl FnMut(u64) -> Result<u32, &'static str>,
) -> Result<[u8; MAX_PORTS], &'static str> {
    if port_count > MAX_PORTS {
        return Err("invalid root port count");
    }
    let mut major_by_port = [0; MAX_PORTS];
    for _ in 0..MAX_CAPABILITIES {
        if offset == 0 {
            return Ok(major_by_port);
        }
        let header = read(offset)?;
        let next = u64::from((header >> 8) & 0xff) * 4;
        if header & 0xff == SUPPORTED_PROTOCOL {
            if next != 0 && next < 16 {
                return Err("truncated Supported Protocol capability");
            }
            let name = read(offset + 4)?;
            let range = read(offset + 8)?;
            if name == USB_PROTOCOL_NAME {
                let first = (range & 0xff) as usize;
                let count = ((range >> 8) & 0xff) as usize;
                let major = (header >> 24) as u8;
                if count != 0 {
                    if major == 0 || first == 0 || first - 1 + count > port_count {
                        return Err("invalid Supported Protocol port range");
                    }
                    for entry in &mut major_by_port[first - 1..first - 1 + count] {
                        if *entry != 0 {
                            return Err("overlapping Supported Protocol port ranges");
                        }
                        *entry = major;
                    }
                }
            }
        }
        if next == 0 {
            return Ok(major_by_port);
        }
        offset += next;
    }
    Err("extended capability chain too long")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn port_power_write_preserves_only_rw_state() {
        const CHANGE_FLAGS: u32 = 0x7f << 17;
        const PED: u32 = 1 << 1;
        let state = (3 << 5) | (1 << 14) | (5 << 25);
        assert_eq!(
            power_write(
                PORT_POWER_CONTROL,
                state | PED | CHANGE_FLAGS | (1 << 4) | (1 << 16) | (1 << 31)
            ),
            Some(state | PORT_POWER)
        );
        assert_eq!(power_write(0, state), None);
        assert_eq!(power_write(PORT_POWER_CONTROL, state | PORT_POWER), None);
    }

    #[test]
    fn maps_protocol_ranges_and_rejects_bad_chains() {
        let table = [
            0x0200_0402,
            USB_PROTOCOL_NAME,
            0x0203,
            0,
            0x0300_0002,
            USB_PROTOCOL_NAME,
            0x0201,
            0,
        ];
        let read = |offset| {
            table
                .get(((offset - 0x100) / 4) as usize)
                .copied()
                .ok_or("out of range")
        };
        assert_eq!(protocols(0x100, 4, read).unwrap()[..4], [3, 3, 2, 2]);
        assert!(protocols(0x100, 3, read).is_err());
        let overlap = |offset| {
            if offset == 0x118 {
                Ok(0x0202)
            } else {
                read(offset)
            }
        };
        assert!(protocols(0x100, 4, overlap).is_err());
        assert!(protocols(0x100, 4, |_| Ok(0x0101)).is_err());
        assert!(protocols(0x100, 4, |_| Ok(0x0200_0102)).is_err());
    }
}
