// SPDX-License-Identifier: MIT OR Apache-2.0
//! `installer`: puts Toren OS on a disk (docs/INSTALLER.md, mode A: whole disk). The kernel
//! starts it for the shell's `install` command, and gives it the disk driver's `block`
//! endpoint only when booted from the "Install Toren OS" boot entry (the driver then runs in
//! install mode). Without that capability it explains how to get there and exits.
//!
//! `install` (no arguments) lists the disk, says exactly what would be erased and shows a
//! four-character code; nothing is written. The kernel makes the code, random and fixed for the
//! boot, and passes it first in the arguments (`<code> <typed>`). `install <code>`: the typed
//! text must be that code (case and spaces ignored); then, in this order, each step
//! flushed: erase the partition table, write the ESP image built into this program and read it
//! back, format TFS in the Toren partition and mount it again, write the new GPT, and read the
//! table back. A crash before the last step leaves a disk without a partition table, never a
//! table pointing at half-written partitions.
#![cfg_attr(target_os = "none", no_std)]
#![cfg_attr(target_os = "none", no_main)]

extern crate alloc;

#[cfg(not(target_os = "none"))]
extern crate std;

#[cfg(not(target_os = "none"))]
fn main() {}

#[cfg_attr(not(target_os = "none"), allow(dead_code))] // the host runs only its tests
mod image;

#[cfg(target_os = "none")]
#[path = "../../gpt.rs"]
#[allow(dead_code)] // shared with the drivers
mod gpt;

#[cfg(target_os = "none")]
#[path = "../../block-protocol.rs"]
#[allow(dead_code)] // shared with the drivers
mod blockproto;

#[cfg(target_os = "none")]
#[path = "../../tfs-protocol.rs"]
#[allow(dead_code)] // shared with the file service
mod protocol;

#[cfg(target_os = "none")]
#[path = "../../tfs-server/src/block.rs"]
#[allow(dead_code)] // shared with the file service
mod block;

#[cfg(target_os = "none")]
#[path = "../../tfs-server/src/access.rs"]
#[allow(dead_code)] // shared with the file service
mod access;

#[cfg(target_os = "none")]
#[path = "../../tfs-server/src/service.rs"]
#[allow(dead_code)] // shared with the file service
mod service;

#[cfg(target_os = "none")]
#[path = "../../tfs-server/src/heap.rs"]
mod heap;

/// The typed confirmation matches `expected` (the code): ASCII case and every space ignored.
/// An empty `expected` never matches.
#[cfg_attr(not(target_os = "none"), allow(dead_code))]
fn confirmed(typed: &str, expected: &str) -> bool {
    fn squash(s: &str) -> impl Iterator<Item = char> + '_ {
        s.chars()
            .filter(|c| !c.is_whitespace())
            .map(|c| c.to_ascii_lowercase())
    }
    squash(expected).next().is_some() && squash(typed).eq(squash(expected))
}

#[cfg(test)]
mod tests {
    use super::confirmed;

    #[test]
    fn confirmation_ignores_case_and_spaces_only() {
        assert!(confirmed("k7pq", "K7PQ"));
        assert!(confirmed(" k 7 P q ", "K7PQ"));
        assert!(!confirmed("K7P", "K7PQ"));
        assert!(!confirmed("K7PQK7PQ", "K7PQ"));
        assert!(confirmed("qemu harddisk", "QEMU HARDDISK"));
        assert!(confirmed(
            "  SanDisk SD8SBAT128G1002 ",
            "SanDisk SD8SBAT128G1002"
        ));
        assert!(confirmed(
            "sandisksd8sbat128g1002",
            "SanDisk SD8SBAT128G1002"
        ));
        assert!(!confirmed("SanDisk", "SanDisk SD8SBAT128G1002"));
        assert!(!confirmed("QEMU HARDDISK2", "QEMU HARDDISK"));
        assert!(!confirmed("yes", "QEMU HARDDISK"));
        assert!(!confirmed("", ""));
        assert!(!confirmed("   ", " "));
    }
}

#[cfg(target_os = "none")]
mod target {
    use crate::block::{BlockClient, call};
    use crate::blockproto::{
        self, D_COUNT, D_DRIVER, D_MODEL, D_SECTOR_SIZE, D_SECTORS, D_STATUS, D_TABLE, D_TOTAL,
        DESCRIBE_HEADER, ERASE, PART_ESP, PART_TOREN, R_FIRST, R_LAST, R_MBR_TYPE, R_NUMBER,
        R_TYPE, RECORD, TABLE,
    };
    use crate::gpt;
    use crate::image::{BLOCK, Image};
    use crate::service::Service;
    use alloc::string::String;
    use alloc::vec;
    use core::fmt::Write;
    use libtoren::wire::MAX_MESSAGE;
    use libtoren::{
        Endpoint, Handle, RandomQuality, clock_get, debug_write, exit, random_fill,
        startup::Startup,
    };
    use tfs::dev::BlockDevice;

