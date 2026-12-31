// SPDX-License-Identifier: MIT OR Apache-2.0
//! `installer`: puts Toren OS on a disk (docs/INSTALLER.md; mode A: whole disk, mode B: beside other
//! systems, `target/place.rs`). The kernel
//! starts it for the shell's `install` command, and gives it the disk driver's `block`
//! endpoint only when booted from the "Install Toren OS" boot entry (the driver then runs in
//! install mode). Without that capability it explains how to get there and exits.
//!
//! `install` (no arguments) lists the disk, says exactly what would be erased and shows a
//! four-character code; nothing is written. With several disks it lists them all, by model, size,
//! partitions and the names of the volumes, and the person says which one with its number
//! (`install 2`, then `install 2 <code>`; `target/disks.rs`). The kernel makes the code, random and fixed for the
//! boot, and passes it after the Argon2id budget (`argon2-kib=<n> <code> <typed>`).
//! `install <code>`: the typed text must be that code (case and spaces ignored); then the
//! questions on the lent console (`ask.rs`: the 24-word recovery key, four of its words typed
//! back, the password), still writing nothing; then, in this order, each step flushed: erase the
//! partition table, write the system slot and the selector built into this program (ADR-0058, step
//! 2) and read them back, format encrypted TFS in the Toren partition and open it again with each secret, install the apps that
//! come with Toren (`target/apps.rs`), write the new GPT, and read the table back. A crash before the last step leaves a disk without a partition table, never a
//! table pointing at half-written partitions.
//!
//! In the "Update Toren OS" boot (`mode=update` before the other arguments, the shell's
//! `update`) it replaces only the system on an installed disk (`target/update.rs`, ADR-0058).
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

// For its tests: the programs in `boot/selector` that use it have none.
#[cfg(test)]
#[path = "../../boot-list.rs"]
mod boot_list;
#[allow(dead_code)] // shared with the partition server
#[path = "../../boot-slots.rs"]
mod boot_slots;

#[cfg(target_os = "none")]
#[path = "../../volume-label.rs"]
#[allow(dead_code)] // the partition server reads the names
mod volume_label;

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
#[path = "../../wifi-protocol.rs"]
#[allow(dead_code)] // the driver VM's host answers the rest
mod wifi;

#[cfg(target_os = "none")]
#[path = "../../tfs-server/src/block.rs"]
#[allow(dead_code)] // shared with the file service
mod block;

#[cfg(target_os = "none")]
#[path = "../../tfs-server/src/together.rs"]
mod together;

#[cfg(target_os = "none")]
mod slot;

#[cfg(target_os = "none")]
#[path = "../../tfs-server/src/access.rs"]
#[allow(dead_code)] // shared with the file service
mod access;

#[cfg(target_os = "none")]
#[path = "../../tfs-server/src/service.rs"]
#[allow(dead_code)] // shared with the file service
mod service;

// The package service's, which gives back what unpacking the apps needed.
#[cfg(target_os = "none")]
#[path = "../../packages/src/heap.rs"]
mod heap;

#[cfg(target_os = "none")]
#[path = "../../packages/src/lock.rs"]
mod lock;

#[cfg(target_os = "none")]
#[path = "../../packages/src/disk.rs"]
#[allow(dead_code)] // shared with the package service
mod disk;

#[cfg_attr(not(target_os = "none"), allow(dead_code))]
mod commands;

