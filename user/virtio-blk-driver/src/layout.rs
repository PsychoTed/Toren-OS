// SPDX-License-Identifier: MIT OR Apache-2.0
//! Pure virtio-blk logic: PCI capability parsing, feature selection,
//! request bounds and the DMA page layout. No device access here, so it is
//! unit-tested on the host.

pub const PAGE: u64 = 4096;
pub const SECTOR: u64 = 512;

/// Virtqueue entries. One request (three descriptors) is in flight at a
/// time; the split ring needs a power of two.
pub const QUEUE_SIZE: u16 = 8;
/// One DMA allocation of `DMA_PAGES`, split as below.
pub const DMA_PAGES: u64 = 128;
pub const DESCRIPTORS: u64 = 0;
pub const AVAIL: u64 = 0x100;
pub const USED: u64 = PAGE;
pub const HEADER: u64 = 2 * PAGE;
pub const STATUS: u64 = HEADER + 16;
pub const DATA: u64 = 4 * PAGE;
pub const DATA_BYTES: u64 = DMA_PAGES * PAGE - DATA;
/// Most sectors one request moves.
pub const MAX_SECTORS: u64 = DATA_BYTES / SECTOR;

const _: () = assert!(QUEUE_SIZE.is_power_of_two());
const _: () = assert!(DESCRIPTORS + 16 * QUEUE_SIZE as u64 <= AVAIL);
const _: () = assert!(AVAIL + 6 + 2 * QUEUE_SIZE as u64 <= USED);
const _: () = assert!(USED + 6 + 8 * QUEUE_SIZE as u64 <= HEADER);
const _: () = assert!(STATUS < DATA);

/// Virtio PCI structure types (virtio 1.2, 4.1.4).
pub const COMMON_CFG: u8 = 1;
pub const NOTIFY_CFG: u8 = 2;
pub const DEVICE_CFG: u8 = 4;

/// Where one virtio structure lies: BAR slot, offset, length.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Region {
    pub bar: u8,
    pub offset: u64,
    pub length: u64,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Default)]
pub struct Structures {
    pub common: Option<Region>,
    pub notify: Option<(Region, u32)>,
    pub device: Option<Region>,
}

/// Walk the conventional capability list with `read` (aligned dwords) and
/// record the first structure of each type, as the spec asks. Malformed
/// lists (out-of-range or repeated pointers) are an error.
pub fn find_structures(
    mut read: impl FnMut(u16) -> Option<u32>,
) -> Result<Structures, &'static str> {
    const VENDOR_CAPABILITY: u8 = 0x09;
    let status = read(4).ok_or("PCI status")? >> 16;
    if status & (1 << 4) == 0 {
        return Err("no PCI capability list");
    }
    let mut offset = (read(0x34).ok_or("PCI capability pointer")? & 0xfc) as u16;
    let mut seen = 0u64;
    let mut found = Structures::default();
    while offset != 0 {
        if !(0x40..=0xfc).contains(&offset) || seen & (1 << (offset / 4)) != 0 {
            return Err("malformed PCI capability list");
        }
        seen |= 1 << (offset / 4);
        let head = read(offset).ok_or("PCI capability")?;
        if head as u8 == VENDOR_CAPABILITY && offset <= 0xec {
            let length = (head >> 16) as u8;
            let kind = (head >> 24) as u8;
            let bar = read(offset + 4).ok_or("PCI capability")? as u8;
            let region = Region {
                bar,
                offset: u64::from(read(offset + 8).ok_or("PCI capability")?),
                length: u64::from(read(offset + 12).ok_or("PCI capability")?),
            };
            let valid = length >= 16 && bar <= 5;
            match kind {
                COMMON_CFG if valid && found.common.is_none() => found.common = Some(region),
                NOTIFY_CFG if valid && length >= 20 && found.notify.is_none() => {
                    let multiplier = read(offset + 16).ok_or("PCI capability")?;
                    found.notify = Some((region, multiplier));
                }
                DEVICE_CFG if valid && found.device.is_none() => found.device = Some(region),
                _ => {}
            }
        }
        offset = ((head >> 8) & 0xfc) as u16;
    }
    Ok(found)
}

pub const F_RO: u64 = 1 << 5;
pub const F_FLUSH: u64 = 1 << 9;
pub const F_VERSION_1: u64 = 1 << 32;
pub const F_ACCESS_PLATFORM: u64 = 1 << 33;

/// The features this driver accepts from `offered`. Without VERSION_1 the
/// device is legacy-only and refused. ACCESS_PLATFORM is accepted: every
/// address the driver gives the device comes from the kernel's DMA grant.
pub fn select_features(offered: u64) -> Result<u64, &'static str> {
    if offered & F_VERSION_1 == 0 {
        return Err("device lacks VIRTIO_F_VERSION_1");
    }
    Ok(offered & (F_VERSION_1 | F_ACCESS_PLATFORM | F_FLUSH))
}

/// Byte offset of a queue's notify register in the notify structure.
pub fn notify_offset(region: Region, multiplier: u32, queue_notify_off: u16) -> Option<u64> {
    let offset = u64::from(queue_notify_off).checked_mul(u64::from(multiplier))?;
    (offset.checked_add(2)? <= region.length).then(|| region.offset + offset)
}

