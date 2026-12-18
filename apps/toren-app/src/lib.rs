// SPDX-License-Identifier: MIT OR Apache-2.0
//! The Toren backend of the app toolkit (ADR-0033 step 5): one toolkit
//! app in one compositor window.
//!
//! [`run`] owns everything between the app and the system: the heap, the
//! window protocol (connect, configure, shared pixel buffers, frame
//! credit, close, reconnect after a compositor restart), keys and pointer
//! events, and the user's theme and language from the settings service,
//! which the window follows live. The app itself only knows `toren-gui`'s
//! [`App`](toren_gui::app::App) trait and its Fluent files.
#![cfg_attr(not(test), no_std)]

#[cfg(target_os = "none")]
mod heap;
#[cfg(target_os = "none")]
#[path = "../../../user/gui-control-pixels.rs"]
mod pixels;
#[cfg(target_os = "none")]
mod settings;
#[cfg(any(target_os = "none", test))]
mod spec;
#[cfg(target_os = "none")]
mod window;

#[cfg(target_os = "none")]
pub use window::run;

/// The pixel layout the compositor reads (B, G, R, unused) from the
/// toolkit's RGBA: one place for both, so a test can pin it.
pub fn bgr0(rgba: [u8; 4]) -> [u8; 4] {
    let [red, green, blue, _] = rgba;
    [blue, green, red, 0]
}

#[cfg(test)]
mod tests {
    #[test]
    fn frame_bytes_are_blue_green_red_unused() {
        assert_eq!(super::bgr0([1, 2, 3, 255]), [3, 2, 1, 0]);
    }
}
