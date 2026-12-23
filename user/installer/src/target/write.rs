// SPDX-License-Identifier: MIT OR Apache-2.0
//! Writing the system partitions (ADR-0058, step 2), for `install` and `update`: a system slot,
//! and the selector that starts one of them. Everything is flushed and read back, and a
//! partition's first block, without which nothing can start it, is written last.

use super::*;
use crate::boot_slots::{Menu, Slot};

const IO: &str = "disk error in a system partition";
const DIFFERS: &str = "a system partition does not read back as written";

/// The two images built into this program.
pub struct Images {
    pub selector: Image<'static>,
    pub system: Image<'static>,
}

/// The built-in images; `None` (after a message) when they are missing or wrong.
pub fn images() -> Option<Images> {
    let parse = |bytes| {
        let image = Image::parse(bytes)?;
        // Without a first block it could never be made startable.
        image.block(0).ok_or("the system image is not complete")?;
        Ok(image)
    };
    let both = parse(SELECTOR).and_then(|selector| {
        let system = parse(SYSTEM)?;
        Ok(Images { selector, system })
    });
    both.map_err(|why: &str| say!("installer: FAIL {why}: nothing written\n"))
        .ok()
}

fn open(block: Handle, part: u32) -> Result<BlockClient, &'static str> {
    BlockClient::open_with(block, &part.to_le_bytes())
}

fn slot_part(slot: Slot) -> u32 {
    [PART_SLOT_A, PART_SLOT_B][slot.index()]
}

/// Whether the image, and in a slot also the last MiB that belongs to its manifest (ADR-0058
/// section 5), have room in the partition.
fn fits(part: &BlockClient, image: &Image<'_>, spare: u64) -> Result<(), &'static str> {
    if part.read_only() {
        return Err("a system partition is read-only");
    }
    if part.block_count() < image.blocks + spare {
        return Err("the new system is too large for this disk's system partitions");
    }
    Ok(())
}

/// The manifest's place, in blocks.
const MANIFEST: u64 = (1 << 20) / BLOCK as u64;

/// Would the system have room in `slot`? Writes nothing.
pub fn check_slot(block: Handle, slot: Slot, images: &Images) -> Result<(), &'static str> {
    fits(&open(block, slot_part(slot))?, &images.system, MANIFEST)
}

/// Write the system into `slot`. Until the last block is written nothing can start it.
pub fn write_slot(block: Handle, slot: Slot, images: &Images) -> Result<(), &'static str> {
    let mut part = open(block, slot_part(slot))?;
    fits(&part, &images.system, MANIFEST)?;
    write_block(&mut part, 0, &[0; BLOCK])?;
    write_image(&mut part, &images.system, 1)?;
    write_first(&mut part, &images.system)
}

/// Make `slot` one that nothing can start.
pub fn clear_slot(block: Handle, slot: Slot) -> Result<(), &'static str> {
    write_block(&mut open(block, slot_part(slot))?, 0, &[0; BLOCK])
}

/// Whether `slot` holds a whole system: its first block is written last.
pub fn slot_whole(block: Handle, slot: Slot) -> Result<bool, &'static str> {
    let mut first = [0u8; BLOCK];
    open(block, slot_part(slot))?
        .read(0, &mut first)
        .map_err(|_| IO)?;
    Ok(first[510..512] == [0x55, 0xAA] && &first[82..90] == b"FAT32   ")
}

/// Write the selector except its first block, which gets the marker with the settings: until
/// [`finish_selector`] the disk does not start, and `update` finds the settings there.
pub fn write_selector(
    block: Handle,
    images: &Images,
    menu: Menu,
    settings: &Settings,
) -> Result<(), &'static str> {
    let mut esp = open(block, PART_ESP)?;
    fits(&esp, &images.selector, 0)?;
    let files = images
        .selector
        .selector_files(&menu.file(), &settings.file())
        .ok_or("the start menu has no place in the built-in image")?;
    let mut marker = [0u8; BLOCK];
    let sector = settings.marker();
    marker[..sector.len()].copy_from_slice(&sector);
    write_block(&mut esp, 0, &marker)?;
    write_image(&mut esp, &images.selector, 1)?;
    for (number, data) in &files {
        write_block(&mut esp, *number, data)?;
    }
    Ok(())
}

/// Make the disk startable.
pub fn finish_selector(block: Handle, images: &Images) -> Result<(), &'static str> {
    write_first(&mut open(block, PART_ESP)?, &images.selector)
}

/// Replace the selector's menu, `at` bytes from its start: one 512-byte sector changes.
pub fn write_menu(block: Handle, at: u64, menu: Menu) -> Result<(), &'static str> {
    let mut esp = open(block, PART_ESP)?;
    let number = at / BLOCK as u64;
    let mut data = [0u8; BLOCK];
    esp.read(number, &mut data).map_err(|_| IO)?;
    data[(at % BLOCK as u64) as usize..][..SECTOR].copy_from_slice(&menu.file());
    write_block(&mut esp, number, &data)
}

fn write_first(part: &mut BlockClient, image: &Image<'_>) -> Result<(), &'static str> {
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
fn write_image(part: &mut BlockClient, image: &Image<'_>, from: u64) -> Result<(), &'static str> {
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
fn write_block(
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
