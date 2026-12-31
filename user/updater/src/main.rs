// SPDX-License-Identifier: MIT OR Apache-2.0
//! `updater`: installs a signed update file while Toren runs (ADR-0058 step 3; docs/INSTALLER.md,
//! "Update files"). The kernel starts it for the shell's `update`, with:
//!
//! - `file`: the file, already read from the USB stick into memory. Nobody can change it any more,
//!   so what was checked is what is written;
//! - `block-slot`: the system slot that is not running, and nothing else of the disk;
//! - `lowest-security`: a sender to the file service, which answers one number and nothing else;
//! - `console`: the caller's, for the one question.
//!
//! In this order: both signatures, then the image against the signed manifest, then whether that
//! system may follow this one; the person types a code; the start menu forgets the slot, the image
//! is written and read back, the signed head goes into the slot's last MiB, and the slot's first
//! block last; the start menu offers the new version for a try. Nothing is written before the code.
#![cfg_attr(target_os = "none", no_std)]
#![cfg_attr(target_os = "none", no_main)]

extern crate alloc;

#[cfg(not(target_os = "none"))]
extern crate std;

#[cfg(not(target_os = "none"))]
fn main() {}

#[cfg_attr(not(target_os = "none"), allow(dead_code))] // the host runs only its tests
mod checked;
#[cfg_attr(not(target_os = "none"), allow(dead_code))]
mod this;

/// `VERSION` and `KEYS`, from `build.rs`.
#[allow(dead_code)] // `NOTICE_KEYS` are for `update-check`
mod built {
    include!(concat!(env!("OUT_DIR"), "/built.rs"));
}

#[path = "../../installer/src/image.rs"]
#[allow(dead_code)] // shared with the installer
mod image;

#[path = "../../boot-slots.rs"]
#[allow(dead_code)] // shared with the partition server
mod boot_slots;

#[cfg(target_os = "none")]
#[path = "../../installer/src/secrets.rs"]
#[allow(dead_code)] // shared with the installer
mod secrets;

#[cfg(target_os = "none")]
#[path = "../../installer/src/ask.rs"]
#[allow(dead_code)] // shared with the installer
mod ask;

#[cfg(target_os = "none")]
#[path = "../../installer/src/slot.rs"]
#[allow(dead_code)] // shared with the installer
mod slot;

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
#[path = "../../tfs-server/src/heap.rs"]
mod heap;

#[cfg(target_os = "none")]
mod target {
    use crate::ask::{Console, Stop};
    use crate::block::BlockClient;
    use crate::blockproto::{BEGIN, ERR_BUSY, OFFER};
    use crate::checked;
    use crate::protocol::{self, ERR_INTERNAL, ERR_LOCKED};
    use crate::secrets::Line;
    use crate::slot;
    use crate::this;
    use alloc::string::String;
    use core::fmt::Write;
    use core::sync::atomic::{AtomicU32, Ordering};
    use libtoren::{
        Deadline, Endpoint, Error, Handle, Message, clock_get, debug_write, exit, random_fill,
        startup::Startup,
    };
    use tfs::dev::BlockDevice;

    libtoren::entry!(run);

    macro_rules! say {
        ($($arg:tt)*) => {{
            let mut text = String::new();
            let _ = write!(text, $($arg)*);
            let _ = debug_write(&text);
        }};
    }

    /// The working thread's stack: the signatures need more than the first one has.
    const STACK_BASE: u64 = 0x3000_1000;
    const STACK_SIZE: u64 = 1024 * 1024;
    /// The update file, above the heap, the stack and the disk window (`block.rs`).
    const FILE_VA: u64 = 0x4000_0000;

    /// Exit codes.
    const DONE: u32 = 0;
    const FAILED: u32 = 1;
    /// The file is not installed, or the person said no: nothing was written.
    const REFUSED: u32 = 2;

    const NOT_INSTALLED: &str =
        "Toren OS was not started from a disk that has room for two versions";

