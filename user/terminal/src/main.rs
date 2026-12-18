// SPDX-License-Identifier: MIT OR Apache-2.0
//! `terminal`: a window that runs the shell. The kernel starts it with a
//! shell on its own pseudo-console (`console-host`, ABI 0.33): this program
//! only types keys and draws what the shell writes. It knows no commands.
#![cfg_attr(target_os = "none", no_std)]
#![cfg_attr(target_os = "none", no_main)]

#[cfg(not(target_os = "none"))]
fn main() {}

#[cfg(any(target_os = "none", test))]
mod keys;
#[cfg(target_os = "none")]
#[path = "../../gui-control-pixels.rs"]
mod pixels;
#[cfg(any(target_os = "none", test))]
mod screen;
#[cfg(target_os = "none")]
mod theme;
#[cfg(target_os = "none")]
mod window;

#[cfg(target_os = "none")]
mod target {
    use libtoren::startup::Startup;

    libtoren::entry!(run);

    fn run(start: Startup<'_>) -> u32 {
        let (Some(gui), Some(host)) = (start.capability("gui"), start.capability("console-host"))
        else {
            let _ = libtoren::debug_write("gui-terminal: FAIL missing capabilities\n");
            return 1;
        };
        match crate::window::run(start, gui, host) {
            Ok(()) => 0,
            Err(e) => {
                let _ = libtoren::debug_write("gui-terminal: FAIL ");
                let _ = libtoren::debug_write(e);
                let _ = libtoren::debug_write("\n");
                1
            }
        }
    }
}
