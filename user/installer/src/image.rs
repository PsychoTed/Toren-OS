// SPDX-License-Identifier: MIT OR Apache-2.0
//! The sparse images that `make esp-image` builds (`tools/esp_sparse.py`): FAT32 file systems laid
//! out on the build host, stored without their zero blocks. There are two (ADR-0058, step 2): the
//! *selector* for the EFI system partition, and the *system* for a slot.
//!
//! Layout (little-endian): the magic (16 bytes), `u64` blocks in the image (4 KiB each), `u32`
//! zero blocks, `u32` extents, then each extent as `u32` first block and `u32` block count
//! (sorted, not overlapping, inside the image), then the extents' data in order. Blocks below
//! "zero blocks" that no extent covers are written as zeros (free entries of the FAT, and the zero
//! blocks inside files: the region ends with the last cluster in use, DOS-268); other uncovered
//! blocks (free clusters) are not written at all.

use crate::boot_slots::{LOCATOR_AT, Locator, SECTOR, START, START_DIGITS, slot_menu};
use alloc::vec::Vec;

pub const MAGIC: &[u8; 16] = b"TOREN-ESP-SPARS3";
pub const BLOCK: usize = 4096;
const HEAD: usize = 32;

#[derive(Clone, Copy, Debug)]
pub struct Image<'a> {
    pub blocks: u64,
    pub zero_blocks: u64,
    extents: &'a [u8],
    data: &'a [u8],
}

/// One range to write: `count` blocks from `first`, with `data` (`None`: zeros).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Run<'a> {
    pub first: u64,
    pub count: u64,
    pub data: Option<&'a [u8]>,
}

fn u32_at(b: &[u8], at: usize) -> u64 {
    u64::from(u32::from_le_bytes([b[at], b[at + 1], b[at + 2], b[at + 3]]))
}

impl<'a> Image<'a> {
    /// Check the whole image; `Err` says what is wrong.
    pub fn parse(bytes: &'a [u8]) -> Result<Image<'a>, &'static str> {
        if bytes.len() < HEAD || &bytes[..16] != MAGIC {
            return Err("no system image built in (run `make esp-image`)");
        }
        let blocks = u64::from_le_bytes(bytes[16..24].try_into().map_err(|_| "header")?);
        let zero_blocks = u32_at(bytes, 24);
        let extents = u32_at(bytes, 28) as usize;
        let table_end = extents
            .checked_mul(8)
            .and_then(|n| n.checked_add(HEAD))
            .filter(|&end| end <= bytes.len())
            .ok_or("extent table outside the image")?;
        let table = &bytes[HEAD..table_end];
        let mut end = 0u64;
        let mut total = 0u64;
        for e in table.as_chunks::<8>().0 {
            let (first, count) = (u32_at(e, 0), u32_at(e, 4));
            if count == 0 || first < end || first + count > blocks {
                return Err("extents out of order or outside the image");
            }
            end = first + count;
            total += count;
        }
        if zero_blocks > blocks || (bytes.len() - table_end) as u64 != total * BLOCK as u64 {
            return Err("image size does not match its extents");
        }
        Ok(Image {
            blocks,
            zero_blocks,
            extents: table,
            data: &bytes[table_end..],
        })
    }

    /// The blocks of a selector image that hold its two files, with those files' contents
    /// replaced (`boot_slots`): `(block number, block)`. The files keep their size, so the FAT
    /// stays valid and no FAT writer is needed. `None` for an image without a locator, or when a
    /// file is not in the image's data.
    pub fn selector_files(
        &self,
        menu: &[u8; SECTOR],
        boot_conf: &[u8; SECTOR],
    ) -> Option<Vec<(u64, [u8; BLOCK])>> {
        let at = (LOCATOR_AT % BLOCK as u64) as usize;
        let sector = self
            .block(LOCATOR_AT / BLOCK as u64)?
            .get(at..at + SECTOR)?;
        let places = Locator::parse(sector, self.blocks * BLOCK as u64)?;
        let mut blocks: Vec<(u64, [u8; BLOCK])> = Vec::new();
        for (at, file) in [(places.menu, menu), (places.boot_conf, boot_conf)] {
            let number = at / BLOCK as u64;
            let index = match blocks.iter().position(|(n, _)| *n == number) {
                Some(index) => index,
                None => {
                    blocks.push((number, self.block(number)?.try_into().ok()?));
                    blocks.len() - 1
                }
            };
            blocks[index].1[(at % BLOCK as u64) as usize..][..SECTOR].copy_from_slice(file);
        }
        Some(blocks)
    }