    /// The capabilities, for the working thread (0: not given).
    static FILE: AtomicU32 = AtomicU32::new(0);
    static SLOT: AtomicU32 = AtomicU32::new(0);
    static CONSOLE: AtomicU32 = AtomicU32::new(0);
    static LOWEST: AtomicU32 = AtomicU32::new(0);

    fn run(start: Startup<'_>) -> u32 {
        for (name, to) in [
            ("file", &FILE),
            ("block-slot", &SLOT),
            ("console", &CONSOLE),
            ("lowest-security", &LOWEST),
        ] {
            if let Some(handle) = start.capability(name) {
                to.store(handle.raw(), Ordering::Release);
            }
        }
        // SAFETY: the range is reserved for this stack and owned by the new thread only.
        let started = crate::heap::init().and_then(|()| unsafe {
            let base = libtoren::window(STACK_BASE);
            libtoren::mem_map(base, STACK_SIZE, crate::heap::MAP_WRITE)?;
            libtoren::thread_create(work_start as *const () as u64, base + STACK_SIZE, 0)
        });
        if started.is_err() {
            let _ = debug_write("updater: FAIL no memory\n");
            return FAILED;
        }
        libtoren::thread_exit()
    }

    libtoren::thread_entry!("updater_work_start", work_main);
    unsafe extern "C" {
        #[link_name = "updater_work_start"]
        fn work_start();
    }

    extern "C" fn work_main(_: u64) -> ! {
        exit(update())
    }

    fn update() -> u32 {
        let capability = |from: &AtomicU32| Handle::from_raw(from.load(Ordering::Acquire)).ok();
        let Some(disk) = capability(&SLOT) else {
            say!("updater: {NOT_INSTALLED}: nothing was written\n");
            return REFUSED;
        };
        let Some(file) = capability(&FILE).and_then(map_file) else {
            say!("updater: FAIL no update file\n");
            return FAILED;
        };
        if cfg!(feature = "test-key") {
            say!("updater: TEST BUILD, which trusts a test key\n");
        }
        let lowest = match capability(&LOWEST)
            .ok_or(ERR_INTERNAL)
            .and_then(lowest_security)
        {
            Ok(number) => number,
            Err(ERR_LOCKED) => {
                say!(
                    "updater: unlock the disk first. It holds the lowest security version that may be installed: nothing was written\n"
                );
                return REFUSED;
            }
            Err(code) => {
                say!(
                    "updater: the disk does not say which security version is the lowest that may be installed (error {code}). A USB stick with \"Update Toren OS\" works without it: nothing was written\n"
                );
                return REFUSED;
            }
        };
        say!("updater: checking the signatures ...\n");
        let running = this::running();
        let update = match checked::check(file, &running, lowest) {
            Ok(update) => update,
            Err(why) => {
                say!("updater: {why}: nothing was written\n");
                return REFUSED;
            }
        };
        let Ok(part) = BlockClient::open(disk) else {
            say!("updater: {NOT_INSTALLED}: nothing was written\n");
            return REFUSED;
        };
        let mut part = match slot::fits(&part, &update.image, slot::SPARE).map(|()| part) {
            Ok(part) if update.manifest.slot_blocks <= part.block_count() => part,
            Ok(_) => {
                say!(
                    "updater: the new system needs larger system partitions: nothing was written\n"
                );
                return REFUSED;
            }
            Err(why) => {
                say!("updater: {why}: nothing was written\n");
                return REFUSED;
            }
        };
        let start = part.start_partition().map_err(|_| slot::IO);
        let start = match start.and_then(|number| update.image.starts_from(number)) {
            Ok(start) => start,
            Err(why) => {
                say!("updater: {why}: nothing was written\n");
                return REFUSED;
            }
        };
        say!(
            "\nThe file has   {}\nRunning now is {running}\n\nIt is signed and not damaged. It is \
             written beside the version that is running, over the other\nversion if there is one \
             on the disk. Your files are not touched, and you can go on working.\n",
            update.manifest.system
        );
        match approved() {
            Ok(true) => {}
            Ok(false) | Err(Stop::Cancelled) => {
                say!("updater: nothing was written\n");
                return REFUSED;
            }
            Err(Stop::Failed(why)) => {
                say!("updater: FAIL {why}: nothing was written\n");
                return FAILED;
            }
        }
        match part.request(BEGIN) {
            Ok(()) => {}
            Err(ERR_BUSY) => {
                say!(
                    "updater: the version that is running is new itself, and has not worked for a \
                     minute yet. Unlock the disk if it is locked, wait and try again: nothing was \
                     written\n"
                );
                return REFUSED;
            }
            Err(code) => {
                say!(
                    "updater: FAIL the start menu on the disk cannot be changed (error {code}): \
                     nothing was written to the system slot\n"
                );
                return FAILED;
            }
        }
        say!("updater: writing the new version, and reading it back ...\n");
        let written = slot::write_system(&mut part, &update.image, Some(update.head), &start)
            .and_then(|()| part.request(OFFER).map_err(|_| slot::IO));
        if let Err(why) = written {
            say!(
                "updater: FAIL {why}. The version that is running is still the one that starts. \
                 Your files were not touched.\n"
            );
            return FAILED;
        }
        say!(
            "updater: done. Remove the USB stick, restart when it suits you, and choose \"Toren \
             OS, new version (not tried)\" in the first menu.\nWhen it has worked for a minute it \
             becomes the usual one by itself. Until then, a restart without a choice starts the \
             version you have now.\n"
        );
        DONE
    }

