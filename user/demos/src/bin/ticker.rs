// SPDX-License-Identifier: MIT OR Apache-2.0
//! `ticker`: writes "tick 1" to "tick 5", one a second by the monotonic
//! clock, then exits with 0. Lives long enough to be seen in `ps`.
//! It was raw code inside the kernel until the shell moved to user space.
#![cfg_attr(target_os = "none", no_std)]
#![cfg_attr(target_os = "none", no_main)]

#[cfg(not(target_os = "none"))]
fn main() {}

#[cfg(target_os = "none")]
mod target {
    use libtoren::{Deadline, Notification, clock_get, debug_write};

    libtoren::entry!(run);

    const SECOND: u64 = 1_000_000_000;

    fn run(_: libtoren::startup::Startup<'_>) -> u32 {
        // Nothing raises it: waiting on it is a sleep until the deadline.
        let Ok(timer) = Notification::create() else {
            return 1;
        };
        let timer = Notification(timer.handle());
        for i in 1..=5u8 {
            let line = [b't', b'i', b'c', b'k', b' ', b'0' + i, b'\n'];
            if debug_write(core::str::from_utf8(&line).unwrap_or("tick\n")).is_err() {
                return 1;
            }
            if i == 5 {
                break;
            }
            let Some(next) = clock_get().ok().and_then(|now| now.checked_add(SECOND)) else {
                return 1;
            };
            while clock_get().is_ok_and(|now| now < next) {
                let _ = timer.wait(Deadline::At(next));
            }
        }
        0
    }
}
