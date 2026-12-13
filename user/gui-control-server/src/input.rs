// SPDX-License-Identifier: MIT OR Apache-2.0

use crate::sak::{Detector, KeyEvent, SakEvent};
use libtoren::Error;

const INPUT_BATCH: usize = 32;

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
    SecureAttention(SakEvent),
    Overflow,
    Resynchronized,
    #[cfg(feature = "test-trace")]
    InjectFailure,
}

#[derive(Default)]
pub struct Keyboard {
    pressed: [u64; 4],
    discarding: bool,
    sak: Detector,
}

impl Keyboard {
    pub fn reset_focus(&mut self) {
        self.pressed.fill(0);
        self.sak.reset();
    }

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
            self.reset_focus();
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
        let key = KeyEvent {
            scancode: code as u16,
            pressed: value == KEY_PRESSED,
        };
        if key.reserved() {
            if let Some(event) = self.sak.feed(key) {
                self.reset_focus();
                return Update::SecureAttention(event);
            }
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

/// Read one batch for this pass. A nonempty read needs another pass,
/// including a final empty read to complete overflow recovery.
pub fn drain_batch(
    keyboard: &mut Keyboard,
    read: impl FnOnce(&mut [[u8; 16]; INPUT_BATCH]) -> Result<usize, Error>,
    mut report: impl FnMut(Update) -> Result<(), Error>,
) -> Result<bool, Error> {
    let mut events = [[0; 16]; INPUT_BATCH];
    let count = read(&mut events)?;
    if count == 0 {
        if keyboard.drained() {
            report(Update::Resynchronized)?;
        }
        return Ok(false);
    }
    for event in events.get(..count).ok_or(Error::InvalidArgument)? {
        report(keyboard.update(event))?;
    }
    Ok(true)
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
    fn client_route_never_receives_secure_attention_keys() {
        let mut keyboard = Keyboard::default();
        let mut forwarded = 0;
        let mut activations = 0;
        let events = [
            key(0x1d, KEY_PRESSED),
            key(0x38, KEY_PRESSED),
            key(0x153, KEY_PRESSED),
            key(0x153, KEY_RELEASED),
            key(0x38, KEY_RELEASED),
            key(0x1d, KEY_RELEASED),
            key(0x15b, KEY_PRESSED),
            key(0x01, KEY_PRESSED),
            key(0x01, KEY_RELEASED),
            key(0x15b, KEY_RELEASED),
            key(0x1e, KEY_PRESSED),
        ];
        drain_batch(
            &mut keyboard,
            |out| {
                out[..events.len()].copy_from_slice(&events);
                Ok(events.len())
            },
            |update| {
                forwarded += usize::from(update == Update::KeyChanged);
                activations += usize::from(matches!(update, Update::SecureAttention(_)));
                Ok(())
            },
        )
        .unwrap();
        assert_eq!(activations, 2);
        assert_eq!(
            forwarded, 1,
            "only the ordinary key may reach the client route"
        );
    }

    #[test]
    fn input_backlog_yields_to_client_dispatch_and_resynchronizes_after_empty() {
        use crate::connections::{ConnectionStatus, INPUT_READY, serve_connections};
        use core::cell::Cell;

        let mut keyboard = Keyboard::default();
        let pending = Cell::new(INPUT_READY | 1);
        let queued = Cell::new(INPUT_BATCH * 2 + 1);
        let mut slots = [Some(())];
        let mut reads = 0;
        let serviced = Cell::new(false);
        let mut recovered = false;
        serve_connections(
            &mut slots,
            &mut (),
            |_| {
                let ready = pending.replace(0);
                assert_ne!(ready, 0, "test notifications must wake the loop");
                if ready & INPUT_READY != 0 {
                    if drain_batch(
                        &mut keyboard,
                        |events| {
                            let count = queued.get().min(events.len());
                            queued.set(queued.get() - count);
                            reads += 1;
                            if reads == 1 {
                                events[0][0] = KIND_OVERFLOW;
                            }
                            Ok(count)
                        },
                        |update| {
                            if update == Update::Resynchronized {
                                assert_eq!(queued.get(), 0);
                                recovered = true;
                            }
                            Ok(())
                        },
                    )? {
                        pending.set(INPUT_READY);
                    }
                    if pending.get() == 0 {
                        pending.set(1);
                    }
                }
                Ok::<_, Error>(ready & !INPUT_READY)
            },
            |_, _| {
                if serviced.get() {
                    assert_eq!(queued.get(), 0);
                    Ok(ConnectionStatus::Disconnect)
                } else {
                    assert_eq!(queued.get(), INPUT_BATCH + 1);
                    serviced.set(true);
                    Ok(ConnectionStatus::Idle)
                }
            },
            |_, _| {},
        )
        .unwrap();
        assert_eq!(reads, 4);
        assert!(recovered);
    }

    #[test]
    fn overflow_clears_keys_and_ignores_stale_presses_until_empty() {
        let mut keyboard = Keyboard::default();
        for code in [0x1e, 0x14d] {
            assert_eq!(keyboard.update(&key(code, KEY_PRESSED)), Update::KeyChanged);
        }
        let mut overflow = [0; 16];
        overflow[0] = KIND_OVERFLOW;
        assert_eq!(keyboard.update(&overflow), Update::Overflow);
        assert_eq!(keyboard.update(&overflow), Update::Ignored);
        assert_eq!(keyboard.update(&key(0x1e, KEY_PRESSED)), Update::Ignored);
        assert!(keyboard.drained());
        assert!(!keyboard.drained());
        for code in [0x1e, 0x14d] {
            assert_eq!(keyboard.update(&key(code, KEY_RELEASED)), Update::Ignored);
            assert_eq!(keyboard.update(&key(code, KEY_PRESSED)), Update::KeyChanged);
        }
    }
}
