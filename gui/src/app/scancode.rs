// SPDX-License-Identifier: MIT OR Apache-2.0
//! Key codes as [`Ui::key`](super::Ui::key) takes them, for tests and
//! backends: PC set-1 make codes, plus `0x100` for keys behind an `0xE0`
//! prefix. Apps never see these; they get [`KeyEvent`](super::KeyEvent)s.
//! A release is the same code with `pressed = false`.

pub const ESCAPE: u16 = 0x01;
pub const BACKSPACE: u16 = 0x0e;
pub const TAB: u16 = 0x0f;
pub const ENTER: u16 = 0x1c;
pub const LEFT_CONTROL: u16 = 0x1d;
pub const LEFT_SHIFT: u16 = 0x2a;
pub const RIGHT_SHIFT: u16 = 0x36;
pub const LEFT_ALT: u16 = 0x38;
/// Arrives as `Key::Character(' ')` (there is no `Named::Space`).
pub const SPACE: u16 = 0x39;
/// F1; F2 to F10 follow on (`F1 + n - 1`).
pub const F1: u16 = 0x3b;
pub const F10: u16 = 0x44;
pub const F11: u16 = 0x57;
pub const F12: u16 = 0x58;
pub const KEYPAD_ENTER: u16 = 0x11c;
pub const HOME: u16 = 0x147;
pub const ARROW_UP: u16 = 0x148;
pub const PAGE_UP: u16 = 0x149;
pub const ARROW_LEFT: u16 = 0x14b;
pub const ARROW_RIGHT: u16 = 0x14d;
pub const END: u16 = 0x14f;
pub const ARROW_DOWN: u16 = 0x150;
pub const PAGE_DOWN: u16 = 0x151;
pub const INSERT: u16 = 0x152;
pub const DELETE: u16 = 0x153;
/// The Menu (Application) key: the keyboard's secondary click.
pub const CONTEXT_MENU: u16 = 0x15d;
