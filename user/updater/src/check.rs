// SPDX-License-Identifier: MIT OR Apache-2.0
//! `update-check`: asks GitHub whether there is a newer Toren OS (ADR-0058 section 8). The shell starts it for `update check`
//! with `net`, a network capability, as its only capability. It downloads no update and can write nowhere: what it fetches is
//! a stranger's until the signatures are checked.
//!
//! It writes a line only for a newer version, with its name. The exit code is from `../../update-exit.rs`, or why the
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
mod target {
    use crate::{built, exit, this};
    use alloc::format;
    use alloc::vec::Vec;
    use core::sync::atomic::{AtomicU32, Ordering};
    use libtoren::startup::Startup;
    use libtoren::{Endpoint, Handle, debug_write, unix_time_ns};
    use toren_net::web::Page;
    use toren_net::{BROKEN, SECOND, why};
    use toren_update::notice::{self, News, NoticeKey};

    libtoren::entry!(run);

    /// Everybody asks for the same file. `latest` is the release that has nothing but this.
    const ADDRESS: &str = if cfg!(feature = "test-key") {
        "https://10.0.2.100/moved/x86_64"
    } else if cfg!(target_arch = "aarch64") {
        "https://github.com/PsychoTed/Toren-OS/releases/download/latest/toren-aarch64.notice"
    } else {
        "https://github.com/PsychoTed/Toren-OS/releases/download/latest/toren-x86_64.notice"
    };

    /// The worker thread's stack: checking signatures needs more than the 16 KiB of the first one.
    const STACK_BASE: u64 = 0x3000_1000;
    const STACK_SIZE: u64 = 1024 * 1024;

    static NET: AtomicU32 = AtomicU32::new(0);

    fn run(start: Startup<'_>) -> u32 {
        let Some(net) = start.capability("net") else {
            return BROKEN;
        };
        if crate::heap::init().is_err() {
            return BROKEN;
        }
        NET.store(net.raw(), Ordering::Release);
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
        let result = net.map_err(|_| BROKEN).and_then(|net| check(Endpoint(net)));
        libtoren::exit(result.unwrap_or_else(|code| code))
    }

    /// GitHub keeps the files of its releases in another place, and sends everybody on there.
    fn is_github(page: &Page<'_>) -> bool {
        let known = page.host == "github.com" || page.host.ends_with(".githubusercontent.com");
        known || (cfg!(feature = "test-key") && page.host == "10.0.2.100")
    }

    fn check(net: Endpoint) -> Result<u32, u32> {
        let keys = built::NOTICE_KEYS.iter();
        let keys: Vec<_> = keys.filter_map(|file| NoticeKey::parse(file)).collect();
        if keys.is_empty() {
            return Ok(exit::NO_KEY);
        }
        let answer = toren_web::get_moved(net, ADDRESS, is_github, notice::FILE)?;
        if answer.status != 200 {
            return Err(why::ANSWER);
        }
        let now = unix_time_ns().map_err(|_| why::TIME)? / SECOND;
        // Not kept between two checks yet: which notice was the newest so far (ADR-0058, section 8).
        let newest = 0;
        let running = this::running();
        let read = notice::read(&answer.body, &keys, &this::keys(), &running, newest, now);
        Ok(match read {
            Err(_) => exit::UNUSABLE,
            Ok((_, News::None)) => exit::LATEST,
            Ok((_, News::Stale)) => exit::STALE,
            Ok((_, News::Newer(system))) => {
                let _ = debug_write(&format!("{system}\n"));
                exit::NEWER
            }
        })
    }
}
