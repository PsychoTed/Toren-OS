// SPDX-License-Identifier: MIT OR Apache-2.0
#![forbid(unsafe_code)]

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct KeyEvent {
    pub scancode: u16,
    pub pressed: bool,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct SakEvent;

const CTRL: u8 = 0b0000_0011;
const ALT: u8 = 0b0000_1100;
const SUPER: u8 = 0b0011_0000;
const DELETE: u8 = 0b0100_0000;
const ESCAPE: u8 = 0b1000_0000;

fn mask(code: u16) -> u8 {
    // Set 1 with the ABI's E0 marker in bit 8.
    match code {
        0x01d => 1,
        0x11d => 2,
        0x038 => 4,
        0x138 => 8,
        0x15b => 16,
        0x15c => 32,
        0x153 => DELETE,
        0x001 => ESCAPE,
        _ => 0,
    }
}

#[derive(Default)]
pub struct Detector {
    held: u8,
    eligible: u8,
    consumed: u8,
}

impl Detector {
    pub fn reset(&mut self) {
        // Held keys remain tracked so their typematic repeats cannot become
        // fresh presses across a focus boundary.
        self.eligible = 0;
    }

    /// Query before feeding the event, since feeding a release clears it.
    pub fn consumed(&self, event: KeyEvent) -> bool {
        self.consumed & mask(event.scancode) != 0
    }

    pub fn feed(&mut self, event: KeyEvent) -> Option<SakEvent> {
        let bit = mask(event.scancode);
        if !event.pressed {
            self.held &= !bit;
            self.eligible &= !bit;
            self.consumed &= !bit;
            return None;
        }
        if bit == 0 || self.held & bit != 0 {
            return None;
        }
        self.held |= bit;
        self.eligible |= bit;
        let completes = match bit {
            DELETE => self.eligible & CTRL != 0 && self.eligible & ALT != 0,
            ESCAPE => self.eligible & SUPER != 0,
            _ => false,
        };
        if completes {
            self.consumed |= bit;
        }
        completes.then_some(SakEvent)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn press(scancode: u16) -> KeyEvent {
        KeyEvent {
            scancode,
            pressed: true,
        }
    }

    fn release(scancode: u16) -> KeyEvent {
        KeyEvent {
            scancode,
            pressed: false,
        }
    }

    #[test]
    fn both_chords_with_either_modifier_side_and_held_modifiers() {
        for (ctrl, alt, super_key) in [(0x01d, 0x138, 0x15b), (0x11d, 0x038, 0x15c)] {
            let mut d = Detector::default();
            assert_eq!(d.feed(press(alt)), None);
            assert_eq!(d.feed(press(ctrl)), None);
            assert_eq!(d.feed(press(0x153)), Some(SakEvent));
            assert_eq!(d.feed(press(0x153)), None);
            assert_eq!(d.feed(release(0x153)), None);
            assert_eq!(d.feed(press(0x153)), Some(SakEvent));
            assert_eq!(d.feed(press(super_key)), None);
            assert_eq!(d.feed(press(0x001)), Some(SakEvent));
        }
    }

    #[test]
    fn partial_wrong_order_and_release_before_completion() {
        let mut d = Detector::default();
        for event in [
            press(0x153),
            press(0x01d),
            press(0x038),
            press(0x153),
            release(0x153),
            release(0x01d),
            press(0x153),
            press(0x001),
            press(0x15b),
            press(0x001),
            release(0x001),
            release(0x15b),
            press(0x001),
        ] {
            assert_eq!(d.feed(event), None);
        }
    }

    #[test]
    fn focus_reset_requires_a_fresh_modifier_press() {
        let mut d = Detector::default();
        assert_eq!(d.feed(press(0x15b)), None);
        d.reset();
        assert_eq!(d.feed(press(0x15b)), None);
        assert_eq!(d.feed(press(0x001)), None);
        assert_eq!(d.feed(release(0x001)), None);
        assert_eq!(d.feed(release(0x15b)), None);
        assert_eq!(d.feed(press(0x15b)), None);
        assert_eq!(d.feed(press(0x001)), Some(SakEvent));
    }
}
