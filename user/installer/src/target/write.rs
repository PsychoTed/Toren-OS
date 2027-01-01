// SPDX-License-Identifier: MIT OR Apache-2.0
//! Writing the system partitions (ADR-0058, step 2), for `install` and `update`: a system slot,
//! and the selector that starts one of them, in the way of `../slot.rs`.

use super::*;
use crate::boot_slots::{Menu, Slot};
use crate::loader;
use crate::slot::{IO, SPARE, fits, write_block, write_first, write_image, write_system};
use alloc::vec::Vec;

/// Where the system's image is: above the apps (`apps.rs`).
const AT: u64 = 0x48_0000_0000;

/// The selector, built into this program, and the system, the boot file `system.image`.
pub struct Images {
    pub selector: Image<'static>,
    pub system: Image<'static>,
}

/// The system's image, where the boot loader put it. Checked before anything is written: it must be the one that this program was
/// built with, since a stick can be read wrongly.
fn system() -> Result<&'static [u8], &'static str> {
    use core::sync::atomic::{AtomicU64, Ordering};
    use sha2::{Digest, Sha256};
    /// Its length, when it was found to be right.
    static CHECKED: AtomicU64 = AtomicU64::new(0);

    let (len, digest) = SYSTEM_DIGEST.split_at(8);
    let len = u64::from_le_bytes(len.try_into().map_err(|_| "header")?);
    if len == 0 {
        return Err("no system image built in (run `make esp-image`)");
    }
    let at = libtoren::window(AT);
    // SAFETY: only used when that much is mapped. It is never unmapped, and nobody can write to it.
    let bytes = || unsafe { core::slice::from_raw_parts(at as *const u8, len as usize) };
    if CHECKED.load(Ordering::Acquire) == len {
        return Ok(bytes());
    }
    let raw = SYSTEM.load(Ordering::Acquire);
    let file = Handle::from_raw(raw).ok().filter(|_| raw != 0);
    let file = file.ok_or("the file system.image is missing on the stick")?;
    // SAFETY: nothing else in this program is at `AT` or above it.
    let pages = unsafe { libtoren::mem_map_object(file, at, false) }
        .map_err(|_| "no memory for what is on the stick")?;
    if pages != len.div_ceil(4096) || Sha256::digest(bytes())[..] != *digest {
        // SAFETY: just mapped, and not used any more.
        let _ = unsafe { libtoren::mem_unmap(at, pages * 4096) };
        return Err(
            "the system on the stick is damaged, or was not read correctly. Restart and try \
             again, or write the stick again",
        );
    }
    CHECKED.store(len, Ordering::Release);
    Ok(bytes())
}

/// The images; `None` (after a message) when they are missing or wrong.
pub fn images() -> Option<Images> {
    let parse = |bytes| {
        let image = Image::parse(bytes)?;
        // Without a first block it could never be made startable.
        image.block(0).ok_or("the system image is not complete")?;
        Ok(image)
    };
    let both = parse(SELECTOR).and_then(|selector| {
        let system = parse(system()?)?;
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

/// Would the system have room in `slot`, and could it start there? Writes nothing.
pub fn check_slot(
    block: Handle,
    slot: Slot,
    images: &Images,
    start: u8,
) -> Result<(), &'static str> {
    images.system.starts_from(start)?;
    fits(&open(block, slot_part(slot))?, &images.system, SPARE)
}

/// Write the system into `slot`, on a disk whose start partition has the number `start`. Until the
/// last block is written nothing can start it.
pub fn write_slot(
    block: Handle,
    slot: Slot,
    images: &Images,
    start: u8,
) -> Result<(), &'static str> {
    let named = images.system.starts_from(start)?;
    write_system(
        &mut open(block, slot_part(slot))?,
        &images.system,
        None,
        &named,
    )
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

impl loader::Blocks for BlockClient {
    fn blocks(&self) -> u64 {
        self.block_count()
    }

    fn read(&mut self, number: u64, data: &mut [u8; BLOCK]) -> Result<(), &'static str> {
        BlockDevice::read(self, number, data).map_err(|_| IO)
    }

    fn write(&mut self, number: u64, data: &[u8; BLOCK]) -> Result<(), &'static str> {
        write_block(self, number, data)
    }
}

/// The selector's image, to read its boot loader.
struct Packed<'a>(&'a Image<'a>);

impl loader::Blocks for Packed<'_> {
    fn blocks(&self) -> u64 {
        self.0.blocks
    }

    fn read(&mut self, number: u64, data: &mut [u8; BLOCK]) -> Result<(), &'static str> {
        match self.0.block(number) {
            Some(block) => data.copy_from_slice(block),
            None => data.fill(0),
        }
        Ok(())
    }

    fn write(&mut self, _: u64, _: &[u8; BLOCK]) -> Result<(), &'static str> {
        Err(IO)
    }
}

/// The boot loader for the disk's first partition, if it has another one of the same kind. Signed for Secure Boot it is Toren's own
/// (boot/selector), which starts the slots in another way than Limine: one in the place of the other could not start the version that
/// is on the disk.
pub fn newer_loader(block: Handle, images: &Images) -> Result<Option<Vec<u8>>, &'static str> {
    let new = loader::read(&mut Packed(&images.selector))?;
    let old = loader::read(&mut open(block, PART_ESP)?)?;
    let same_kind = loader::is_signed(&new) == loader::is_signed(&old);
    Ok((same_kind && new != old).then_some(new))
}

/// Put it there. The disk can start at every moment.
pub fn write_loader(block: Handle, new: &[u8]) -> Result<(), loader::Failure> {
    let mut esp = open(block, PART_ESP).map_err(loader::Failure::Kept)?;
    loader::replace(&mut esp, new)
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
