// SPDX-License-Identifier: MIT OR Apache-2.0
//! `update` (ADR-0058, step 1): replaces the system on a disk the installer made with the one on
//! the stick, and leaves the user's files alone. The system is the whole EFI system partition;
//! the partition server serves the Toren partition read-only in this boot, and the driver keeps
//! the partition table locked.
//!
//! Before anything is written: the disk has exactly the installer's layout, this Toren can use
//! the disk's TFS (`check_files`), and the old `toren/boot.conf` was read. Then, each step
//! flushed and read back: a marker with the boot settings over the first block (`settings.rs`),
//! the rest of the image, and at last the image's own first block. Cut off in between, the disk
//! does not start; running `update` again finds the settings in the marker and finishes.

use super::*;
use tfs::keys::read_area;
use tfs::pool::{Pool, PoolError};

/// The EFI system partition for the FAT reader.
struct Esp(BlockClient);

impl foreign_fs::Disk for Esp {
    fn size(&self) -> u64 {
        self.0.block_count() * BLOCK as u64
    }

    fn read_block(&mut self, offset: u64, buf: &mut [u8]) -> Result<(), foreign_fs::IoError> {
        let mut block = [0u8; BLOCK];
        let to = buf.len();
        if to > BLOCK || !offset.is_multiple_of(BLOCK as u64) {
            return Err(foreign_fs::IoError);
        }
        self.0
            .read(offset / BLOCK as u64, &mut block)
            .map_err(|_| foreign_fs::IoError)?;
        buf.copy_from_slice(&block[..to]);
        Ok(())
    }
}

/// Where the boot settings come from.
#[derive(Clone, Copy, PartialEq, Eq)]
enum From {
    /// The disk's `toren/boot.conf`.
    Disk,
    /// The marker of an update that was cut off.
    CutOff,
    /// Nothing readable on the disk: this boot's.
    ThisBoot,
}

/// Can this Toren (the same TFS code as in the image it writes) use the files on the disk?
/// Only the unencrypted parts are read: labels, superblocks with their feature bits, key area.
fn check_files(block: Handle) -> Result<(), &'static str> {
    const UNUSABLE: &str = "this version of Toren OS cannot use the files on the disk: they were \
                            written by a newer version, or the file system is damaged";
    const IO: &str = "disk error while checking the files";
    let mut tfs = BlockClient::open_with(block, &PART_TOREN.to_le_bytes())?;
    let (geometry, uuid, keys) = {
        let (mut pool, _) = Pool::open(&mut tfs).map_err(|e| match e {
            PoolError::Io(_) => IO,
            _ => UNUSABLE,
        })?;
        // Features this version may only read are not enough.
        pool.check_writable().map_err(|_| UNUSABLE)?;
        let keys = pool.has_key_area().map_err(|_| IO)?;
        let label = pool.label();
        (label.geometry, label.pool_uuid, keys)
    };
    if keys {
        read_area(&mut tfs, &geometry, &uuid).map_err(|_| UNUSABLE)?;
    }
    Ok(())
}

/// The boot settings of the system on the disk.
fn old_settings(block: Handle) -> Result<(Settings, From), &'static str> {
    let mut esp = BlockClient::open_with(block, &PART_ESP.to_le_bytes())?;
    if esp.read_only() {
        return Err("the disk is read-only");
    }
    let mut first = [0u8; BLOCK];
    esp.read(0, &mut first).map_err(|_| ESP_IO)?;
    if let Some(settings) = Settings::from_marker(&first) {
        return Ok((settings, From::CutOff));
    }
    const PATH: &str = "/toren/boot.conf";
    let mut file = [0u8; BLOCK];
    let read = foreign_fs::Volume::open(Esp(esp)).and_then(|mut v| {
        // The kernel ignores a longer file too.
        let size = v.metadata(PATH)?.size;
        let len = if size > BLOCK as u64 { 0 } else { BLOCK };
        v.read(PATH, 0, &mut file[..len])
    });
    Ok(match read {
        Ok(len) => (Settings::parse(&file[..len]), From::Disk),
        Err(_) => (Settings::default(), From::ThisBoot),
    })
}

