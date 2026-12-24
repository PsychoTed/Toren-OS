// SPDX-License-Identifier: MIT OR Apache-2.0
//! Keyboard scancodes from the compositor (set 1, 0x100 = extended) to the
//! console key records the shell reads (docs/ABI.md, "Console keys").

use toren_keymap::{Key, Keyboard, Layout, Modifiers, Named};

/// Editing keys, above U+10FFFF (as `libtoren::keys`).
pub const BASE: u32 = 0x11_0000;
pub const ENTER: u32 = BASE + 1;
pub const BACKSPACE: u32 = BASE + 2;
pub const TAB: u32 = BASE + 3;
pub const CTRL_C: u32 = BASE + 4;
pub const CTRL_L: u32 = BASE + 5;
pub const UP: u32 = BASE + 6;
pub const DOWN: u32 = BASE + 7;
pub const LEFT: u32 = BASE + 8;
pub const RIGHT: u32 = BASE + 9;
pub const CTRL_D: u32 = BASE + 10;
pub const ESCAPE: u32 = BASE + 11;
pub const HOME: u32 = BASE + 12;
pub const END: u32 = BASE + 13;
pub const INSERT: u32 = BASE + 14;
pub const DELETE: u32 = BASE + 15;
/// Ctrl with another letter: this plus 1 for A to 26 for Z.
pub const CTRL: u32 = BASE + 0x100;

/// What a key press means to the terminal.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Action {
    /// A record for the shell.
    Key(u32),
    /// Scroll the window's own scrollback.
    PageUp,
    PageDown,
}

/// The terminal's view of the shared keyboard layout (toren-keymap).
#[derive(Default)]
pub struct Keys {
    keyboard: Keyboard,
}

impl Keys {
    pub fn set_layout(&mut self, layout: Layout) {
        self.keyboard.set_layout(layout);
    }

    /// Code 0 means the compositor reset the input: all modifiers up.
    pub fn key(&mut self, code: u16, pressed: bool) -> Option<Action> {
        let event = self.keyboard.key(code, pressed)?;
        if !event.pressed || event.modifiers.contains(Modifiers::ALT) {
            return None;
        }
        if event.modifiers.contains(Modifiers::CONTROL) {
            return match event.key {
                Key::Character('c') => Some(Action::Key(CTRL_C)),
                Key::Character('d') => Some(Action::Key(CTRL_D)),
                Key::Character('l') => Some(Action::Key(CTRL_L)),
                Key::Character(c @ 'a'..='z') => {
                    Some(Action::Key(CTRL + c as u32 - 'a' as u32 + 1))
                }
                _ => None,
            };
        }
        match event.key {
            Key::Named(Named::Enter) => Some(Action::Key(ENTER)),
            Key::Named(Named::Backspace) => Some(Action::Key(BACKSPACE)),
            Key::Named(Named::Tab) => Some(Action::Key(TAB)),
            Key::Named(Named::ArrowUp) => Some(Action::Key(UP)),
            Key::Named(Named::ArrowDown) => Some(Action::Key(DOWN)),
            Key::Named(Named::ArrowLeft) => Some(Action::Key(LEFT)),
            Key::Named(Named::ArrowRight) => Some(Action::Key(RIGHT)),
            Key::Named(Named::Escape) => Some(Action::Key(ESCAPE)),
            Key::Named(Named::Home) => Some(Action::Key(HOME)),
            Key::Named(Named::End) => Some(Action::Key(END)),
            Key::Named(Named::Insert) => Some(Action::Key(INSERT)),
            Key::Named(Named::Delete) => Some(Action::Key(DELETE)),
            Key::Named(Named::PageUp) => Some(Action::PageUp),
            Key::Named(Named::PageDown) => Some(Action::PageDown),
            _ => event.text.map(|c| Action::Key(c as u32)),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn letters_editing_keys_and_ctrl() {
        let mut k = Keys::default();
        assert_eq!(k.key(0x23, true), Some(Action::Key('h' as u32)));
        assert_eq!(k.key(0x23, false), None);
        k.key(0x2a, true);
        assert_eq!(k.key(0x23, true), Some(Action::Key('H' as u32)));
        k.key(0x2a, false);
        assert_eq!(k.key(0x1c, true), Some(Action::Key(ENTER)));
        assert_eq!(k.key(0x148, true), Some(Action::Key(UP)));
        assert_eq!(k.key(0x149, true), Some(Action::PageUp));
        k.key(0x1d, true);
        assert_eq!(k.key(0x2e, true), Some(Action::Key(CTRL_C)));
        assert_eq!(k.key(0x20, true), Some(Action::Key(CTRL_D)));
        assert_eq!(k.key(0x26, true), Some(Action::Key(CTRL_L)));
        assert_eq!(k.key(0x1e, true), Some(Action::Key(CTRL + 1)));
        assert_eq!(k.key(0x2c, true), Some(Action::Key(CTRL + 26)));
        assert_eq!(k.key(0x02, true), None);
        k.key(0, false);
        assert_eq!(k.key(0x01, true), Some(Action::Key(ESCAPE)));
        assert_eq!(k.key(0x153, true), Some(Action::Key(DELETE)));
        assert_eq!(k.key(0x23, true), Some(Action::Key('h' as u32)));
    }

    #[test]
    fn swedish_altgr_and_alt() {
        let mut k = Keys::default();
        k.set_layout(Layout::Swedish);
        assert_eq!(k.key(0x1a, true), Some(Action::Key('å' as u32)));
        k.key(0x138, true);
        assert_eq!(k.key(0x03, true), Some(Action::Key('@' as u32)));
        k.key(0x138, false);
        k.key(0x38, true);
        assert_eq!(k.key(0x1a, true), None);
        k.key(0, false);
        assert_eq!(k.key(0x08, true), Some(Action::Key('7' as u32)));
    }
}
