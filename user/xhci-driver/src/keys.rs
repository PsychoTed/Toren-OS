// SPDX-License-Identifier: MIT OR Apache-2.0
//! USB boot keyboard reports as set-1 key entries for the kernel's keyboard
//! input (`input_push`, ABI 0.19), with key repeat like a PS/2 keyboard.
//!
//! A key entry is bits 0-6 the set-1 scancode, bit 7 released, bit 8 the
//! `0xE0` prefix. USB keyboards report the keys held down; this module turns
//! the difference between two reports into releases, then presses.

use crate::hid::KeyboardReport;

pub const RELEASE: u16 = 0x80;
pub const EXTENDED: u16 = 0x100;
/// PS/2 typematic defaults after reset: 500 ms delay, 10.9 keys a second.
pub const REPEAT_DELAY_NS: u64 = 500_000_000;
pub const REPEAT_PERIOD_NS: u64 = 92_000_000;
/// Eight modifiers and six keys released, six keys pressed.
pub const MAX_BATCH: usize = 20;

/// Left Ctrl, Shift, Alt, GUI, then the right ones (HID modifier bits 0-7).
const MODIFIERS: [u16; 8] = [
    0x1d,
    0x2a,
    0x38,
    EXTENDED | 0x5b,
    EXTENDED | 0x1d,
    0x36,
    EXTENDED | 0x38,
    EXTENDED | 0x5c,
];

/// The set-1 key for a HID keyboard usage (page 7), if it has one. Pause
/// has no single make code and is left out.
pub fn scancode(usage: u8) -> Option<u16> {
    const LETTERS: [u8; 26] = [
        0x1e, 0x30, 0x2e, 0x20, 0x12, 0x21, 0x22, 0x23, 0x17, 0x24, 0x25, 0x26, 0x32, 0x31, 0x18,
        0x19, 0x10, 0x13, 0x1f, 0x14, 0x16, 0x2f, 0x11, 0x2d, 0x15, 0x2c,
    ];
    // 0x28..=0x39: Enter, Escape, Backspace, Tab, Space, - = [ ] \ # ; ' ` , . / Caps Lock
    const SYMBOLS: [u8; 18] = [
        0x1c, 0x01, 0x0e, 0x0f, 0x39, 0x0c, 0x0d, 0x1a, 0x1b, 0x2b, 0x2b, 0x27, 0x28, 0x29, 0x33,
        0x34, 0x35, 0x3a,
    ];
    // 0x53..=0x63: Num Lock, keypad / * - + Enter 1-9 0 .
    const KEYPAD: [u16; 17] = [
        0x45,
        EXTENDED | 0x35,
        0x37,
        0x4a,
        0x4e,
        EXTENDED | 0x1c,
        0x4f,
        0x50,
        0x51,
        0x4b,
        0x4c,
        0x4d,
        0x47,
        0x48,
        0x49,
        0x52,
        0x53,
    ];
    let code = match usage {
        0x04..=0x1d => u16::from(LETTERS[usize::from(usage - 0x04)]),
        0x1e..=0x26 => u16::from(usage - 0x1e + 0x02),
        0x27 => 0x0b,
        0x28..=0x39 => u16::from(SYMBOLS[usize::from(usage - 0x28)]),
        0x3a..=0x43 => u16::from(usage - 0x3a + 0x3b),
        0x44 => 0x57,
        0x45 => 0x58,
        0x46 => EXTENDED | 0x37,
        0x47 => 0x46,
        // Pause: set 1 has no plain code for it; E0 46 is Ctrl+Pause (Break).
        0x48 => EXTENDED | 0x46,
        0x49 => EXTENDED | 0x52,
        0x4a => EXTENDED | 0x47,
        0x4b => EXTENDED | 0x49,
        0x4c => EXTENDED | 0x53,
        0x4d => EXTENDED | 0x4f,
        0x4e => EXTENDED | 0x51,
        0x4f => EXTENDED | 0x4d,
        0x50 => EXTENDED | 0x4b,
        0x51 => EXTENDED | 0x50,
        0x52 => EXTENDED | 0x48,
        0x53..=0x63 => KEYPAD[usize::from(usage - 0x53)],
        0x64 => 0x56,
        0x65 => EXTENDED | 0x5d,
        0x87 => 0x73,
        0x88 => 0x70,
        0x89 => 0x7d,
        0x8a => 0x79,
        0x8b => 0x7b,
        _ => return None,
    };
    Some(code)
}

