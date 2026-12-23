// SPDX-License-Identifier: MIT OR Apache-2.0
//! `installer`: puts Toren OS on a disk (docs/INSTALLER.md, mode A: whole disk). The kernel
//! starts it for the shell's `install` command, and gives it the disk driver's `block`
//! endpoint only when booted from the "Install Toren OS" boot entry (the driver then runs in
//! install mode). Without that capability it explains how to get there and exits.
//!
//! `install` (no arguments) lists the disk, says exactly what would be erased and shows a
//! four-character code; nothing is written. The kernel makes the code, random and fixed for the
//! boot, and passes it after the Argon2id budget (`argon2-kib=<n> <code> <typed>`).
//! `install <code>`: the typed text must be that code (case and spaces ignored); then the
//! questions on the lent console (`ask.rs`: the 24-word recovery key, four of its words typed
//! back, the password), still writing nothing; then, in this order, each step flushed: erase the
//! partition table, write the ESP image built into this program and read it back, format
//! encrypted TFS in the Toren partition and open it again with each secret, write the new GPT,
//! and read the table back. A crash before the last step leaves a disk without a partition table, never a
//! table pointing at half-written partitions.
//!
//! In the "Update Toren OS" boot (`mode=update` before the other arguments, the shell's
//! `update`) it replaces only the system on an installed disk (`target/update.rs`, ADR-0058
//! step 1).
#![cfg_attr(target_os = "none", no_std)]
#![cfg_attr(target_os = "none", no_main)]

extern crate alloc;

#[cfg(not(target_os = "none"))]
extern crate std;

#[cfg(not(target_os = "none"))]
fn main() {}

#[cfg_attr(not(target_os = "none"), allow(dead_code))] // the host runs only its tests
mod image;

#[cfg_attr(not(target_os = "none"), allow(dead_code))] // the host runs only its tests
mod secrets;

#[cfg_attr(not(target_os = "none"), allow(dead_code))] // the host runs only its tests
mod settings;

