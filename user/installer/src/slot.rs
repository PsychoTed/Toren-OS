// SPDX-License-Identifier: MIT OR Apache-2.0
//! Writing an image to a system partition (ADR-0058), for `installer` and `updater`. Everything is
//! flushed and read back, and a partition's first block, without which nothing can start it, is
//! written last.

use crate::block::BlockClient;
use crate::image::{BLOCK, Image};
use alloc::vec;
use tfs::dev::BlockDevice;

pub const IO: &str = "disk error in a system partition";
/// A disk from before the two slots has small ones (docs/INSTALLER.md, "Two system slots").
pub const TOO_LARGE: &str = "the new system is too large for this disk's system partitions. A new \
                             installation makes larger ones, but it erases Toren and its files";
const DIFFERS: &str = "a system partition does not read back as written";

/// A slot's last blocks, 1 MiB, hold no part of the system: they are for the signed head of the
/// update file that it came from (docs/INSTALLER.md, "Update files").
pub const SPARE: u64 = (1 << 20) / BLOCK as u64;

/// Whether the image, and in a slot also the last MiB, have room in the partition.
pub fn fits(part: &BlockClient, image: &Image<'_>, spare: u64) -> Result<(), &'static str> {
    if part.read_only() {
        return Err("a system partition is read-only");
    }
    if part.block_count() < image.blocks + spare {
        return Err(TOO_LARGE);
    }
    Ok(())
}

/// Write a system into a slot, with the head of its update file if it came from one. `start`: the
/// blocks that name the start partition (`Image::starts_from`). Until the last block is written
/// nothing can start it.
pub fn write_system(
    part: &mut BlockClient,
    image: &Image<'_>,
    head: Option<&[u8]>,
    start: &[(u64, [u8; BLOCK])],
) -> Result<(), &'static str> {
    fits(part, image, SPARE)?;
    let spare = part.block_count() - SPARE;
    write_block(part, 0, &[0; BLOCK])?;
    // Never the head of another system than the one in the slot.
    write_block(part, spare, &[0; BLOCK])?;
    write_image(part, image, 1)?;
    for (at, data) in start {
        write_block(part, *at, data)?;
    }
    for (at, data) in (spare..).zip(head.unwrap_or(&[]).as_chunks::<BLOCK>().0) {
        write_block(part, at, data)?;
    }
    write_first(part, image)
}

pub fn write_first(part: &mut BlockClient, image: &Image<'_>) -> Result<(), &'static str> {
    let first = image.block(0).and_then(|b| b.try_into().ok());
    write_block(part, 0, first.ok_or("the system image is not complete")?)
}

/// Call `each` with the image's data from block `from` on, in pieces of at most 16 blocks.
fn pieces(
    image: &Image<'_>,
    from: u64,
    mut each: impl FnMut(u64, &[u8]) -> Result<(), &'static str>,
) -> Result<(), &'static str> {
    let zeros = vec![0u8; 16 * BLOCK];
    for run in image.runs() {
        let mut at = run.first.max(from);
        let end = run.first + run.count;
        while at < end {
            let n = (end - at).min(16);
            let len = n as usize * BLOCK;
            let data = match run.data {
                Some(data) => {
                    let off = (at - run.first) as usize * BLOCK;
                    &data[off..off + len]
                }
                None => &zeros[..len],
            };
            each(at, data)?;
            at += n;
        }
    }
    Ok(())
}

/// Write the image from block `from` on, flush, and compare it with what reads back.
pub fn write_image(
    part: &mut BlockClient,
    image: &Image<'_>,
    from: u64,
) -> Result<(), &'static str> {
    pieces(image, from, |at, data| part.write(at, data).map_err(|_| IO))?;
    part.flush().map_err(|_| IO)?;
    let mut back = vec![0u8; 16 * BLOCK];
    pieces(image, from, |at, data| {
        let back = &mut back[..data.len()];
        part.read(at, back).map_err(|_| IO)?;
        if back == data { Ok(()) } else { Err(DIFFERS) }
    })
}

/// Write one block, flush, and compare it with what reads back.
pub fn write_block(
    part: &mut BlockClient,
    number: u64,
    data: &[u8; BLOCK],
) -> Result<(), &'static str> {
    part.write(number, data).map_err(|_| IO)?;
    part.flush().map_err(|_| IO)?;
    let mut back = [0u8; BLOCK];
    part.read(number, &mut back).map_err(|_| IO)?;
    if back == *data { Ok(()) } else { Err(DIFFERS) }
}
