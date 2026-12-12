// SPDX-License-Identifier: MIT OR Apache-2.0

const KIND_KEY: u8 = 1;
const KIND_OVERFLOW: u8 = 4;
const KEY_RELEASED: i32 = 0;
const KEY_PRESSED: i32 = 1;
const EXTENDED_KEY: usize = 0x100;
const SCANCODE_MASK: usize = 0x7f;

#[cfg(feature = "test-trace")]
const F11_SCANCODE: u16 = 0x57;
#[cfg(feature = "test-trace")]
const F12_SCANCODE: u16 = 0x58;

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Update {
    Ignored,
    KeyChanged,
    Overflow,
    #[cfg(feature = "test-trace")]
    InjectFailure,
}

#[derive(Default)]
pub struct Keyboard {
    pressed: [u64; 4],
    discarding: bool,
}

impl Keyboard {
    pub fn update(&mut self, event: &[u8; 16]) -> Update {
        let kind = event[0];
        let code = u16::from_le_bytes([event[2], event[3]]);
        let value = i32::from_le_bytes([event[4], event[5], event[6], event[7]]);
        #[cfg(feature = "test-trace")]
        let kind = if (kind, code, value) == (KIND_KEY, F11_SCANCODE, KEY_PRESSED) {
            KIND_OVERFLOW
        } else {
            kind
        };
        if kind == KIND_OVERFLOW {
            self.pressed.fill(0);
            let first = !self.discarding;
            self.discarding = true;
            return if first {
                Update::Overflow
            } else {
                Update::Ignored
            };
        }
        if self.discarding || kind != KIND_KEY {
            return Update::Ignored;
        }
        #[cfg(feature = "test-trace")]
        if (code, value) == (F12_SCANCODE, KEY_PRESSED) {
            return Update::InjectFailure;
        }
        let code = usize::from(code);
        if code & !(EXTENDED_KEY | SCANCODE_MASK) != 0
            || !matches!(value, KEY_RELEASED | KEY_PRESSED)
        {
            return Update::Ignored;
        }
        let index = (code & SCANCODE_MASK) + usize::from(code & EXTENDED_KEY != 0) * 128;
        let word = &mut self.pressed[index / 64];
        let bit = 1 << (index % 64);
        let was_pressed = *word & bit != 0;
        let is_pressed = value == KEY_PRESSED;
        if was_pressed == is_pressed {
            return Update::Ignored;
        }
        *word ^= bit;
        Update::KeyChanged
    }

    /// The kernel reports an overflow before the older queued records. Ignore
    /// that backlog until an empty read so old presses cannot latch again.
    pub fn drained(&mut self) -> bool {
        core::mem::take(&mut self.discarding)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn key(code: u16, value: i32) -> [u8; 16] {
        let mut event = [0; 16];
        event[0] = KIND_KEY;
        event[2..4].copy_from_slice(&code.to_le_bytes());
        event[4..8].copy_from_slice(&value.to_le_bytes());
        event
    }

    #[test]
    fn overflow_clears_keys_and_ignores_stale_presses_until_empty() {
        let mut keyboard = Keyboard::default();
        for code in [0x1d, 0x11d] {
            assert_eq!(keyboard.update(&key(code, KEY_PRESSED)), Update::KeyChanged);
        }
        let mut overflow = [0; 16];
        overflow[0] = KIND_OVERFLOW;
        assert_eq!(keyboard.update(&overflow), Update::Overflow);
        assert_eq!(keyboard.update(&overflow), Update::Ignored);
        assert_eq!(keyboard.update(&key(0x1d, KEY_PRESSED)), Update::Ignored);
        assert!(keyboard.drained());
        assert!(!keyboard.drained());
        for code in [0x1d, 0x11d] {
            assert_eq!(keyboard.update(&key(code, KEY_RELEASED)), Update::Ignored);
            assert_eq!(keyboard.update(&key(code, KEY_PRESSED)), Update::KeyChanged);
        }
    }
}