/// Key entries for one `input_push` call.
#[derive(Debug, Default, PartialEq, Eq)]
pub struct Batch {
    keys: [u16; MAX_BATCH],
    len: usize,
}

impl Batch {
    fn push(&mut self, key: u16) {
        // A report has at most 8 modifiers and 6 keys in each direction.
        if self.len < MAX_BATCH {
            self.keys[self.len] = key;
            self.len += 1;
        }
    }

    pub fn as_slice(&self) -> &[u16] {
        &self.keys[..self.len]
    }

    pub fn is_empty(&self) -> bool {
        self.len == 0
    }
}

/// Keys the kernel could not take yet (its queue was full), oldest first.
#[derive(Debug)]
pub struct Backlog {
    keys: [u16; Self::CAPACITY],
    len: usize,
}

/// Key entries per `input_push` call.
pub const PUSH_MAX: usize = 32;

impl Default for Backlog {
    fn default() -> Self {
        Self {
            keys: [0; Self::CAPACITY],
            len: 0,
        }
    }
}

impl Backlog {
    pub const CAPACITY: usize = 64;

    /// Queue a whole batch, or none of it when it does not fit (`false`).
    pub fn add(&mut self, keys: &[u16]) -> bool {
        if Self::CAPACITY - self.len < keys.len() {
            return false;
        }
        self.keys[self.len..self.len + keys.len()].copy_from_slice(keys);
        self.len += keys.len();
        true
    }

    pub fn is_empty(&self) -> bool {
        self.len == 0
    }

    /// Hand keys to `push` in order, at most `PUSH_MAX` a call, until it
    /// refuses (`Err(false)`: full, try again later) or fails for good
    /// (`Err(true)`: the keys are dropped). Returns whether keys remain.
    pub fn flush<E>(
        &mut self,
        mut push: impl FnMut(&[u16]) -> Result<(), E>,
        full: impl Fn(&E) -> bool,
    ) -> Result<bool, E> {
        let mut sent = 0;
        while sent < self.len {
            let end = (sent + PUSH_MAX).min(self.len);
            match push(&self.keys[sent..end]) {
                Ok(()) => sent = end,
                Err(error) if full(&error) => break,
                Err(error) => {
                    self.len = 0;
                    return Err(error);
                }
            }
        }
        self.keys.copy_within(sent..self.len, 0);
        self.len -= sent;
        Ok(self.len != 0)
    }
}

/// The keys one keyboard holds down, and its key repeat.
#[derive(Debug, Default)]
pub struct Keyboard {
    modifiers: u8,
    keys: [u8; 6],
    /// The key repeating and when it repeats next.
    repeat: Option<(u16, u64)>,
    /// Usages pressed that have no set-1 code, one bit each, so each is
    /// reported once (DOS-206: a key that never reaches the console).
    unmapped_seen: [u32; 8],
    unmapped_new: Option<u8>,
}