    libtoren::entry!(run);

    /// The ESP image (`make esp-image`); empty in a build without it.
    static IMAGE: &[u8] = include_bytes!(concat!(env!("OUT_DIR"), "/esp.sparse"));

    /// The working thread's stack: TFS keeps block buffers on the stack.
    const STACK_BASE: u64 = 0x3000_1000;
    const STACK_SIZE: u64 = 256 * 1024;

    /// The typed confirmation, copied for the working thread before it starts.
    struct Typed(core::cell::UnsafeCell<([u8; 128], usize)>);
    // SAFETY: written once by the first thread before the working thread exists, then only read.
    unsafe impl Sync for Typed {}
    static TYPED: Typed = Typed(core::cell::UnsafeCell::new(([0; 128], 0)));

    macro_rules! say {
        ($($arg:tt)*) => {{
            let mut text = String::new();
            let _ = write!(text, $($arg)*);
            let _ = debug_write(&text);
        }};
    }

    fn run(start: Startup<'_>) -> u32 {
        let Some(block) = start.capability("block") else {
            let _ = debug_write(
                "installer: no disk access. Toren is installed only from the boot menu entry \
                 \"Install Toren OS\": restart, choose it, then run `install` again.\n",
            );
            return 2;
        };
        // `<code> <typed>`, from the kernel's `install` command.
        let typed = start.args().trim().as_bytes();
        if typed.len() > 128 {
            let _ = debug_write("installer: the typed text is too long\n");
            return 2;
        }
        // SAFETY: written once, before the only other thread exists.
        let copy = unsafe { &mut *TYPED.0.get() };
        copy.0[..typed.len()].copy_from_slice(typed);
        copy.1 = typed.len();
        if crate::heap::init().is_err() {
            let _ = debug_write("installer: FAIL no memory for the heap\n");
            return 1;
        }
        // SAFETY: the range is reserved for this stack and owned by the new thread only.
        let started = unsafe {
            libtoren::mem_map(STACK_BASE, STACK_SIZE, crate::heap::MAP_WRITE).and_then(|_| {
                libtoren::thread_create(
                    work_start as *const () as u64,
                    STACK_BASE + STACK_SIZE,
                    u64::from(block.raw()),
                )
            })
        };
        if started.is_err() {
            let _ = debug_write("installer: FAIL no working thread\n");
            return 1;
        }
        libtoren::thread_exit()
    }

    // Entered on a 16-aligned stack with no return address: align for the System V call.
    core::arch::global_asm!(
        ".global installer_work_start",
        "installer_work_start:",
        "and rsp, -16",
        "call {main}",
        "ud2",
        main = sym work_main,
    );
    unsafe extern "C" {
        #[link_name = "installer_work_start"]
        fn work_start();
    }

    extern "C" fn work_main(arg: u64) -> ! {
        // SAFETY: written before this thread was created, never again.
        let (bytes, len) = unsafe { &*TYPED.0.get() };
        let args = core::str::from_utf8(&bytes[..*len]).unwrap_or("");
        let (expected, typed) = args.split_once(' ').unwrap_or((args, ""));
        let code = match Handle::from_raw(arg as u32) {
            Ok(block) => install(block, expected, typed.trim()),
            Err(_) => 1,
        };
        exit(code)
    }

    /// The disk as `DESCRIBE` shows it.
    struct Disk {
        sectors: u64,
        sector_size: u64,
        table: u8,
        status: u8,
        partitions: u32,
        model: String,
        driver: String,
    }

    impl Disk {
        fn bytes(&self) -> u64 {
            self.sectors.saturating_mul(self.sector_size)
        }
        /// What the disk is called on screen: the model, or the driver's name without one.
        fn name(&self) -> &str {
            if self.model.is_empty() {
                &self.driver
            } else {
                &self.model
            }
        }
    }

    fn text(bytes: &[u8]) -> String {
        bytes
            .iter()
            .take_while(|&&b| b != 0)
            .map(|&b| b as char)
            .collect::<String>()
            .trim()
            .into()
    }

    fn u64_at(b: &[u8], at: usize) -> u64 {
        b.get(at..at + 8)
            .and_then(|s| s.try_into().ok())
            .map_or(0, u64::from_le_bytes)
    }

    fn u32_at(b: &[u8], at: usize) -> u32 {
        b.get(at..at + 4)
            .and_then(|s| s.try_into().ok())
            .map_or(0, u32::from_le_bytes)
    }