#[cfg(target_os = "none")]
mod target {
    use crate::ask::{self, Console, Protection, Secrets, Stop};
    use crate::block::{BlockClient, call};
    use crate::blockproto::{
        self, D_COUNT, D_DRIVER, D_MODEL, D_SECTOR_SIZE, D_SECTORS, D_STATUS, D_TABLE, D_TOTAL,
        D_UPDATE, DESCRIBE_HEADER, ERASE, LABEL, PART_ESP, PART_OLD_ESP, PART_SLOT_A, PART_SLOT_B,
        PART_TOREN, R_FIRST, R_LAST, R_MBR_TYPE, R_NAME, R_NUMBER, R_TYPE, RECORD, TABLE,
    };
    use crate::boot_slots::{Menu, Other, SECTOR, Slot, USUAL_NUMBERS};
    use crate::gpt;
    use crate::image::{BLOCK, Image};
    use crate::secrets::confirmed;
    use crate::service::{self, NewKeys, Service};
    use crate::settings::Settings;
    use crate::together::WritesTogether;
    use crate::volume_label;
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
    use toren_setup::Phase;

    /// The partition for TFS. Setup writes a lot in small pieces, which USB sticks are often slow at.
    type Pool = WritesTogether<BlockClient>;

    libtoren::entry!(run);

    /// The two images of `make esp-image`; empty in a build without them.
    static SELECTOR: &[u8] = include_bytes!(concat!(env!("OUT_DIR"), "/selector.sparse"));
    static SYSTEM: &[u8] = include_bytes!(concat!(env!("OUT_DIR"), "/system.sparse"));