impl Keyboard {
    /// The change from the last report: releases first, then presses.
    pub fn report(&mut self, report: &KeyboardReport, now: u64) -> Batch {
        let mut batch = Batch::default();
        let released = self.modifiers & !report.modifiers;
        let pressed = report.modifiers & !self.modifiers;
        for (bit, key) in MODIFIERS.iter().enumerate() {
            if released & (1 << bit) != 0 {
                batch.push(key | RELEASE);
            }
        }
        for (index, usage) in self.keys.iter().copied().enumerate() {
            if usage != 0
                && !report.keys.contains(&usage)
                && !self.keys[..index].contains(&usage)
                && let Some(key) = scancode(usage)
            {
                batch.push(key | RELEASE);
                if self.repeat.is_some_and(|(repeating, _)| repeating == key) {
                    self.repeat = None;
                }
            }
        }
        for (bit, key) in MODIFIERS.iter().enumerate() {
            if pressed & (1 << bit) != 0 {
                batch.push(*key);
            }
        }
        for (index, usage) in report.keys.iter().copied().enumerate() {
            // Ignore a usage repeated within one report.
            if usage == 0 || self.keys.contains(&usage) || report.keys[..index].contains(&usage) {
                continue;
            }
            if let Some(key) = scancode(usage) {
                batch.push(key);
                // As on PS/2: the last key pressed is the one that repeats.
                self.repeat = Some((key, now.saturating_add(REPEAT_DELAY_NS)));
            } else {
                let (word, bit) = (usize::from(usage / 32), 1 << (usage % 32));
                if self.unmapped_seen[word] & bit == 0 {
                    self.unmapped_seen[word] |= bit;
                    self.unmapped_new = Some(usage);
                }
            }
        }
        self.modifiers = report.modifiers;
        self.keys = report.keys;
        batch
    }

    /// Release everything held (the keyboard went away).
    pub fn release_all(&mut self) -> Batch {
        let batch = self.report(
            &KeyboardReport {
                modifiers: 0,
                keys: [0; 6],
            },
            0,
        );
        self.repeat = None;
        batch
    }

    /// A usage pressed for the first time that has no set-1 code, to log.
    pub fn take_unmapped(&mut self) -> Option<u8> {
        self.unmapped_new.take()
    }

    pub fn holding(&self) -> bool {
        self.modifiers != 0 || self.keys != [0; 6]
    }

    /// When the held key repeats next.
    pub fn next_repeat(&self) -> Option<u64> {
        self.repeat.map(|(_, at)| at)
    }