    /// `DESCRIBE`; with `list`, print the disk and its partitions.
    fn describe(block: Handle, list: bool) -> Result<Disk, u32> {
        let mut out = vec![0u8; MAX_MESSAGE];
        let len = crate::block::describe(block, 0, &mut out)?;
        let head = &out[..len.min(out.len())];
        if head.len() < DESCRIBE_HEADER {
            return Err(blockproto::ERR_MALFORMED);
        }
        let disk = Disk {
            sectors: u64_at(head, D_SECTORS),
            sector_size: u64::from(u32_at(head, D_SECTOR_SIZE)),
            table: head[D_TABLE],
            status: head[D_STATUS],
            partitions: u32_at(head, D_TOTAL),
            model: text(&head[D_MODEL..D_MODEL + 40]),
            driver: text(&head[D_DRIVER..D_DRIVER + 12]),
        };
        if !list {
            return Ok(disk);
        }
        say!(
            "Disk: {} ({}), {} bytes, {}-byte sectors\n",
            if disk.model.is_empty() {
                "no model name"
            } else {
                &disk.model
            },
            disk.driver,
            disk.bytes(),
            disk.sector_size
        );
        say!("  size: ");
        size(disk.bytes());
        say!("\n");
        let table = match disk.table {
            blockproto::TABLE_NONE => "none",
            blockproto::TABLE_GPT if disk.status == 0 => "GPT",
            blockproto::TABLE_GPT => "GPT (not intact)",
            blockproto::TABLE_MBR => "MBR",
            _ => "damaged",
        };
        say!(
            "  partition table: {table}, {} partition(s)\n",
            disk.partitions
        );
        let count = u32_at(head, D_COUNT) as usize;
        for r in head[DESCRIBE_HEADER..]
            .as_chunks::<RECORD>()
            .0
            .iter()
            .take(count.min(blockproto::RECORDS_MAX))
        {
            let mut kind = [0u8; 16];
            kind.copy_from_slice(&r[R_TYPE..R_TYPE + 16]);
            let name = if r[R_MBR_TYPE] != 0 {
                gpt::mbr_type_name(r[R_MBR_TYPE]).unwrap_or("unknown")
            } else {
                gpt::type_name(&kind).unwrap_or("unknown type")
            };
            let sectors = (u64_at(r, R_LAST) + 1).saturating_sub(u64_at(r, R_FIRST));
            say!("    {}: {name}, ", u32_at(r, R_NUMBER));
            size(sectors.saturating_mul(disk.sector_size));
            say!("\n");
        }
        if count < disk.partitions as usize {
            say!("    ... and {} more\n", disk.partitions as usize - count);
        }
        Ok(disk)
    }

    /// A size in MiB or GiB with one decimal.
    fn size(bytes: u64) {
        const MIB: u64 = 1 << 20;
        if bytes >= 1 << 30 {
            let tenths = bytes / ((1 << 30) / 10);
            say!("{}.{} GiB", tenths / 10, tenths % 10);
        } else {
            say!("{} MiB", bytes / MIB);
        }
    }

    fn warnings() {
        say!(
            "WARNING: Data on this disk will NOT be encrypted. Anyone with the disk can read \
             it. Do not store personal data. This is a test install: it is erased again when \
             Toren gets encryption (0.6).\n"
        );
    }

    fn install(block: Handle, expected: &str, typed: &str) -> u32 {
        let disk = match describe(block, typed.is_empty()) {
            Ok(disk) => disk,
            Err(code) => {
                say!("installer: FAIL the disk driver does not answer (error {code})\n");
                return 1;
            }
        };
        let Some(layout) = gpt::install_layout(disk.sector_size, disk.sectors) else {
            say!(
                "installer: the disk is too small (at least 1.3 GiB is needed): nothing written\n"
            );
            return 1;
        };
        if typed.is_empty() {
            say!("\nInstalling erases the WHOLE disk: ");
            if disk.partitions > 0 {
                say!(
                    "all {} partition(s) above and all their data are destroyed.\n",
                    disk.partitions
                );
            } else {
                say!("everything on it is destroyed.\n");
            }
            say!("New layout: EFI system partition ");
            size((layout.esp.1 + 1 - layout.esp.0) * disk.sector_size);
            say!(", Toren TFS partition ");
            size((layout.toren.1 + 1 - layout.toren.0) * disk.sector_size);
            say!("\n");
            warnings();
            say!("To erase {} (", disk.name());
            size(disk.bytes());
            say!(
                ") and install Toren OS, type this code (valid until restart):\n    install {expected}\n"
            );
            return 0;
        }
        if !crate::confirmed(typed, expected) {
            say!(
                "installer: \"{typed}\" is not the code that `install` shows: nothing was written\n"
            );
            return 2;
        }
        let image = match Image::parse(IMAGE) {
            Ok(image) if image.blocks * BLOCK as u64 == gpt::ESP_BYTES => image,
            Ok(_) => {
                say!(
                    "installer: FAIL the built-in ESP image has the wrong size: nothing written\n"
                );
                return 3;
            }
            Err(why) => {
                say!("installer: FAIL {why}: nothing written\n");
                return 3;
            }
        };
        warnings();
        say!("installer: installing Toren OS on {} ...\n", disk.name());
        match write_all(block, &disk, &image) {
            Ok(()) => {
                say!(
                    "installer: done. Toren OS is installed. Remove the USB stick and restart: \
                     the disk boots on its own (UEFI, Secure Boot off).\n"
                );
                0
            }
            Err(why) => {
                say!(
                    "installer: FAIL {why}. The disk has no valid partition table now: run \
                     `install` again.\n"
                );
                1
            }
        }
    }

