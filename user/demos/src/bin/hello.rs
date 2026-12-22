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

    fn run(startup: libtoren::startup::Startup<'_>) -> u32 {
        let written = if startup.args() == "layout" {
            layout()
        } else {
            libtoren::debug_write("Hello from user mode (ring 3).\n")
        };
        match written {
            Ok(_) => 0,
            Err(_) => 1,
        }
    }

    /// `hello layout`: where this start's mapping window is, for the kernel's
    /// self-test of address randomization (DOS-228).
    fn layout() -> Result<u64, libtoren::Error> {
        let address = libtoren::window(0);
        let hex: [u8; 16] =
            core::array::from_fn(|i| b"0123456789abcdef"[(address >> (60 - 4 * i)) as usize & 15]);
        libtoren::debug_write("hello: layout ")?;
        libtoren::debug_write(core::str::from_utf8(&hex).unwrap_or(""))?;
        libtoren::debug_write("\n")
    }
}