    /// The blocks of a system image that name the start partition, changed for one with the number
    /// `start`: `(block number, block)`. None for partition 1, which the image is made for.
    pub fn starts_from(&self, start: u8) -> Result<Vec<(u64, [u8; BLOCK])>, &'static str> {
        const WHY: &str = "this version of Toren OS cannot start from a disk with these partitions";
        let mut blocks = Vec::new();
        if start == 1 {
            return Ok(blocks);
        }
        let at = (LOCATOR_AT % BLOCK as u64) as usize;
        let sector = self.block(LOCATOR_AT / BLOCK as u64).ok_or(WHY)?;
        let menu = slot_menu(&sector[at..at + SECTOR], self.blocks * BLOCK as u64).ok_or(WHY)?;
        if menu.is_empty() {
            return Ok(blocks);
        }
        // Whole blocks around the menu.
        let first = menu.start / BLOCK as u64;
        let mut text = Vec::new();
        for number in first..menu.end.div_ceil(BLOCK as u64) {
            text.extend_from_slice(self.block(number).ok_or(WHY)?);
        }
        let old = text.clone();
        let digits = [start / 100, start / 10 % 10, start % 10].map(|digit| b'0' + digit);
        let offset = |at: u64| (at - first * BLOCK as u64) as usize;
        let mut at = offset(menu.start);
        while let Some(found) = text[at..offset(menu.end)]
            .windows(START.len())
            .position(|text| text == START)
        {
            at += found;
            text[at..][START_DIGITS].copy_from_slice(&digits);
            at += START.len();
        }
        let pairs = old
            .as_chunks::<BLOCK>()
            .0
            .iter()
            .zip(text.as_chunks::<BLOCK>().0);
        blocks.extend(
            (first..)
                .zip(pairs)
                .filter(|(_, (a, b))| a != b)
                .map(|(n, (_, b))| (n, *b)),
        );
        if blocks.is_empty() {
            Err(WHY)
        } else {
            Ok(blocks)
        }
    }

    /// Block `number` when the image has data for it.
    pub fn block(&self, number: u64) -> Option<&'a [u8]> {
        let run = self
            .runs()
            .find(|r| (r.first..r.first + r.count).contains(&number))?;
        let from = (number - run.first) as usize * BLOCK;
        run.data?.get(from..from + BLOCK)
    }

    /// Every range to write, in block order: the extents with their data, and zeros for the
    /// gaps below `zero_blocks`.
    pub fn runs(&self) -> impl Iterator<Item = Run<'a>> + '_ {
        let mut at = 0u64; // next block not yet covered
        let mut offset = 0usize; // into `data`
        let mut extents = self.extents.as_chunks::<8>().0.iter().peekable();
        let zero_end = self.zero_blocks;
        let data = self.data;
        core::iter::from_fn(move || {
            let next_extent = extents
                .peek()
                .map(|e| (u32_at(&e[..], 0), u32_at(&e[..], 4)));
            match next_extent {
                Some((first, _)) if at < first && at < zero_end => {
                    let count = first.min(zero_end) - at;
                    let run = Run {
                        first: at,
                        count,
                        data: None,
                    };
                    at += count;
                    Some(run)
                }
                Some((first, count)) => {
                    extents.next();
                    let len = count as usize * BLOCK;
                    let run = Run {
                        first,
                        count,
                        data: Some(&data[offset..offset + len]),
                    };
                    offset += len;
                    at = first + count;
                    Some(run)
                }
                None if at < zero_end => {
                    let run = Run {
                        first: at,
                        count: zero_end - at,
                        data: None,
                    };
                    at = zero_end;
                    Some(run)
                }
                None => None,
            }
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    extern crate std;
    use std::vec::Vec;

    fn build(blocks: u64, zero: u32, extents: &[(u32, u32)]) -> Vec<u8> {
        let mut v = Vec::from(&MAGIC[..]);
        v.extend_from_slice(&blocks.to_le_bytes());
        v.extend_from_slice(&zero.to_le_bytes());
        v.extend_from_slice(&(extents.len() as u32).to_le_bytes());
        for (f, c) in extents {
            v.extend_from_slice(&f.to_le_bytes());
            v.extend_from_slice(&c.to_le_bytes());
        }
        for (f, c) in extents {
            for b in 0..*c {
                v.extend(core::iter::repeat_n((f + b) as u8 | 1, BLOCK));
            }
        }
        v
    }

    #[test]
    fn runs_cover_zero_prefix_and_extents_in_order() {
        let bytes = build(100, 10, &[(0, 1), (4, 2), (50, 3)]);
        let image = Image::parse(&bytes).unwrap();
        let runs: Vec<_> = image
            .runs()
            .map(|r| (r.first, r.count, r.data.map(|d| d.len())))
            .collect();
        assert_eq!(
            runs,
            [
                (0, 1, Some(BLOCK)),
                (1, 3, None),
                (4, 2, Some(2 * BLOCK)),
                (6, 4, None),
                (50, 3, Some(3 * BLOCK))
            ]
        );
        let run = image.runs().nth(4).unwrap();
        assert_eq!(run.data.unwrap()[0], 50 | 1);
        // Zero prefix past the last extent.
        let bytes = build(100, 20, &[(2, 1)]);
        let runs: Vec<_> = Image::parse(&bytes)
            .unwrap()
            .runs()
            .map(|r| (r.first, r.count))
            .collect();
        assert_eq!(runs, [(0, 2), (2, 1), (3, 17)]);
    }

    #[test]
    fn damaged_images_are_refused() {
        assert!(Image::parse(&[]).is_err());
        assert!(Image::parse(&build(100, 101, &[])).is_err());
        assert!(Image::parse(&build(100, 0, &[(5, 2), (6, 1)])).is_err());
        assert!(Image::parse(&build(100, 0, &[(99, 2)])).is_err());
        assert!(Image::parse(&build(100, 0, &[(9, 0)])).is_err());
        let mut short = build(100, 0, &[(1, 1)]);
        short.pop();
        assert!(Image::parse(&short).is_err());
        let mut lie = build(100, 0, &[(1, 1)]);
        lie[28] = 200; // more extents than the table holds
        assert!(Image::parse(&lie).is_err());
    }

    #[test]
    fn a_system_starts_from_the_partition_it_is_told() {
        // The menu begins in block 50 and ends in block 52, with a name across a block's end.
        let system = |sector: u32, len: u32, places: &[usize]| {
            let mut bytes = build(100, 0, &[(2, 1), (50, 3)]);
            let at = HEAD + 2 * 8;
            bytes[at..at + 16].copy_from_slice(crate::boot_slots::SLOT_LOCATOR);
            bytes[at + 16..at + 20].copy_from_slice(&sector.to_le_bytes());
            bytes[at + 20..at + 24].copy_from_slice(&len.to_le_bytes());
            for place in places {
                bytes[at + BLOCK + place..][..START.len()].copy_from_slice(START);
            }
            bytes
        };
        let across = BLOCK - 19;
        let bytes = system(401, 9000, &[600, across, 9600]);
        let image = Image::parse(&bytes).unwrap();
        assert_eq!(image.starts_from(1), Ok(Vec::new()));
        let blocks = image.starts_from(105).unwrap();
        // The third one lies after the menu's end (512 + 9000).
        let numbers: Vec<_> = blocks.iter().map(|b| b.0).collect();
        assert_eq!(numbers, [50, 51]);
        let mut expected: Vec<u8> = (50..52)
            .flat_map(|n| image.block(n).unwrap().to_vec())
            .collect();
        for place in [600, across] {
            expected[place + 18..place + 21].copy_from_slice(b"105");
        }
        assert_eq!([blocks[0].1, blocks[1].1].concat(), expected);
        // A menu that does not name it (Secure Boot) needs no change.
        let bytes = system(0, 0, &[600]);
        assert_eq!(Image::parse(&bytes).unwrap().starts_from(5), Ok(Vec::new()));
        // No name where the locator says there is one, a menu outside the data, no locator.
        for bytes in [
            system(401, 9000, &[]),
            system(480, 9000, &[]),
            build(100, 0, &[(2, 1), (50, 3)]),
        ] {
            let image = Image::parse(&bytes).unwrap();
            assert!(image.starts_from(5).is_err());
            assert_eq!(image.starts_from(1), Ok(Vec::new()));
        }
    }

    /// An image whose locator, in block 2, names sectors `menu` and `conf`.
    fn selector(menu: u32, conf: u32) -> Vec<u8> {
        let mut bytes = build(100, 0, &[(2, 1), (50, 2)]);
        let at = HEAD + 2 * 8;
        bytes[at..at + 16].copy_from_slice(crate::boot_slots::LOCATOR);
        bytes[at + 16..at + 20].copy_from_slice(&menu.to_le_bytes());
        bytes[at + 20..at + 24].copy_from_slice(&conf.to_le_bytes());
        bytes
    }

    #[test]
    fn the_selectors_files_are_replaced_in_place() {
        let (menu, conf) = ([b'm'; SECTOR], [b'c'; SECTOR]);
        // Both files in one block.
        let bytes = selector(50 * 8 + 1, 50 * 8 + 7);
        let blocks = Image::parse(&bytes)
            .unwrap()
            .selector_files(&menu, &conf)
            .unwrap();
        assert_eq!(blocks.len(), 1);
        let (number, block) = &blocks[0];
        assert_eq!(*number, 50);
        for (sector, part) in block.as_chunks::<SECTOR>().0.iter().enumerate() {
            let expected = match sector {
                1 => b'm',
                7 => b'c',
                // Everything else is the image's own.
                _ => 50 | 1,
            };
            assert!(part.iter().all(|&b| b == expected), "sector {sector}");
        }
        // Each in its own block.
        let bytes = selector(51 * 8, 50 * 8);
        let blocks = Image::parse(&bytes)
            .unwrap()
            .selector_files(&menu, &conf)
            .unwrap();
        let found: Vec<_> = blocks.iter().map(|(n, b)| (*n, b[0], b[512])).collect();
        assert_eq!(found, [(51, b'm', 51), (50, b'c', 51)]);
        // A file outside the image's data, and an image without a locator.
        for bytes in [selector(51 * 8, 60 * 8), build(100, 0, &[(2, 1), (50, 2)])] {
            let image = Image::parse(&bytes).unwrap();
            assert!(image.selector_files(&menu, &conf).is_none());
        }
    }
}
