// SPDX-License-Identifier: MIT OR Apache-2.0

use crate::sak::KeyEvent;

const LEFT_ALT: u16 = 0x038;
const TAB: u16 = 0x00f;

#[derive(Default)]
pub struct WindowSwitch {
    alt: bool,
    captured_tab: bool,
}

impl WindowSwitch {
    /// Keep Tab's release local even when Alt was released first. Right Alt
    /// stays available as AltGr for client keyboard layouts.
    pub fn key(&mut self, event: KeyEvent) -> (bool, bool) {
        match event.scancode {
            LEFT_ALT => {
                self.alt = event.pressed;
                (false, false)
            }
            TAB if self.captured_tab => {
                self.captured_tab = event.pressed;
                (true, false)
            }
            TAB if event.pressed && self.alt => {
                self.captured_tab = true;
                (true, true)
            }
            _ => (false, false),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn alt_tab_is_consumed_once_and_right_alt_passes_through() {
        let mut keys = WindowSwitch::default();
        let mut key = |scancode, pressed| keys.key(KeyEvent { scancode, pressed });
        assert_eq!(key(0x138, true), (false, false));
        assert_eq!(key(TAB, true), (false, false));
        assert_eq!(key(LEFT_ALT, true), (false, false));
        assert_eq!(key(TAB, true), (true, true));
        assert_eq!(key(TAB, true), (true, false));
        assert_eq!(key(LEFT_ALT, false), (false, false));
        assert_eq!(key(TAB, false), (true, false));
        assert_eq!(key(TAB, true), (false, false));
    }
}
