// SPDX-License-Identifier: MIT OR Apache-2.0
//! `hello`: writes one line and exits with 0. The smallest program `run`
//! can start; `run hello --json` (tests/check_json.py) checks its output.
//! It was raw code inside the kernel until the shell moved to user space.
#![cfg_attr(target_os = "none", no_std)]
#![cfg_attr(target_os = "none", no_main)]

#[cfg(not(target_os = "none"))]
fn main() {}

#[cfg(target_os = "none")]
mod target {
    libtoren::entry!(run);

    fn run(_: libtoren::startup::Startup<'_>) -> u32 {
        match libtoren::debug_write("Hello from user mode (ring 3).\n") {
            Ok(_) => 0,
            Err(_) => 1,
        }
    }
}
