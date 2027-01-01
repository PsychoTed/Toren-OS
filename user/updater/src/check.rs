// SPDX-License-Identifier: MIT OR Apache-2.0
//! `update-check`: asks GitHub whether there is a newer Toren OS (ADR-0058 section 8). The shell starts it for `update check`
//! with two capabilities: `net`, the network, and `size`, a page of memory where it puts how large the update file is.
//! With the argument `get` it has a third, `file`: memory for the update file, which it downloads. It checks only that the file
//! begins with the head that the notice names. `updater` checks it all, in a copy that this program cannot reach.
//!
//! The kernel starts it too, for as long as the desktop runs, with the argument `watch`: then it asks once a day by itself
//! (`watch.rs`).
//!
//! Started by the shell it writes a line only for a newer version, with its name. The exit code is from `../../update-exit.rs`, or why the
//! network failed (as for `fetch`).
#![cfg_attr(target_os = "none", no_std)]
#![cfg_attr(target_os = "none", no_main)]

#[cfg(not(target_os = "none"))]
fn main() {}

#[cfg(target_os = "none")]
extern crate alloc;

/// `VERSION`, `KEYS` and `NOTICE_KEYS`, from `build.rs`.
#[cfg(target_os = "none")]
mod built {
    include!(concat!(env!("OUT_DIR"), "/built.rs"));
}

#[cfg(target_os = "none")]
#[path = "../../update-exit.rs"]
mod exit;

#[cfg(target_os = "none")]
#[path = "../../fetch/src/heap.rs"]
mod heap;

#[cfg(target_os = "none")]
mod this;

#[cfg(target_os = "none")]
mod watch;

#[cfg(target_os = "none")]
#[path = "../../tfs-protocol.rs"]
#[allow(dead_code)] // shared with the file service
mod protocol;

#[cfg(target_os = "none")]
mod target {
    use crate::{built, exit, this};
    use alloc::format;
    use alloc::vec::Vec;
    use core::convert::Infallible as Never;
    use core::sync::atomic::{AtomicU32, Ordering};
    use libtoren::startup::Startup;
    use libtoren::{Endpoint, Handle, debug_write, unix_time_ns};
    use toren_net::web::Page;
    use toren_net::{BROKEN, SECOND, why};
    use toren_update::notice::{self, News, Notice, NoticeKey};
    use toren_update::{ARCH, HEAD, Manifest};

    libtoren::entry!(run);

    /// The files of all releases. In `latest` is nothing but the notices, and everybody asks for the same one.
    const FILES: &str = if cfg!(feature = "test-key") {
        "https://10.0.2.100/moved/"
    } else {
        "https://github.com/PsychoTed/Toren-OS/releases/download/"
    };

    /// The same for the service beside the desktop. An app's way to the internet, which it has, does not reach the home network.
    pub const FILES_ONLINE: &str = if cfg!(feature = "test-key") {
        "https://192.0.2.7/moved/"
    } else {
        FILES
    };

    /// The worker thread's stack: checking signatures needs more than the 16 KiB of the first one.
    const STACK_BASE: u64 = 0x3000_1000;
    const STACK_SIZE: u64 = 1024 * 1024;

    /// The update file, and the page for its size.
    const FILE_VA: u64 = 0x4000_0000;
    const SIZE_VA: u64 = 0x3f00_0000;

    static NET: AtomicU32 = AtomicU32::new(0);
    static SIZE: AtomicU32 = AtomicU32::new(0);
    static FILE: AtomicU32 = AtomicU32::new(0);

    fn run(start: Startup<'_>) -> u32 {
        if let Some(requests) = start.capability("updates") {
            if built::NOTICE_KEYS.is_empty() {
                // Nobody could say which version is the latest.
                return 0;
            }
            crate::watch::begin(&start, requests);
        }
        let Some(net) = start.capability("net") else {
            return BROKEN;
        };
        if crate::heap::init().is_err() {
            return BROKEN;
        }
        NET.store(net.raw(), Ordering::Release);
        for (name, to) in [("size", &SIZE), ("file", &FILE)] {
            let handle = start.capability(name);
            to.store(handle.map_or(0, |h| h.raw()), Ordering::Release);
        }
        let base = libtoren::window(STACK_BASE);
        // SAFETY: STACK_BASE.. is reserved for the worker's stack.
        let started = unsafe {
            libtoren::mem_map(base, STACK_SIZE, crate::heap::MAP_WRITE).and_then(|_| {
                let entry = worker_start as *const () as u64;
                libtoren::thread_create(entry, base + STACK_SIZE, 0)
            })
        };
        if started.is_err() {
            return BROKEN;
        }
        // The worker ends the process with its exit code.
        libtoren::thread_exit()
    }

    libtoren::thread_entry!("update_check_worker_start", worker_main);
    unsafe extern "C" {
        #[link_name = "update_check_worker_start"]
        fn worker_start();
    }

