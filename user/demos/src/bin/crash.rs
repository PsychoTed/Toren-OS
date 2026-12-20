// SPDX-License-Identifier: MIT OR Apache-2.0
//! `crash`: ends the way its argument says, for the crash report tests
//! (DOS-202). `panic` panics (libtoren reports it and exits with 101),
//! `fault` reads from the first page (a page fault), anything else exits
//! with 0. It is on the ISO but in no boot entry: the self-test kernel's
//! cases load every module.
#![cfg_attr(target_os = "none", no_std)]
#![cfg_attr(target_os = "none", no_main)]

#[cfg(not(target_os = "none"))]
fn main() {}

#[cfg(target_os = "none")]
mod target {
    libtoren::entry!(run);

    fn run(startup: libtoren::startup::Startup<'_>) -> u32 {
        match startup.args() {
            "panic" => panic!("deliberate panic for the crash test"),
            "fault" => {
                let address = core::hint::black_box(8usize) as *const u64;
                // SAFETY: not sound, on purpose: the first page is never
                // mapped in a Toren process, so this read faults and the
                // kernel ends the process before it returns.
                unsafe { core::ptr::read_volatile(address) as u32 }
            }
            _ => 0,
        }
    }
}