    /// Ask the file service. An error code of its protocol if it does not say.
    fn lowest_security(files: Handle) -> Result<u32, u32> {
        const WAIT_NS: u64 = 10_000_000_000;
        let ask = || {
            let mut storage = [0; 64];
            let mut message = Message::new(&mut storage)?;
            let len = protocol::encode(message.buffer_mut(), protocol::LOWEST_SECURITY, 0)
                .map_err(|_| Error::InvalidArgument)?;
            message.set_len(len)?;
            let end = clock_get()?.saturating_add(WAIT_NS);
            Endpoint(files).call(&mut message, Deadline::At(end))?;
            let reply = protocol::decode(message.bytes()).map_err(|_| Error::InvalidArgument)?;
            let number = <[u8; 4]>::try_from(reply.payload).map_err(|_| Error::InvalidArgument)?;
            Ok::<_, Error>((reply.op, u32::from_le_bytes(number)))
        };
        match ask() {
            Ok((protocol::LOWEST_SECURITY, number)) => Ok(number),
            Ok((protocol::FAILURE, code)) => Err(code),
            _ => Err(ERR_INTERNAL),
        }
    }

    /// The whole memory object. The kernel gives it read-only, after its only writer has ended.
    fn map_file(file: Handle) -> Option<&'static [u8]> {
        let at = libtoren::window(FILE_VA);
        // SAFETY: nothing else is mapped at `FILE_VA`; the pages stay until the program ends, and
        // no program can write to them.
        unsafe {
            let pages = libtoren::mem_map_object(file, at, false).ok()?;
            Some(core::slice::from_raw_parts(
                at as *const u8,
                usize::try_from(pages).ok()? * 4096,
            ))
        }
    }

    /// Ask the person at the console: a code that is new each time, so that nobody says yes by
    /// habit.
    fn approved() -> Result<bool, Stop> {
        let handle = Handle::from_raw(CONSOLE.load(Ordering::Acquire))
            .map_err(|_| Stop::Failed("no console to ask on"))?;
        let console = Console::open(handle)?;
        let mut random = [0u8; 4];
        random_fill(&mut random).map_err(|_| Stop::Failed("no random numbers"))?;
        let code = random.map(checked::code_letter);
        let code = core::str::from_utf8(&code).unwrap_or("");
        // In one piece, or a driver's line can come in the middle of it.
        console.say(
            &[
                "Type ",
                code,
                " to install it, or press Enter to leave everything as it is: ",
            ]
            .concat(),
        );
        let mut line = Line::new();
        console.read_line(&mut line, None)?;
        Ok(line.text().trim().eq_ignore_ascii_case(code))
    }
}