#[cfg(target_os = "none")]
mod ask;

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
    use crate::ask::{self, Console, Protection, Secrets, Stop};
    use crate::block::{BlockClient, call};
    use crate::blockproto::{
        self, D_COUNT, D_DRIVER, D_MODEL, D_SECTOR_SIZE, D_SECTORS, D_STATUS, D_TABLE, D_TOTAL,
        DESCRIBE_HEADER, ERASE, PART_ESP, PART_TOREN, R_FIRST, R_LAST, R_MBR_TYPE, R_NUMBER,
        R_TYPE, RECORD, TABLE,
    };
    use crate::gpt;
    use crate::image::{BLOCK, Image};
    use crate::service::{self, NewKeys, Service};
    use crate::settings::Settings;
    use alloc::string::String;
    use alloc::vec;
    use core::fmt::Write;
    use libtoren::wire::MAX_MESSAGE;
    use libtoren::{
        Endpoint, Handle, RandomQuality, debug_write, exit, file_time_ns, random_fill,
        startup::Startup,
    };
    use tfs::crypto::{Entropy, EntropyError};
    use tfs::dev::BlockDevice;
    use tfs::keys::{Argon2Params, Secret};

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

    /// The console (0 = none) and the Argon2id budget in KiB, set like `TYPED`.
    static CONSOLE: core::sync::atomic::AtomicU32 = core::sync::atomic::AtomicU32::new(0);
    static ARGON2_KIB: core::sync::atomic::AtomicU32 = core::sync::atomic::AtomicU32::new(0);
    /// The language and keyboard layout for `toren/boot.conf` (ADR-0028), up to 8 ASCII
    /// bytes each, set like `TYPED`; zero = the default (`en`, `us`).
    static LANG: core::sync::atomic::AtomicU64 = core::sync::atomic::AtomicU64::new(0);
    static KEYMAP: core::sync::atomic::AtomicU64 = core::sync::atomic::AtomicU64::new(0);
    /// `mode=update`, set like `TYPED`.
    static UPDATE: core::sync::atomic::AtomicBool = core::sync::atomic::AtomicBool::new(false);

    fn pack(code: &str) -> u64 {
        let mut b = [0u8; 8];
        let n = code.len().min(8);
        b[..n].copy_from_slice(&code.as_bytes()[..n]);
        u64::from_le_bytes(b)
    }

    fn unpack<'b>(value: u64, default: &'static str, buf: &'b mut [u8; 8]) -> &'b str {
        *buf = value.to_le_bytes();
        let n = buf.iter().position(|&b| b == 0).unwrap_or(8);
        match core::str::from_utf8(&buf[..n]) {
            Ok("") | Err(_) => default,
            Ok(code) => code,
        }
    }

    /// The boot settings of the running boot: what it was started with, or the defaults.
    fn running_settings() -> Settings {
        let (mut lang, mut keymap) = ([0; 8], [0; 8]);
        let lang = unpack(
            LANG.load(core::sync::atomic::Ordering::Acquire),
            "en",
            &mut lang,
        );
        let keymap = unpack(
            KEYMAP.load(core::sync::atomic::Ordering::Acquire),
            "us",
            &mut keymap,
        );
        Settings::new(lang, keymap).unwrap_or_default()
    }

    macro_rules! say {
        ($($arg:tt)*) => {{
            let mut text = String::new();
            let _ = write!(text, $($arg)*);
            let _ = debug_write(&text);
        }};
    }

    // After `say!`, which it uses.
    mod update;

    fn run(start: Startup<'_>) -> u32 {
        let Some(block) = start.capability("block") else {
            let _ = debug_write(
                "installer: no disk access. Toren is installed only from the boot menu entry \
                 \"Install Toren OS\": restart, choose it, then run `install` again.\n",
            );
            return 2;
        };
        // `[mode=update] argon2-kib=<budget> lang=<code> keymap=<code> <code> <typed>`, from the
        // kernel's `install` command; the `key=value` words come first, in any order.
        let mut args = start.args().trim();
        loop {
            let (word, rest) = args.split_once(' ').unwrap_or((args, ""));
            let Some((key, value)) = word.split_once('=') else {
                break;
            };
            match key {
                "mode" if value == "update" => {
                    UPDATE.store(true, core::sync::atomic::Ordering::Release)
                }
                "argon2-kib" => ARGON2_KIB.store(
                    value.parse().unwrap_or(0),
                    core::sync::atomic::Ordering::Release,
                ),
                "lang" => LANG.store(pack(value), core::sync::atomic::Ordering::Release),
                "keymap" => KEYMAP.store(pack(value), core::sync::atomic::Ordering::Release),
                _ => break,
            }
            args = rest.trim_start();
        }
        if let Some(console) = start.capability("console") {
            CONSOLE.store(console.raw(), core::sync::atomic::Ordering::Release);
        }
        let typed = args.as_bytes();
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
            libtoren::mem_map(
                libtoren::window(STACK_BASE),
                STACK_SIZE,
                crate::heap::MAP_WRITE,
            )
            .and_then(|_| {
                libtoren::thread_create(
                    work_start as *const () as u64,
                    libtoren::window(STACK_BASE) + STACK_SIZE,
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

    libtoren::thread_entry!("installer_work_start", work_main);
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
            Ok(block) if UPDATE.load(core::sync::atomic::Ordering::Acquire) => {
                update::update(block, expected, typed.trim())
            }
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
        /// The table is intact and has exactly the installer's two partitions. For the messages:
        /// the partition server decides by itself what it serves (`gpt::installed_layout`).
        installed: bool,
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
        let mut disk = Disk {
            sectors: u64_at(head, D_SECTORS),
            sector_size: u64::from(u32_at(head, D_SECTOR_SIZE)),
            table: head[D_TABLE],
            status: head[D_STATUS],
            partitions: u32_at(head, D_TOTAL),
            model: text(&head[D_MODEL..D_MODEL + 40]),
            driver: text(&head[D_DRIVER..D_DRIVER + 12]),
            installed: false,
        };
        let (records, _) = head[DESCRIBE_HEADER..].as_chunks::<RECORD>();
        let is = |number: usize, kind: &gpt::Guid, range: (u64, u64)| {
            records.get(number - 1).is_some_and(|r| {
                u32_at(r, R_NUMBER) == number as u32
                    && r[R_TYPE..R_TYPE + 16] == kind[..]
                    && (u64_at(r, R_FIRST), u64_at(r, R_LAST)) == range
            })
        };
        disk.installed = disk.table == blockproto::TABLE_GPT
            && disk.status == 0
            && disk.partitions == 2
            && gpt::install_layout(disk.sector_size, disk.sectors)
                .is_some_and(|l| is(1, &gpt::EFI_SYSTEM, l.esp) && is(2, &gpt::TOREN_TFS, l.toren));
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
        for r in records.iter().take(count.min(blockproto::RECORDS_MAX)) {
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
        for (bit, text) in gpt::MBR_PROBLEMS {
            if disk.status & bit != 0 {
                say!("    warning: {text}\n");
            }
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

    fn encryption_note() {
        say!(
            "After the code you choose: encrypted (recommended: a recovery key of 24 words to \
             write on paper, and a password you type at every start) or not encrypted.\n"
        );
    }

    /// Random bytes from the processor's generator only: the installer makes keys, and makes
    /// none without it (decision G; a timing-jitter seed is not enough for a master key).
    struct HardwareEntropy;

    impl Entropy for HardwareEntropy {
        fn fill(&mut self, buf: &mut [u8]) -> Result<(), EntropyError> {
            for chunk in buf.chunks_mut(256) {
                match random_fill(chunk) {
                    Ok(RandomQuality::Hardware) => {}
                    _ => return Err(EntropyError),
                }
            }
            Ok(())
        }
    }

    /// The Argon2id cost of the new password slot: the most this computer may spend
    /// (`argon2-kib`, half its free memory), at most TFS's default of 1 GiB.
    fn argon2_params() -> Option<Argon2Params> {
        service::password_params(ARGON2_KIB.load(core::sync::atomic::Ordering::Acquire))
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
            encryption_note();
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
        let Some(image) = esp_image() else {
            return 3;
        };
        let Some(params) = argon2_params() else {
            say!(
                "installer: this computer has too little free memory to protect a password \
                 (at least 128 MiB is needed): nothing written\n"
            );
            return 1;
        };
        let mut probe = [0u8; 32];
        let hardware = HardwareEntropy.fill(&mut probe).is_ok();
        probe.fill(0);
        if !hardware {
            say!(
                "installer: this computer has no hardware random number generator, so the \
                 installer cannot make keys it can vouch for: nothing written\n"
            );
            return 1;
        }
        let console = match CONSOLE.load(core::sync::atomic::Ordering::Acquire) {
            0 => None,
            raw => Handle::from_raw(raw).ok(),
        };
        let Some(console) = console.map(Console::open) else {
            say!(
                "installer: no console to ask for the recovery key and password: nothing written\n"
            );
            return 2;
        };
        let console = match console {
            Ok(c) => c,
            Err(_) => {
                say!("installer: FAIL the console cannot be read: nothing written\n");
                return 1;
            }
        };
        let protection = match ask::ask_install(&console, &mut HardwareEntropy) {
            Ok(s) => s,
            Err(Stop::Cancelled) => {
                say!("installer: cancelled: nothing was written\n");
                return 2;
            }
            Err(Stop::Failed(why)) => {
                say!("installer: FAIL {why}: nothing written\n");
                return 1;
            }
        };
        say!("installer: installing Toren OS on {} ...\n", disk.name());
        let secrets = match &protection {
            Protection::Encrypted(secrets) => Some(secrets),
            Protection::Plain => None,
        };
        match write_all(block, &disk, &image, secrets, params) {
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

    /// The built-in ESP image; `None` (after a message) when it is missing or wrong.
    fn esp_image() -> Option<Image<'static>> {
        match Image::parse(IMAGE) {
            Ok(image) if image.blocks * BLOCK as u64 == gpt::ESP_BYTES => Some(image),
            Ok(_) => {
                say!(
                    "installer: FAIL the built-in ESP image has the wrong size: nothing written\n"
                );
                None
            }
            Err(why) => {
                say!("installer: FAIL {why}: nothing written\n");
                None
            }
        }
    }

    const ESP_IO: &str = "disk error in the EFI system partition";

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
    fn write_image(
        esp: &mut BlockClient,
        image: &Image<'_>,
        from: u64,
    ) -> Result<(), &'static str> {
        pieces(image, from, |at, data| {
            esp.write(at, data).map_err(|_| ESP_IO)
        })?;
        esp.flush().map_err(|_| ESP_IO)?;
        let mut back = vec![0u8; 16 * BLOCK];
        pieces(image, from, |at, data| {
            let back = &mut back[..data.len()];
            esp.read(at, back).map_err(|_| ESP_IO)?;
            if back != data {
                return Err("the EFI system partition does not read back as written");
            }
            Ok(())
        })
    }

    /// Write one block, flush, and compare it with what reads back.
    fn write_block(
        esp: &mut BlockClient,
        number: u64,
        data: &[u8; BLOCK],
    ) -> Result<(), &'static str> {
        esp.write(number, data).map_err(|_| ESP_IO)?;
        esp.flush().map_err(|_| ESP_IO)?;
        let mut back = vec![0u8; BLOCK];
        esp.read(number, &mut back).map_err(|_| ESP_IO)?;
        if back != data {
            return Err("the EFI system partition does not read back as written");
        }
        Ok(())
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

    fn write_all(
        block: Handle,
        disk: &Disk,
        image: &Image<'_>,
        secrets: Option<&Secrets>,
        params: Argon2Params,
    ) -> Result<(), &'static str> {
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
        write_image(&mut esp, image, 0)?;

        // 2b. The boot tier (ADR-0028): the language and keyboard layout the unlock prompt
        // needs, written over the image's default `toren/boot.conf` in place, read back.
        let settings = running_settings();
        let (number, conf) = image
            .boot_conf(&settings)
            .ok_or("the boot settings (language, keyboard layout) are not valid")?;
        write_block(&mut esp, number, &conf)?;
        drop(esp);
        say!(
            "installer: boot settings: language {}, keyboard {}\n",
            settings.get("lang").unwrap_or("?"),
            settings.get("keymap").unwrap_or("?")
        );

        // 3. TFS in the Toren partition (encrypted unless the person chose otherwise), then
        // opened again (with each secret).
        let Some(secrets) = secrets else {
            say!("installer: 3/5 formatting the Toren partition (TFS, not encrypted)\n");
            let tfs = BlockClient::open_with(block, &PART_TOREN.to_le_bytes())?;
            let now = file_time_ns();
            drop(Service::create(tfs, seed()?, now).map_err(|_| "formatting TFS failed")?);
            let tfs = BlockClient::open_with(block, &PART_TOREN.to_le_bytes())?;
            Service::mount(tfs, now).map_err(|_| "the new TFS pool does not open")?;
            return finish(block);
        };
        say!("installer: 3/5 formatting the Toren partition (encrypted TFS)\n");
        let tfs = BlockClient::open_with(block, &PART_TOREN.to_le_bytes())?;
        let now = file_time_ns();
        let keys = NewKeys {
            recovery: &secrets.recovery,
            password: Some((&secrets.password, params)),
        };
        let created = Service::create_sealed(
            tfs,
            seed()?,
            keys,
            alloc::boxed::Box::new(HardwareEntropy),
            now,
        )
        .map_err(|_| "formatting TFS failed")?;
        drop(created);
        let limits = service::unlock_limits(params.m_kib);
        for secret in [
            Secret::Recovery(&secrets.recovery),
            Secret::Password(&secrets.password),
        ] {
            let tfs = BlockClient::open_with(block, &PART_TOREN.to_le_bytes())?;
            Service::unlock(
                tfs,
                secret,
                limits,
                alloc::boxed::Box::new(HardwareEntropy),
                now,
            )
            .map_err(|_| "the new TFS pool does not open with the recovery key and password")?;
        }

        finish(block)
    }

    /// Steps 4 and 5: the partition table, read back.
    fn finish(block: Handle) -> Result<(), &'static str> {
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