    /// The working thread's stack: TFS keeps block buffers on the stack, and checking signatures needs much too.
    const STACK_BASE: u64 = 0x3000_1000;
    const STACK_SIZE: u64 = 1024 * 1024;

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
    /// `card`: a network card is not fully shielded (1), or reaches all memory (2). Set like `TYPED`.
    static CARD: core::sync::atomic::AtomicU32 = core::sync::atomic::AtomicU32::new(0);
    /// The disk is a USB disk, and the installed system is to look for it there and nowhere else
    /// (`disk` in `toren/boot.conf`).
    static USB_DISK: core::sync::atomic::AtomicBool = core::sync::atomic::AtomicBool::new(false);
    /// That disk is the stick which the computer was started from.
    static STICK: core::sync::atomic::AtomicBool = core::sync::atomic::AtomicBool::new(false);
    /// The person does not want such a card used (`cards` in `toren/boot.conf`, ADR-0067).
    static ONLY_SHIELDED: core::sync::atomic::AtomicBool =
        core::sync::atomic::AtomicBool::new(false);
    /// `mode=update`, set like `TYPED`.
    static UPDATE: core::sync::atomic::AtomicBool = core::sync::atomic::AtomicBool::new(false);
    /// The apps that come with Toren (0 = none), set like `TYPED`.
    static APPS: core::sync::atomic::AtomicU32 = core::sync::atomic::AtomicU32::new(0);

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
        let mut settings = Settings::new(lang, keymap).unwrap_or_default();
        if USB_DISK.load(core::sync::atomic::Ordering::Acquire) {
            settings.set("disk", "usb");
        }
        if ONLY_SHIELDED.load(core::sync::atomic::Ordering::Acquire) {
            settings.set("cards", "shielded");
        }
        settings
    }

    macro_rules! say {
        ($($arg:tt)*) => {{
            let mut text = String::new();
            let _ = write!(text, $($arg)*);
            let _ = debug_write(&text);
        }};
    }

    // After `say!`, which it uses.
    mod apps;
    mod disks;
    mod partitions;
    mod place;
    mod update;
    mod window;
    mod write;

    fn run(start: Startup<'_>) -> u32 {
        if let Some(window) = start.capability(window::CAP) {
            window::ENDPOINT.store(window.raw(), core::sync::atomic::Ordering::Release);
        }
        if let Some(power) = start.capability("power") {
            window::POWER.store(power.raw(), core::sync::atomic::Ordering::Release);
        }
        // The window says itself that there is no disk.
        if !disks::take(&start) && start.capability(window::CAP).is_none() {
            let has = |wanted| start.args().split(' ').any(|word| word == wanted);
            if has("disk=stick") {
                let _ = debug_write(
                    "installer: the stick that the computer was started from was not found again: \
                     nothing was written. The ISO must be written to it as an image (in Rufus: \"DD \
                     image\"), and no other stick with the same ISO may be connected.\n",
                );
                return 2;
            }
            if has("disk=usb") {
                let _ = debug_write(
                    "installer: no USB disk, or more than one: nothing was written. Connect only \
                     the disk that Toren is to be on, beside the stick that you start from, and \
                     restart.\n",
                );
                return 2;
            }
            let _ = debug_write(
                "installer: no disk access. Toren is installed only from the boot menu entry \
                 \"Install Toren OS\": restart, choose it, then run `install` again.\n",
            );
            return 2;
        }
        // `[mode=update] [disk=usb|stick] argon2-kib=<budget> lang=<code> keymap=<code> <code> <typed>`, from the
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
                "card" => CARD.store(
                    if value == "all" { 2 } else { 1 },
                    core::sync::atomic::Ordering::Release,
                ),
                "disk" => {
                    let stick = value == "stick";
                    STICK.store(stick, core::sync::atomic::Ordering::Release);
                    USB_DISK.store(
                        stick || value == "usb",
                        core::sync::atomic::Ordering::Release,
                    );
                }
                "keymap" => KEYMAP.store(pack(value), core::sync::atomic::Ordering::Release),
                _ => break,
            }
            args = rest.trim_start();
        }
        if let Some(console) = start.capability("console") {
            CONSOLE.store(console.raw(), core::sync::atomic::Ordering::Release);
        }
        if let Some(apps) = start.capability("apps") {
            APPS.store(apps.raw(), core::sync::atomic::Ordering::Release);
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
                    0,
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

    extern "C" fn work_main(_: u64) -> ! {
        // SAFETY: written before this thread was created, never again.
        let (bytes, len) = unsafe { &*TYPED.0.get() };
        let args = core::str::from_utf8(&bytes[..*len]).unwrap_or("");
        let (expected, typed) = args.split_once(' ').unwrap_or((args, ""));
        let window = window::ENDPOINT.load(core::sync::atomic::Ordering::Acquire);
        if let (1.., Ok(window)) = (window, Handle::from_raw(window)) {
            exit(window::serve(window, expected));
        }
        let update = UPDATE.load(core::sync::atomic::Ordering::Acquire);
        let code = match disks::choose(typed.trim(), update) {
            Ok((block, typed)) if update => update::update(block, expected, typed),
            Ok((block, typed)) => install(block, expected, typed),
            Err(code) => code,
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
        /// Update mode: what the partition server found and will serve (`UPDATE_*`).
        update: u8,
        /// Windows made partitions on it.
        windows: bool,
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

    /// The name in a partition's entry (UTF-16). Anyone may have written it, so nothing in it can
    /// control the screen.
    fn partition_name(name: &[u8]) -> String {
        let units = name
            .as_chunks::<2>()
            .0
            .iter()
            .map(|&u| u16::from_le_bytes(u));
        char::decode_utf16(units.take_while(|&u| u != 0))
            .map(|c| match c {
                Ok(c) if c.is_alphanumeric() || c == ' ' || c.is_ascii_graphic() => c,
                _ => '?',
            })
            .collect::<String>()
            .trim()
            .into()
    }

    /// `DESCRIBE`; with `list`, print the disk and its partitions.
    fn describe(block: Handle, list: bool) -> Result<Disk, u32> {
        let mut out = vec![0u8; MAX_MESSAGE];
        let len = crate::block::describe(block, 0, &mut out)?;
        let head = &out[..len.min(out.len())];
        if head.len() < DESCRIBE_HEADER {
            return Err(blockproto::ERR_MALFORMED);
        }
        let (records, _) = head[DESCRIBE_HEADER..].as_chunks::<RECORD>();
        let disk = Disk {
            sectors: u64_at(head, D_SECTORS),
            sector_size: u64::from(u32_at(head, D_SECTOR_SIZE)),
            table: head[D_TABLE],
            status: head[D_STATUS],
            partitions: u32_at(head, D_TOTAL),
            model: text(&head[D_MODEL..D_MODEL + 40]),
            driver: text(&head[D_DRIVER..D_DRIVER + 12]),
            update: head[D_UPDATE],
            windows: records
                .iter()
                .any(|r| r[R_TYPE..R_TYPE + 16] == gpt::MS_RESERVED),
        };
        if !list {
            return Ok(disk);
        }
        say!(
            "{}: {} ({}), {} bytes, {}-byte sectors\n",
            disks::Heading,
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
            // A volume on the whole disk looks like this.
            blockproto::TABLE_MBR if disk.partitions == 0 => "none",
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
            let label = partition_name(&r[R_NAME..R_NAME + 72]);
            if !label.is_empty() {
                say!(" \"{label}\"");
            }
            say!("{}\n", volume(block, u32_at(r, R_NUMBER)));
        }
        if disk.partitions == 0 {
            let volume = volume(block, 0);
            if !volume.is_empty() {
                say!("    the whole disk{volume}\n");
            }
        }
        partitions::list_free(block, disk.sector_size);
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

    /// The file system in partition `number`, and the name that its user gave it. Both are "" if not known.
    fn volume_parts(block: Handle, number: u32) -> (&'static str, String) {
        let none = ("", String::new());
        let mut out = [0u8; 1 + volume_label::NAME_MAX];
        let payload = number.to_le_bytes();
        let Ok(len) = call(&Endpoint(block), LABEL, &payload, None, &mut out) else {
            return none;
        };
        let Some((&kind, name)) = out.get(..len).and_then(<[u8]>::split_first) else {
            return none;
        };
        // The partition server lets nothing through that controls the screen.
        let name = core::str::from_utf8(name).unwrap_or("");
        (volume_label::Kind::from_byte(kind).name(), name.into())
    }

    /// The same for the end of a line.
    fn volume(block: Handle, number: u32) -> String {
        let mut text = String::new();
        let (kind, name) = volume_parts(block, number);
        if !kind.is_empty() {
            let _ = write!(text, ", {kind}");
        }
        if !name.is_empty() {
            let _ = write!(text, ", named \"{name}\"");
        }
        text
    }

    /// A size in MiB or GiB with one decimal.
    struct Size(u64);

    impl core::fmt::Display for Size {
        fn fmt(&self, f: &mut core::fmt::Formatter<'_>) -> core::fmt::Result {
            const MIB: u64 = 1 << 20;
            if self.0 >= 1 << 30 {
                let tenths = self.0 / ((1 << 30) / 10);
                write!(f, "{}.{} GiB", tenths / 10, tenths % 10)
            } else {
                write!(f, "{} MiB", self.0 / MIB)
            }
        }
    }

    fn size(bytes: u64) {
        say!("{}", Size(bytes));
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
        if let Some(change) = crate::commands::parse(typed) {
            return partitions::change(block, &disk, change, expected);
        }
        let Some(layout) = gpt::install_layout(disk.sector_size, disk.sectors) else {
            say!(
                "installer: the disk is too small (at least 1.6 GiB is needed): nothing written\n"
            );
            return 1;
        };
        let stick = STICK.load(core::sync::atomic::Ordering::Acquire);
        // The stick has only the ISO on it.
        let space = match place::look(block, stick || disk.partitions == 0) {
            Ok(space) => space,
            Err(why) => {
                say!("installer: FAIL {why}: nothing written\n");
                return 1;
            }
        };
        if space == place::Space::Finish {
            return place::finish_cut_off(block, &disk, expected, typed);
        }
        if typed.is_empty() {
            if stick {
                say!(
                    "\nThis is the stick that you started from. Toren will run from it and keep \
                     apps, files and settings on it. The disks inside the computer are not used.\n\
                     To install Toren from this stick again later, write the ISO to it again.\n"
                );
            }
            if let place::Space::Room(room) = &space {
                room.explain(&disk, expected);
                return 0;
            }
            place::explain_no_room(&space);
            say!("\nInstalling erases the WHOLE disk: ");
            if disk.partitions > 0 {
                say!(
                    "all {} partition(s) above and all their data are destroyed.\n",
                    disk.partitions
                );
            } else {
                say!("everything on it is destroyed.\n");
            }
            let sized = |range: gpt::Range| size((range.1 + 1 - range.0) * disk.sector_size);
            say!("New layout: EFI system partition ");
            sized(layout.esp);
            for (name, slot) in ["A", "B"].iter().zip(layout.slots.into_iter().flatten()) {
                say!(", system slot {name} ");
                sized(slot);
            }
            say!(", Toren TFS partition ");
            sized(layout.toren);
            say!("\n");
            if !stick && place::worth_asking(&disk, layout.esp.0, layout.toren.1) {
                say!(
                    "After the code you can give Toren a part of the disk and leave the rest free.\n"
                );
            }
            encryption_note();
            say!("To make partitions first: `install partitions`.\n");
            say!("To erase {} (", disk.name());
            size(disk.bytes());
            say!(
                ") and install Toren OS, type this code (valid until restart):\n    install {}\n",
                disks::Command(expected)
            );
            return 0;
        }
        if !confirmed(typed, expected) {
            say!(
                "installer: \"{typed}\" is not the code that `install` shows: nothing was written\n"
            );
            return 2;
        }
        let Some(images) = write::images() else {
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
        let card = CARD.load(core::sync::atomic::Ordering::Acquire);
        let answers = || {
            let place = place::ask(&console, &disk, &space, &layout, stick)?;
            let used = card == 0 || ask::use_network_card(&console, card == 2)?;
            let protection = ask::ask_install(&console, &mut HardwareEntropy)?;
            if place.asked {
                let encrypted = matches!(protection, Protection::Encrypted(_));
                ask::confirm_plan(&console, &place.plan(&disk, encrypted), expected)?;
            }
            Ok((place, used, protection))
        };
        let (place, protection) = match answers() {
            Ok((place, used, protection)) => {
                ONLY_SHIELDED.store(!used, core::sync::atomic::Ordering::Release);
                (place, protection)
            }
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
        match write_all(block, &disk, &place, &images, secrets, params) {
            Ok(()) => {
                if stick {
                    say!(
                        "installer: done. Toren OS now runs from this stick. Leave it in and \
                         restart from it as before (UEFI, Secure Boot off).\n"
                    );
                } else if USB_DISK.load(core::sync::atomic::Ordering::Acquire) {
                    say!(
                        "installer: done. Toren OS is installed on the USB disk. Restart without \
                         the stick that you started from, and choose the USB disk in the \
                         computer's own boot menu (UEFI, Secure Boot off).\n"
                    );
                } else if place.room.is_some() {
                    say!(
                        "installer: done. Toren OS is installed beside what was on the disk. {}\n",
                        place::NEXT_STEP
                    );
                } else {
                    say!(
                        "installer: done. Toren OS is installed. Remove the USB stick and restart: \
                         the disk boots on its own (UEFI, Secure Boot off).\n"
                    );
                }
                0
            }
            Err(why) if place.room.is_some() => {
                say!(
                    "installer: FAIL {why}. Nothing that was on the disk has been changed. Run \
                     `install` again: it starts over, or finishes what is left.\n"
                );
                1
            }
            Err(why) => {
                say!(
                    "installer: FAIL {why}. The disk has no valid partition table now: run \
                     `install` again{}.\n",
                    if stick {
                        " before you restart, or write the ISO to the stick again"
                    } else {
                        ""
                    }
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

    fn write_all(
        block: Handle,
        disk: &Disk,
        place: &place::Place,
        images: &write::Images,
        secrets: Option<&Secrets>,
        params: Argon2Params,
    ) -> Result<(), &'static str> {
        // 1. Right before writing: the same disk as shown, then no partition table.
        let now = describe(block, false).map_err(|_| "the disk driver does not answer")?;
        if now.sectors != disk.sectors || now.model != disk.model {
            return Err("the disk changed since it was shown");
        }
        place.take(block, disk)?;

        // 2. The system in slot A, and the selector that starts it, with the language and
        // keyboard layout the unlock prompt needs in `toren/boot.conf` (the boot tier, ADR-0028).
        // Slot B stays empty until the first update. All of it read back.
        say!("installer: 2/5 writing the system\n");
        window::phase(Phase::WritesSystem, 255);
        let settings = running_settings();
        let (start, numbers) = place.numbers();
        let menu = Menu {
            usual: Slot::A,
            other: Other::Nothing,
            numbers,
            windows: place.room.is_some() && disk.windows,
        };
        write::write_slot(block, Slot::A, images, start)?;
        write::clear_slot(block, Slot::B)?;
        write::write_selector(block, images, menu, &settings)?;
        write::finish_selector(block, images)?;
        say!(
            "installer: boot settings: language {}, keyboard {}\n",
            settings.get("lang").unwrap_or("?"),
            settings.get("keymap").unwrap_or("?")
        );

        // 3. TFS in the Toren partition (encrypted unless the person chose otherwise), then
        // opened again (with each secret).
        let Some(secrets) = secrets else {
            say!("installer: 3/5 formatting the Toren partition (TFS, not encrypted)\n");
            window::phase(Phase::Formats, 255);
            let tfs = open_pool(block)?;
            let now = file_time_ns();
            drop(Service::create(tfs, seed()?, now).map_err(|_| "formatting TFS failed")?);
            let tfs = open_pool(block)?;
            let mut files =
                Service::mount(tfs, now).map_err(|_| "the new TFS pool does not open")?;
            window::save_choices(&mut files);
            apps::install(&mut files);
            apps::want(&mut files);
            return finish(block, place.partitions(disk));
        };
        say!("installer: 3/5 formatting the Toren partition (encrypted TFS)\n");
        window::phase(Phase::Formats, 255);
        let tfs = open_pool(block)?;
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
        let mut files = None;
        for secret in [
            Secret::Recovery(&secrets.recovery),
            Secret::Password(&secrets.password),
        ] {
            // One at a time.
            drop(files.take());
            let tfs = open_pool(block)?;
            let opened = Service::unlock(
                tfs,
                secret,
                limits,
                alloc::boxed::Box::new(HardwareEntropy),
                now,
            )
            .map_err(|_| "the new TFS pool does not open with the recovery key and password")?;
            files = Some(opened);
        }
        if let Some(files) = &mut files {
            window::save_choices(files);
            apps::install(files);
            apps::want(files);
        }

        finish(block, place.partitions(disk))
    }

    /// The Toren partition, for TFS: what follows each other is written in one request.
    fn open_pool(block: Handle) -> Result<Pool, &'static str> {
        let tfs = BlockClient::open_with(block, &PART_TOREN.to_le_bytes())?;
        Ok(WritesTogether::new(tfs, blockproto::WINDOW_BYTES as usize))
    }

    /// Steps 4 and 5: the partition table, read back.
    fn finish(block: Handle, partitions: u32) -> Result<(), &'static str> {
        // 4. The partition table.
        say!("installer: 4/5 writing the partition table\n");
        window::phase(Phase::WritesTable, 255);
        request(block, TABLE, &[])?;

        // 5. Read back.
        say!("installer: 5/5 checking\n");
        window::phase(Phase::Checks, 255);
        let done = describe(block, true).map_err(|_| "the disk driver does not answer")?;
        if done.table != blockproto::TABLE_GPT || done.status != 0 || done.partitions != partitions
        {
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
