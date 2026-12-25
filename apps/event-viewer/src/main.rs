// SPDX-License-Identifier: MIT OR Apache-2.0
//! `event-viewer`: what has happened since the computer started (docs/APPS.md, "Event Viewer"). The events, the
//! system log and the hardware log in one list, or a part of it. The only app with the grant `log-read`.
#![cfg_attr(target_os = "none", no_std)]
#![cfg_attr(target_os = "none", no_main)]

// On the host only the tests use the app.
#[cfg(any(target_os = "none", test))]
extern crate alloc;

#[cfg(any(target_os = "none", test))]
mod entries;
#[cfg(test)]
mod tests;
#[cfg(any(target_os = "none", test))]
mod view;
#[cfg(any(target_os = "none", test))]
mod viewer;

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
    use crate::viewer::{Source, Viewer};
    use alloc::vec;
    use alloc::vec::Vec;
    use libtoren::startup::Startup;
    use libtoren::{Handle, clock_get, sys_info, sysinfo, unix_time_ns};

    libtoren::entry!(run);

    fn run(start: Startup<'_>) -> u32 {
        let kernel = Kernel {
            handle: start.capability("system-info"),
            buffer: Vec::new(),
        };
        toren_app::run(
            start,
            "event-viewer",
            Viewer::new(kernel),
            &crate::TRANSLATIONS,
        )
    }

    struct Kernel {
        handle: Option<Handle>,
        /// Kept from one question to the next.
        buffer: Vec<u8>,
    }

    impl Source for Kernel {
        fn read(&mut self, kind: u64, from: u64) -> Option<(&[u8], bool)> {
            if self.buffer.is_empty() {
                self.buffer = vec![0; sysinfo::MAX];
            }
            // The kernel stores only whole records, so what follows them is what was there before.
            self.buffer.fill(0);
            let needed = sys_info(self.handle?, kind, &mut self.buffer, from).ok()?;
            let cut = needed > self.buffer.len();
            Some((&self.buffer[..needed.min(self.buffer.len())], cut))
        }

        fn started(&self) -> Option<u64> {
            unix_time_ns().ok()?.checked_sub(clock_get().ok()?)
        }
    }
}
