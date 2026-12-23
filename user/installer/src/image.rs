// SPDX-License-Identifier: MIT OR Apache-2.0
//! The sparse ESP image that `make esp-image` builds (`tools/esp_sparse.py`): a FAT32 file
//! system laid out on the build host, stored without its zero blocks.
//!
//! Layout (little-endian): the magic (16 bytes), `u64` blocks in the image (4 KiB each), `u32`
//! zero blocks, `u32` extents, `u64` byte offset and `u32` size of `toren/boot.conf` in the
//! image (contiguous, inside one block; `u32` reserved), then each extent as `u32` first block and `u32` block count
//! (sorted, not overlapping, inside the image), then the extents' data in order. Blocks below
//! "zero blocks" that no extent covers are written as zeros (free entries of the FAT, and the zero
//! blocks inside files: the region ends with the last cluster in use, DOS-268); other uncovered blocks (free clusters) are not written at all.

use crate::settings::Settings;

pub const MAGIC: &[u8; 16] = b"TOREN-ESP-SPARS2";
pub const BLOCK: usize = 4096;
const HEAD: usize = 48;

#[derive(Clone, Copy, Debug)]
pub struct Image<'a> {
    pub blocks: u64,
    pub zero_blocks: u64,
    boot_conf: (u64, usize),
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
            return Err("no ESP image built in (run `make esp-image`)");
        }
        let blocks = u64::from_le_bytes(bytes[16..24].try_into().map_err(|_| "header")?);
        let zero_blocks = u32_at(bytes, 24);
        let extents = u32_at(bytes, 28) as usize;
        let conf_at = u64::from_le_bytes(bytes[32..40].try_into().map_err(|_| "header")?);
        let conf_len = u32_at(bytes, 40) as usize;
        let in_block = (conf_at % BLOCK as u64) as usize;
        if conf_len < 64
            || conf_len > BLOCK - in_block
            || conf_at / BLOCK as u64
                >= u64::from_le_bytes(bytes[16..24].try_into().map_err(|_| "header")?)
        {
            return Err("boot.conf outside the image");
        }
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
            boot_conf: (conf_at, conf_len),
            extents: table,
            data: &bytes[table_end..],
        })
    }

    /// The block that holds `toren/boot.conf` (ADR-0028, the boot tier), with the file
    /// rewritten with `settings`: its block number and the whole block. The file keeps its
    /// size (padded with newlines), so the FAT stays valid and no FAT writer is needed.
    /// `None` when the text does not fit, or for a file that is not in the image's data.
    pub fn boot_conf(&self, settings: &Settings) -> Option<(u64, [u8; BLOCK])> {
        let (at, len) = self.boot_conf;
        let number = at / BLOCK as u64;
        let mut block: [u8; BLOCK] = self.block(number)?.try_into().ok()?;
        let file = &mut block[(at % BLOCK as u64) as usize..][..len];
        let mut text = Text(file, 0);
        use core::fmt::Write;
        write!(
            text,
            "# Toren OS boot settings (ADR-0028): read before the disk is unlocked.\n\
             # Not secret and not encrypted. Written by the installer.\n\
             schema = 1\n{}",
            settings.lines()
        )
        .ok()?;
        let end = text.1;
        file[end..].fill(b'\n');
        Some((number, block))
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

/// A bounded writer into the file's bytes.
struct Text<'b>(&'b mut [u8], usize);

impl core::fmt::Write for Text<'_> {
    fn write_str(&mut self, s: &str) -> core::fmt::Result {
        let end = self.1.checked_add(s.len()).ok_or(core::fmt::Error)?;
        self.0
            .get_mut(self.1..end)
            .ok_or(core::fmt::Error)?
            .copy_from_slice(s.as_bytes());
        self.1 = end;
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    extern crate std;
    use std::vec::Vec;

    fn build(blocks: u64, zero: u32, extents: &[(u32, u32)]) -> Vec<u8> {
        let first = extents.first().map_or(0, |e| e.0);
        build_with_conf(
            blocks,
            zero,
            extents,
            (u64::from(first) * BLOCK as u64 + 100, 512),
        )
    }

    fn build_with_conf(
        blocks: u64,
        zero: u32,
        extents: &[(u32, u32)],
        conf: (u64, u32),
    ) -> Vec<u8> {
        let mut v = Vec::from(&MAGIC[..]);
        v.extend_from_slice(&blocks.to_le_bytes());
        v.extend_from_slice(&zero.to_le_bytes());
        v.extend_from_slice(&(extents.len() as u32).to_le_bytes());
        v.extend_from_slice(&conf.0.to_le_bytes());
        v.extend_from_slice(&conf.1.to_le_bytes());
        v.extend_from_slice(&0u32.to_le_bytes());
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
        // boot.conf crossing a block, or outside the image.
        assert!(
            Image::parse(&build_with_conf(
                100,
                0,
                &[(1, 1)],
                (BLOCK as u64 * 2 - 100, 512)
            ))
            .is_err()
        );
        assert!(
            Image::parse(&build_with_conf(
                100,
                0,
                &[(1, 1)],
                (BLOCK as u64 * 100, 512)
            ))
            .is_err()
        );
    }

    #[test]
    fn boot_conf_is_rewritten_in_place() {
        let bytes = build(100, 2, &[(4, 2), (50, 1)]);
        let image = Image::parse(&bytes).unwrap();
        let sv = Settings::new("sv", "se").unwrap();
        let (number, block) = image.boot_conf(&sv).unwrap();
        assert_eq!(number, 4);
        // Bytes outside the file are the image's own.
        assert!(
            block[..100]
                .iter()
                .chain(&block[612..])
                .all(|&b| b == 4 | 1)
        );
        let file = core::str::from_utf8(&block[100..612]).unwrap();
        assert!(file.contains("lang = \"sv\"\nkeymap = \"se\"\n"));
        assert!(file.ends_with("\n\n"));
        // The longest settings there can be still fit after the comments.
        let mut long = sv.clone();
        for n in b'a'..=b'z' {
            let key = [n; 16];
            long.set(core::str::from_utf8(&key).unwrap(), "12345678");
        }
        assert!(long.lines().len() > 200);
        assert!(image.boot_conf(&long).is_some());
    }
}