/// Check a request against the disk and the bounce buffer.
pub fn check_request(capacity: u64, sector: u64, count: u64) -> Result<(), &'static str> {
    if count == 0 || count > MAX_SECTORS {
        return Err("request length out of range");
    }
    match sector.checked_add(count) {
        Some(end) if end <= capacity => Ok(()),
        _ => Err("request beyond disk end"),
    }
}

/// Test pattern for sector `sector`, byte `index`.
pub fn pattern(sector: u64, index: usize) -> u8 {
    (sector as u8).wrapping_mul(31) ^ (index as u8) ^ 0x5a
}

#[cfg(test)]
mod tests {
    use super::*;

    fn config(caps: &[(u16, [u32; 5])]) -> impl FnMut(u16) -> Option<u32> + '_ {
        move |offset| match offset {
            4 => Some(1 << 20),
            0x34 => Some(caps.first().map_or(0, |cap| u32::from(cap.0))),
            _ => caps.iter().find_map(|(base, words)| {
                (offset >= *base && offset < base + 20)
                    .then(|| words[usize::from((offset - base) / 4)])
            }),
        }
    }

    fn cap(
        next: u16,
        kind: u8,
        len: u8,
        bar: u8,
        offset: u32,
        length: u32,
        extra: u32,
    ) -> [u32; 5] {
        [
            0x09 | u32::from(next) << 8 | u32::from(len) << 16 | u32::from(kind) << 24,
            u32::from(bar),
            offset,
            length,
            extra,
        ]
    }

    #[test]
    fn finds_first_of_each_structure() {
        let caps = [
            (0x40, cap(0x54, COMMON_CFG, 16, 4, 0, 0x1000, 0)),
            (0x54, cap(0x68, NOTIFY_CFG, 20, 4, 0x3000, 0x1000, 4)),
            (0x68, cap(0x7c, DEVICE_CFG, 16, 4, 0x2000, 0x1000, 0)),
            (0x7c, cap(0, COMMON_CFG, 16, 2, 0x8000, 0x1000, 0)),
        ];
        let found = find_structures(config(&caps)).unwrap();
        assert_eq!(
            found.common,
            Some(Region {
                bar: 4,
                offset: 0,
                length: 0x1000
            })
        );
        assert_eq!(
            found.notify,
            Some((
                Region {
                    bar: 4,
                    offset: 0x3000,
                    length: 0x1000
                },
                4
            ))
        );
        assert_eq!(
            found.device,
            Some(Region {
                bar: 4,
                offset: 0x2000,
                length: 0x1000
            })
        );
    }

    #[test]
    fn skips_invalid_capabilities() {
        let caps = [
            (0x40, cap(0x54, COMMON_CFG, 15, 4, 0, 0x1000, 0)),
            (0x54, cap(0x68, NOTIFY_CFG, 16, 4, 0x3000, 0x1000, 4)),
            (0x68, cap(0, DEVICE_CFG, 16, 6, 0x2000, 0x1000, 0)),
        ];
        assert_eq!(
            find_structures(config(&caps)).unwrap(),
            Structures::default()
        );
    }

    #[test]
    fn rejects_capability_loops_and_bad_pointers() {
        let looped = [(0x40, cap(0x40, COMMON_CFG, 16, 4, 0, 0x1000, 0))];
        assert!(find_structures(config(&looped)).is_err());
        let low = [(0x40, cap(0x3c, COMMON_CFG, 16, 4, 0, 0x1000, 0))];
        assert!(find_structures(config(&low)).is_err());
        assert!(find_structures(|offset| (offset == 4).then_some(0)).is_err());
    }

    #[test]
    fn features() {
        assert!(select_features(F_RO | F_FLUSH).is_err());
        assert_eq!(
            select_features(F_VERSION_1 | F_RO | (1 << 28)).unwrap(),
            F_VERSION_1
        );
        assert_eq!(
            select_features(u64::MAX).unwrap(),
            F_VERSION_1 | F_ACCESS_PLATFORM | F_FLUSH
        );
    }

    #[test]
    fn notify_offsets() {
        let region = Region {
            bar: 4,
            offset: 0x3000,
            length: 0x1000,
        };
        assert_eq!(notify_offset(region, 4, 1), Some(0x3004));
        assert_eq!(notify_offset(region, 4, 0x3ff), Some(0x3ffc));
        assert_eq!(notify_offset(region, 4, 0x400), None);
        assert_eq!(notify_offset(region, u32::MAX, u16::MAX), None);
    }

    /// tests/run.sh checks the image with the same formula.
    #[test]
    fn pattern_matches_host_check() {
        assert_eq!(pattern(1, 0), 0x45);
        assert_eq!(
            pattern(2047, 511),
            ((0xffu8.wrapping_mul(31)) ^ 0xff ^ 0x5a)
        );
        assert_ne!(pattern(1, 7), pattern(2, 7));
    }

    #[test]
    fn request_bounds() {
        assert!(check_request(2048, 0, 1).is_ok());
        assert!(check_request(2048, 2047, 1).is_ok());
        assert!(check_request(2048, 2048, 1).is_err());
        assert!(check_request(2048, 2040, MAX_SECTORS).is_err());
        assert!(check_request(2048, 0, 0).is_err());
        assert!(check_request(2048, 0, MAX_SECTORS + 1).is_err());
        assert!(check_request(u64::MAX, u64::MAX, 1).is_err());
    }
}