    /// The key to repeat now, if one is due. A late call repeats once and
    /// schedules the next repeat from `now`, so a stalled driver does not
    /// burst.
    pub fn repeat_due(&mut self, now: u64) -> Option<u16> {
        let (key, at) = self.repeat?;
        if now < at {
            return None;
        }
        self.repeat = Some((key, now.saturating_add(REPEAT_PERIOD_NS)));
        Some(key)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn report(modifiers: u8, keys: &[u8]) -> KeyboardReport {
        let mut all = [0; 6];
        all[..keys.len()].copy_from_slice(keys);
        KeyboardReport {
            modifiers,
            keys: all,
        }
    }

    #[test]
    fn scancodes_match_set_one() {
        assert_eq!(scancode(0x04), Some(0x1e)); // a
        assert_eq!(scancode(0x1d), Some(0x2c)); // z
        assert_eq!(scancode(0x1e), Some(0x02)); // 1
        assert_eq!(scancode(0x26), Some(0x0a)); // 9
        assert_eq!(scancode(0x27), Some(0x0b)); // 0
        assert_eq!(scancode(0x28), Some(0x1c)); // Enter
        assert_eq!(scancode(0x39), Some(0x3a)); // Caps Lock
        assert_eq!(scancode(0x3a), Some(0x3b)); // F1
        assert_eq!(scancode(0x43), Some(0x44)); // F10
        assert_eq!(scancode(0x45), Some(0x58)); // F12
        assert_eq!(scancode(0x4f), Some(EXTENDED | 0x4d)); // Right
        assert_eq!(scancode(0x52), Some(EXTENDED | 0x48)); // Up
        assert_eq!(scancode(0x58), Some(EXTENDED | 0x1c)); // Keypad Enter
        assert_eq!(scancode(0x62), Some(0x52)); // Keypad 0
        assert_eq!(scancode(0x63), Some(0x53)); // Keypad .
        assert_eq!(scancode(0x64), Some(0x56)); // Non-US \ (< > on Swedish)
        assert_eq!(scancode(0x47), Some(0x46)); // Scroll Lock
        assert_eq!(scancode(0x48), Some(EXTENDED | 0x46)); // Pause
        assert_eq!(scancode(0x4b), Some(EXTENDED | 0x49)); // Page Up
        assert_eq!(scancode(0x4e), Some(EXTENDED | 0x51)); // Page Down
        assert_eq!(scancode(0x66), None); // Power
        assert_eq!(scancode(0x00), None);
        assert_eq!(scancode(0xe0), None); // modifiers come from the bit field
    }

    #[test]
    fn every_scancode_is_a_valid_entry() {
        for usage in 0..=u8::MAX {
            if let Some(key) = scancode(usage) {
                assert!(
                    key & 0x7f != 0 && key & !(EXTENDED | 0x7f) == 0,
                    "{usage:#x}"
                );
            }
        }
    }

    #[test]
    fn report_differences_release_then_press() {
        let mut keyboard = Keyboard::default();
        // Left Shift + a.
        let batch = keyboard.report(&report(0x02, &[0x04]), 0);
        assert_eq!(batch.as_slice(), &[0x2a, 0x1e]);
        // Release a, press b, keep Shift.
        let batch = keyboard.report(&report(0x02, &[0x05]), 1);
        assert_eq!(batch.as_slice(), &[0x1e | RELEASE, 0x30]);
        // Right Alt (AltGr) down, Shift up.
        let batch = keyboard.report(&report(0x40, &[0x05]), 2);
        assert_eq!(batch.as_slice(), &[0x2a | RELEASE, EXTENDED | 0x38]);
        let batch = keyboard.release_all();
        assert_eq!(
            batch.as_slice(),
            &[EXTENDED | 0x38 | RELEASE, 0x30 | RELEASE]
        );
        assert!(!keyboard.holding());
        assert!(keyboard.release_all().is_empty());
    }

    #[test]
    fn duplicate_and_unknown_usages_are_ignored() {
        let mut keyboard = Keyboard::default();
        let batch = keyboard.report(&report(0, &[0x04, 0x04, 0x66, 0xff]), 0);
        assert_eq!(batch.as_slice(), &[0x1e]);
        let batch = keyboard.report(&report(0, &[]), 0);
        assert_eq!(batch.as_slice(), &[0x1e | RELEASE]);
    }

    #[test]
    fn unmapped_usage_is_reported_once() {
        let mut keyboard = Keyboard::default();
        keyboard.report(&report(0, &[0x04]), 0);
        assert_eq!(keyboard.take_unmapped(), None);
        keyboard.report(&report(0, &[0x04, 0x66]), 0); // Power
        assert_eq!(keyboard.take_unmapped(), Some(0x66));
        assert_eq!(keyboard.take_unmapped(), None);
        keyboard.report(&report(0, &[]), 0);
        keyboard.report(&report(0, &[0x66]), 0);
        assert_eq!(keyboard.take_unmapped(), None);
    }

    #[test]
    fn navigation_keys_and_keypad_are_distinct() {
        // DOS-206: Page Up/Down keep their own extended codes; keypad 9/3
        // send the plain codes the kernel decodes by Num Lock.
        assert_eq!(scancode(0x4b), Some(EXTENDED | 0x49)); // Page Up
        assert_eq!(scancode(0x4e), Some(EXTENDED | 0x51)); // Page Down
        assert_eq!(scancode(0x61), Some(0x49)); // keypad 9
        assert_eq!(scancode(0x5b), Some(0x51)); // keypad 3
        assert_eq!(scancode(0x53), Some(0x45)); // Num Lock
    }

    #[test]
    fn full_report_fits_one_batch() {
        let mut keyboard = Keyboard::default();
        let batch = keyboard.report(&report(0xff, &[4, 5, 6, 7, 8, 9]), 0);
        assert_eq!(batch.as_slice().len(), 14);
        let batch = keyboard.report(&report(0, &[10, 11, 12, 13, 14, 15]), 0);
        assert_eq!(batch.as_slice().len(), MAX_BATCH);
    }

    #[test]
    fn last_pressed_key_repeats_until_released() {
        let mut keyboard = Keyboard::default();
        keyboard.report(&report(0, &[0x04]), 1_000);
        assert_eq!(keyboard.next_repeat(), Some(1_000 + REPEAT_DELAY_NS));
        assert_eq!(keyboard.repeat_due(1_000 + REPEAT_DELAY_NS - 1), None);
        assert_eq!(keyboard.repeat_due(1_000 + REPEAT_DELAY_NS), Some(0x1e));
        assert_eq!(
            keyboard.next_repeat(),
            Some(1_000 + REPEAT_DELAY_NS + REPEAT_PERIOD_NS)
        );
        // b joins: b repeats, after its own delay.
        keyboard.report(&report(0, &[0x04, 0x05]), 2_000_000_000);
        assert_eq!(
            keyboard.repeat_due(2_000_000_000 + REPEAT_DELAY_NS),
            Some(0x30)
        );
        // Releasing a keeps b repeating; releasing b stops it.
        keyboard.report(&report(0, &[0x05]), 3_000_000_000);
        assert!(keyboard.next_repeat().is_some());
        keyboard.report(&report(0, &[]), 3_000_000_001);
        assert_eq!(keyboard.next_repeat(), None);
        assert_eq!(keyboard.repeat_due(u64::MAX), None);
    }

    #[test]
    fn modifiers_do_not_repeat_or_cancel_repeat() {
        let mut keyboard = Keyboard::default();
        keyboard.report(&report(0x01, &[]), 0);
        assert_eq!(keyboard.next_repeat(), None);
        keyboard.report(&report(0x01, &[0x04]), 0);
        keyboard.report(&report(0x00, &[0x04]), 1);
        assert_eq!(keyboard.repeat_due(REPEAT_DELAY_NS), Some(0x1e));
    }

    #[test]
    fn backlog_keeps_order_and_waits_when_full() {
        let mut backlog = Backlog::default();
        let keys: [u16; 40] = core::array::from_fn(|i| i as u16 + 1);
        assert!(backlog.add(&keys));
        assert!(!backlog.add(&keys)); // all or none
        let mut got = [0u16; 64];
        let mut n = 0;
        let mut calls = 0;
        let remaining = backlog
            .flush(
                |batch| {
                    calls += 1;
                    if calls == 2 {
                        return Err(6);
                    }
                    got[n..n + batch.len()].copy_from_slice(batch);
                    n += batch.len();
                    Ok(())
                },
                |code| *code == 6,
            )
            .unwrap();
        assert!(remaining && n == PUSH_MAX);
        assert!(
            backlog.flush(
                |batch| {
                    got[n..n + batch.len()].copy_from_slice(batch);
                    n += batch.len();
                    Ok::<(), u32>(())
                },
                |_| false
            ) == Ok(false)
        );
        assert_eq!(&got[..n], &keys);
        assert!(backlog.add(&keys[..1]));
        assert_eq!(backlog.flush(|_| Err(5), |code| *code == 6), Err(5));
        assert!(backlog.is_empty());
    }

    #[test]
    fn late_repeat_does_not_burst() {
        let mut keyboard = Keyboard::default();
        keyboard.report(&report(0, &[0x04]), 0);
        let late = 10 * REPEAT_DELAY_NS;
        assert_eq!(keyboard.repeat_due(late), Some(0x1e));
        assert_eq!(keyboard.repeat_due(late), None);
        assert_eq!(keyboard.next_repeat(), Some(late + REPEAT_PERIOD_NS));
    }
}