    extern "C" fn worker_main(_: u64) -> ! {
        let net = Handle::from_raw(NET.load(Ordering::Acquire));
        let result = net.map_err(|_| BROKEN).and_then(|net| {
            let net = Endpoint(net);
            crate::watch::run(net).map_or_else(|| check(net), Ok)
        });
        libtoren::exit(result.unwrap_or_else(|code| code))
    }

    /// GitHub keeps the files of its releases in another place, and sends everybody on there.
    fn is_github(page: &Page<'_>) -> bool {
        let known = page.host == "github.com" || page.host.ends_with(".githubusercontent.com");
        known || (cfg!(feature = "test-key") && matches!(page.host, "10.0.2.100" | "192.0.2.7"))
    }

    /// What the server has: the notice with what it says, and the head of the update file that it names. `newest`: no
    /// notice that was signed before then is believed. `None`: none that may be believed came.
    pub fn ask(
        net: Endpoint,
        files: &str,
        newest: u64,
    ) -> Result<Option<(Notice, News, Vec<u8>)>, u32> {
        let keys = built::NOTICE_KEYS.iter();
        let keys: Vec<_> = keys.filter_map(|file| NoticeKey::parse(file)).collect();
        let address = format!("{files}latest/toren-{ARCH}.notice");
        let mut answer = Vec::new();
        let mut keep = |piece: &[u8]| -> Result<(), Never> {
            answer.extend_from_slice(piece);
            Ok(())
        };
        let Ok(()) =
            toren_web::get_moved(net, &address, is_github, notice::FILE as u64, &mut keep)?;
        let now = unix_time_ns().map_err(|_| why::TIME)? / SECOND;
        let running = this::running();
        let read = notice::read(&answer, &keys, &this::keys(), &running, newest, now);
        Ok(read
            .ok()
            .map(|(notice, news)| (notice, news, answer.split_off(HEAD))))
    }

    /// `update check` and `update get`.
    fn check(net: Endpoint) -> Result<u32, u32> {
        if built::NOTICE_KEYS.is_empty() {
            return Ok(exit::NO_KEY);
        }
        Ok(match ask(net, FILES, 0)? {
            None => exit::UNUSABLE,
            Some((_, News::None, _)) => exit::LATEST,
            Some((_, News::Stale, _)) => exit::STALE,
            Some((_, News::Newer(new), head)) => {
                let size = (HEAD as u64).saturating_add(new.image_bytes);
                match memory(&FILE, FILE_VA) {
                    Some(room) => get(net, &new, size, &head, room)?,
                    None => {
                        let _ = debug_write(&format!("{}\n", new.system));
                        let page = memory(&SIZE, SIZE_VA).ok_or(BROKEN)?;
                        page[..8].copy_from_slice(&size.to_le_bytes());
                        exit::NEWER
                    }
                }
            }
        })
    }

    /// The memory object that `from` holds, mapped at `at`. Called once for each.
    fn memory(from: &AtomicU32, at: u64) -> Option<&'static mut [u8]> {
        let object = Handle::from_raw(from.load(Ordering::Acquire)).ok()?;
        let at = libtoren::window(at);
        // SAFETY: the place is reserved for this object, which the shell does not touch while this program runs.
        unsafe {
            let pages = libtoren::mem_map_object(object, at, true).ok()?;
            let length = usize::try_from(pages).ok()?.checked_mul(4096)?;
            Some(core::slice::from_raw_parts_mut(at as *mut u8, length))
        }
    }

    /// Download the update file of the version `new` into `room`: `size` bytes that begin with `head`.
    fn get(
        net: Endpoint,
        new: &Manifest,
        size: u64,
        head: &[u8],
        room: &mut [u8],
    ) -> Result<u32, u32> {
        let whole = usize::try_from(size).ok();
        // A version from between the two questions, with another size, or none that fits.
        let Some(room) = whole.and_then(|whole| room.get_mut(..whole)) else {
            return Ok(exit::UNUSABLE);
        };
        let version = new.system.version;
        let address = format!("{FILES}v{version}/toren-{ARCH}.update");
        let (mut at, mut told) = (0, 0);
        let mut keep = |piece: &[u8]| {
            let place = room.get_mut(at..at + piece.len()).ok_or(())?;
            place.copy_from_slice(piece);
            at += piece.len();
            // Another file is not worth waiting for.
            if at >= HEAD && at - piece.len() < HEAD && room[..HEAD] != *head {
                return Err(());
            }
            let tenths = at as u64 * 10 / size;
            if tenths > told {
                told = tenths;
                let _ = debug_write(&format!("{} %\n", told * 10));
            }
            Ok(())
        };
        let got = toren_web::get_moved(net, &address, is_github, size, &mut keep)?;
        Ok(if got.is_ok() && at as u64 == size {
            exit::NEWER
        } else {
            exit::UNUSABLE
        })
    }
}