pub fn update(block: Handle, expected: &str, typed: &str) -> u32 {
    let list = typed.is_empty();
    let disk = match describe(block, list) {
        Ok(disk) => disk,
        Err(code) => {
            say!("installer: FAIL the disk driver does not answer (error {code})\n");
            return 1;
        }
    };
    if !disk.installed {
        say!(
            "\ninstaller: there is no complete Toren OS installation on this disk to update: \
             nothing was written.\nAn update needs an intact partition table with exactly the two \
             partitions the installer makes. To install from the beginning, which erases the \
             disk, restart and choose \"Install Toren OS\".\n"
        );
        return 1;
    }
    let Some(image) = esp_image() else {
        return 3;
    };
    let found = check_files(block).and_then(|()| old_settings(block));
    let (mut settings, from) = match found {
        Ok(found) => found,
        Err(why) => {
            say!("installer: {why}: nothing was written\n");
            return 1;
        }
    };
    let running = running_settings();
    for key in ["lang", "keymap"] {
        if let (None, Some(value)) = (settings.get(key), running.get(key)) {
            settings.set(key, value);
        }
    }
    if list {
        say!("\nUpdating replaces the system on {} (", disk.name());
        size(disk.bytes());
        say!(
            ") with the one on this USB stick. Your files, settings and password stay as they \
             are.\n"
        );
        match from {
            From::Disk => {}
            From::CutOff => say!("An earlier update of this disk was cut off: this finishes it.\n"),
            From::ThisBoot => say!(
                "The old system cannot be read, so the start settings are taken from this start.\n"
            ),
        }
        say!(
            "At start: language {}, keyboard {}.\n\
             Keep the power on. If it is cut during the update, the disk does not start until \
             you have run the update from the stick again.\n\
             To update, type this code (valid until restart):\n    update {expected}\n",
            settings.get("lang").unwrap_or("?"),
            settings.get("keymap").unwrap_or("?")
        );
        return 0;
    }
    if !crate::confirmed(typed, expected) {
        say!("installer: \"{typed}\" is not the code that `update` shows: nothing was written\n");
        return 2;
    }
    let conf = image.boot_conf(&settings);
    let boot = image
        .block(0)
        .and_then(|b| <&[u8; BLOCK]>::try_from(b).ok());
    let (Some((number, conf)), Some(boot)) = (conf, boot) else {
        say!("installer: FAIL the built-in ESP image is not complete: nothing written\n");
        return 3;
    };
    let mut esp = match BlockClient::open_with(block, &PART_ESP.to_le_bytes()) {
        Ok(esp) if esp.block_count() == image.blocks => esp,
        _ => {
            say!("installer: FAIL the EFI system partition cannot be opened: nothing written\n");
            return 1;
        }
    };
    say!("installer: updating Toren OS on {} ...\n", disk.name());
    let mut marker = [0u8; BLOCK];
    let sector = settings.marker();
    marker[..sector.len()].copy_from_slice(&sector);
    let mut write = || {
        say!("installer: 1/3 marking the old system as replaced\n");
        write_block(&mut esp, 0, &marker)?;
        say!("installer: 2/3 writing the new system\n");
        write_image(&mut esp, &image, 1)?;
        write_block(&mut esp, number, &conf)?;
        say!("installer: 3/3 making it startable\n");
        write_block(&mut esp, 0, boot)
    };
    match write() {
        Ok(()) => {
            say!("installer: done. Toren OS is updated. Remove the USB stick and restart.\n");
            0
        }
        Err(why) => {
            say!(
                "installer: FAIL {why}. The disk may not start until `update` has been run \
                 again. Your files were not touched.\n"
            );
            1
        }
    }
}
