// SPDX-License-Identifier: MIT OR Apache-2.0
//! `usage`: what the computer is doing right now (docs/APPS.md, "Usage"). Graphs of the processor, each of its
//! cores, the memory and the threads, and a table of the programs. The only app with the grant `usage`.
#![cfg_attr(target_os = "none", no_std)]
#![cfg_attr(target_os = "none", no_main)]

// On the host only the tests use the app.
#[cfg(any(target_os = "none", test))]
extern crate alloc;

#[cfg(any(target_os = "none", test))]
mod sample;
#[cfg(test)]
mod tests;
#[cfg(any(target_os = "none", test))]
mod usage;
#[cfg(any(target_os = "none", test))]
mod view;

/// Message IDs from `i18n/en.ftl`.
#[cfg(any(target_os = "none", test))]
mod ids {
    include!(concat!(env!("OUT_DIR"), "/ids.rs"));
}

/// The program's translations; English is the source and the fallback.
#[cfg(any(target_os = "none", test))]
pub const TRANSLATIONS: [(&str, &str); 4] = [
    ("en", include_str!("../i18n/en.ftl")),
    ("sv", include_str!("../i18n/sv.ftl")),
    ("de", include_str!("../i18n/de.ftl")),
    ("fr", include_str!("../i18n/fr.ftl")),
];

#[cfg(not(target_os = "none"))]
fn main() {}

#[cfg(target_os = "none")]
mod target {
    use crate::usage::{Answers, Source, Usage};
    use alloc::vec;
    use alloc::vec::Vec;
    use libtoren::startup::Startup;
    use libtoren::sysinfo::{self, kind};
    use libtoren::{Error, Handle, clock_get, sys_info};

    libtoren::entry!(run);

    fn run(start: Startup<'_>) -> u32 {
        let kernel = Kernel {
            handle: start.capability("system-info"),
            memory: Vec::new(),
            processes: Vec::new(),
        };
        toren_app::run(start, "usage", Usage::new(kernel), &crate::TRANSLATIONS)
    }

    /// The buffers are kept from one second to the next.
    struct Kernel {
        handle: Option<Handle>,
        memory: Vec<u8>,
        processes: Vec<u8>,
    }

    /// The answer, and whether it was cut.
    fn read(handle: Handle, kind: u64, buffer: &mut Vec<u8>) -> Result<(&[u8], bool), Error> {
        if buffer.is_empty() {
            *buffer = vec![0; sysinfo::MAX];
        }
        // The kernel stores only whole records, so what follows them is what was there before.
        buffer.fill(0);
        let needed = sys_info(handle, kind, buffer, 0)?;
        let cut = needed > buffer.len();
        Ok((&buffer[..needed.min(buffer.len())], cut))
    }

    impl Source for Kernel {
        fn read(&mut self) -> Option<Answers<'_>> {
            let handle = self.handle?;
            let (memory, _) = read(handle, kind::MEMORY, &mut self.memory).ok()?;
            let (processes, cut) = read(handle, kind::PROCESSES, &mut self.processes).ok()?;
            Some(Answers {
                ns: clock_get().ok()?,
                memory,
                processes,
                cut,
            })
        }
    }
}