    fn request(block: Handle, op: u32, payload: &[u8]) -> Result<(), &'static str> {
        call(&Endpoint(block), op, payload, None, &mut [])
            .map(|_| ())
            .map_err(|code| match code {
                blockproto::ERR_RANGE => "the disk changed since it was shown",
                blockproto::ERR_DENIED => "the driver is not in install mode",
                blockproto::ERR_READ_ONLY => "the disk is read-only",
                _ => "disk error",
            })
    }

    fn write_all(block: Handle, disk: &Disk, image: &Image<'_>) -> Result<(), &'static str> {
        // 1. Right before writing: the same disk as shown, then no partition table.
        let now = describe(block, false).map_err(|_| "the disk driver does not answer")?;
        if now.sectors != disk.sectors || now.model != disk.model {
            return Err("the disk changed since it was shown");
        }
        say!("installer: 1/5 erasing the partition table\n");
        request(block, ERASE, &disk.sectors.to_le_bytes())?;

        // 2. The ESP image, read back.
        say!("installer: 2/5 writing the EFI system partition\n");
        let mut esp = BlockClient::open_with(block, &PART_ESP.to_le_bytes())?;
        if esp.block_count() != image.blocks {
            return Err("the ESP has an unexpected size");
        }
        let zeros = vec![0u8; 16 * BLOCK];
        let mut back = vec![0u8; 16 * BLOCK];
        let io = |_| "disk error in the EFI system partition";
        for run in image.runs() {
            let mut at = run.first;
            let end = run.first + run.count;
            while at < end {
                let n = (end - at).min(16);
                let len = n as usize * BLOCK;
                let from = match run.data {
                    Some(data) => {
                        let off = (at - run.first) as usize * BLOCK;
                        &data[off..off + len]
                    }
                    None => &zeros[..len],
                };
                esp.write(at, from).map_err(io)?;
                at += n;
            }
        }
        esp.flush().map_err(io)?;
        for run in image.runs() {
            let mut at = run.first;
            let end = run.first + run.count;
            while at < end {
                let n = (end - at).min(16);
                let len = n as usize * BLOCK;
                esp.read(at, &mut back[..len]).map_err(io)?;
                let want = match run.data {
                    Some(data) => {
                        let off = (at - run.first) as usize * BLOCK;
                        &data[off..off + len]
                    }
                    None => &zeros[..len],
                };
                if back[..len] != *want {
                    return Err("the EFI system partition does not read back as written");
                }
                at += n;
            }
        }
        drop(esp);

        // 3. TFS in the Toren partition, then mounted again.
        say!("installer: 3/5 formatting the Toren partition (TFS)\n");
        let tfs = BlockClient::open_with(block, &PART_TOREN.to_le_bytes())?;
        let now = clock_get().unwrap_or(0);
        let created = Service::create(tfs, seed()?, now).map_err(|_| "formatting TFS failed")?;
        drop(created);
        let tfs = BlockClient::open_with(block, &PART_TOREN.to_le_bytes())?;
        Service::mount(tfs, now).map_err(|_| "the new TFS pool does not mount")?;

        // 4. The partition table.
        say!("installer: 4/5 writing the partition table\n");
        request(block, TABLE, &[])?;

        // 5. Read back.
        say!("installer: 5/5 checking\n");
        let done = describe(block, true).map_err(|_| "the disk driver does not answer")?;
        if done.table != blockproto::TABLE_GPT || done.status != 0 || done.partitions != 2 {
            return Err("the new partition table does not read back");
        }
        Ok(())
    }

    /// The pool and volume UUIDs and the directory-hash salt (as `tfs-server` makes them), from
    /// the kernel's random generator (ABI 0.25, TFS-026). Jitter-only seeding is accepted with a
    /// warning: none of these values is key material.
    fn seed() -> Result<[u8; 32], &'static str> {
        let mut out = [0; 32];
        match random_fill(&mut out).map_err(|_| "the kernel gave no random bytes")? {
            RandomQuality::Hardware => {}
            RandomQuality::JitterOnly => {
                let _ = debug_write(
                    "installer: WARNING no hardware random source: pool IDs and salt from timing jitter only\n",
                );
            }
        }
        Ok(out)
    }
}
