// SPDX-License-Identifier: MIT OR Apache-2.0

use crate::sak::{Detector, KeyEvent, SakEvent};
use libtoren::Error;

const INPUT_BATCH: usize = 32;

const KIND_KEY: u8 = 1;
const KIND_MOVE: u8 = 2;
const KIND_BUTTON: u8 = 3;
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
    KeyChanged(KeyEvent),
    PointerMove {
        axis: u16,
        delta: i32,
    },
    PointerButton {
        pressed: bool,
    },
    /// Right (1) or middle (2): only ever routed to a window (protocol 9).
    PointerOtherButton {
        button: u16,
        pressed: bool,
    },
    PointerWheel {
        steps: i32,
    },
    SecureAttention(SakEvent),
    Overflow,
    Resynchronized,
    #[cfg(feature = "test-trace")]
    InjectFailure,
}

#[derive(Default)]
pub struct Keyboard {
    pressed: [u64; 4],
    /// Pointer buttons held down, by code.
    buttons: u8,
    discarding: bool,
    sak: Detector,
}

impl Keyboard {
    pub fn reset_focus(&mut self) {
        self.pressed.fill(0);
        self.buttons = 0;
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
        if self.discarding {
            return Update::Ignored;
        }
        match kind {
            KIND_MOVE if code <= 1 => {
                return Update::PointerMove {
                    axis: code,
                    delta: value,
                };
            }
            KIND_MOVE if code == 2 && value != 0 => {
                return Update::PointerWheel { steps: value };
            }
            KIND_BUTTON if code <= 2 && matches!(value, 0 | 1) => {
                let pressed = value == 1;
                let bit = 1 << code;
                // A button held across the secure attention view was
                // released for the desktop when the view opened.
                if !pressed && self.buttons & bit == 0 {
                    return Update::Ignored;
                }
                self.buttons = self.buttons & !bit | u8::from(pressed) << code;
                return button(code, pressed);
            }
            KIND_KEY => {}
            _ => return Update::Ignored,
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
        let consumed = self.sak.consumed(key);
        if let Some(event) = self.sak.feed(key) {
            self.sak.reset();
            return Update::SecureAttention(event);
        }
        if consumed {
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
        Update::KeyChanged(key)
    }

    /// The kernel reports an overflow before the older queued records. Ignore
    /// that backlog until an empty read so old presses cannot latch again.
    pub fn drained(&mut self) -> bool {
        core::mem::take(&mut self.discarding)
    }
}

fn button(code: u16, pressed: bool) -> Update {
    match code {
        0 => Update::PointerButton { pressed },
        button => Update::PointerOtherButton { button, pressed },
    }
}

/// Read one batch for this pass and report each update with the time (ns
/// since boot) the kernel stamped on its event. A nonempty read needs another pass,
/// including a final empty read to complete overflow recovery.
pub fn drain_batch(
    keyboard: &mut Keyboard,
    read: impl FnOnce(&mut [[u8; 16]; INPUT_BATCH]) -> Result<usize, Error>,
    mut report: impl FnMut(Update, u64) -> Result<(), Error>,
) -> Result<bool, Error> {
    let mut events = [[0; 16]; INPUT_BATCH];
    let count = read(&mut events)?;
    if count == 0 {
        if keyboard.drained() {
            report(Update::Resynchronized, 0)?;
        }
        return Ok(false);
    }
    for event in events.get(..count).ok_or(Error::InvalidArgument)? {
        #[cfg(feature = "test-trace")]
        trace_pointer(event);
        let update = keyboard.update(event);
        let time = event_time(event);
        if matches!(update, Update::SecureAttention(_)) {
            let buttons = core::mem::take(&mut keyboard.buttons);
            for code in 0..3 {
                if buttons & (1 << code) != 0 {
                    report(button(code, false), time)?;
                }
            }
            // Release keys already delivered to the client before switching
            // to the trusted view. The trigger never entered this bitmap.
            for (word, mut bits) in core::mem::take(&mut keyboard.pressed)
                .into_iter()
                .enumerate()
            {
                while bits != 0 {
                    let index = word * 64 + bits.trailing_zeros() as usize;
                    let scancode = ((index & SCANCODE_MASK) | ((index & 128) << 1)) as u16;
                    let released = KeyEvent {
                        scancode,
                        pressed: false,
                    };
                    report(Update::KeyChanged(released), time)?;
                    bits &= bits - 1;
                }
            }
        }
        report(update, time)?;
    }
    Ok(true)
}

/// The event's `time_ms` on the scale of `clock_get`.
fn event_time(event: &[u8; 16]) -> u64 {
    let [.., a, b, c, d, e, f, g, h] = *event;
    u64::from_le_bytes([a, b, c, d, e, f, g, h]).saturating_mul(1_000_000)
}

#[cfg(feature = "test-trace")]
fn trace_pointer(event: &[u8; 16]) {
    let kind = match event[0] {
        KIND_MOVE => "motion",
        KIND_BUTTON => "button",
        _ => return,
    };
    let code = u16::from_le_bytes([event[2], event[3]]);
    let value = i32::from_le_bytes([event[4], event[5], event[6], event[7]]);
    trace_line(format_args!(
        "gui-control-server: pointer {kind} code={code} value={value}"
    ));
}

/// Where the pointer is after a batch of motion, for apps/toren_qemu.py.
#[cfg(feature = "test-menu-trace")]
pub fn trace_cursor(x: u32, y: u32) {
    trace_line(format_args!("gui-pointer: {x} {y}"));
}

/// One console write per line, so other output cannot split it.
#[cfg(feature = "test-menu-trace")]
pub fn trace_line(text: core::fmt::Arguments<'_>) {
    use core::fmt::{self, Write};

    struct Line {
        bytes: [u8; 80],
        len: usize,
    }
    impl Write for Line {
        fn write_str(&mut self, text: &str) -> fmt::Result {
            let end = self.len + text.len();
            self.bytes
                .get_mut(self.len..end)
                .ok_or(fmt::Error)?
                .copy_from_slice(text.as_bytes());
            self.len = end;
            Ok(())
        }
    }

    let mut line = Line {
        bytes: [0; 80],
        len: 0,
    };
    if writeln!(line, "{text}").is_ok()
        && let Ok(text) = core::str::from_utf8(&line.bytes[..line.len])
    {
        let _ = libtoren::debug_write(text);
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
    fn client_route_receives_ctrl_c_escape_and_delete() {
        let mut keyboard = Keyboard::default();
        for (code, value) in [
            (0x1d, KEY_PRESSED),
            (0x2e, KEY_PRESSED),
            (0x2e, KEY_RELEASED),
            (0x1d, KEY_RELEASED),
            (0x01, KEY_PRESSED),
            (0x01, KEY_RELEASED),
            (0x153, KEY_PRESSED),
            (0x153, KEY_RELEASED),
        ] {
            assert_eq!(
                keyboard.update(&key(code, value)),
                Update::KeyChanged(KeyEvent {
                    scancode: code,
                    pressed: value == KEY_PRESSED,
                })
            );
        }
    }

    #[test]
    fn client_route_never_receives_secure_attention_keys() {
        let mut keyboard = Keyboard::default();
        let mut forwarded = Vec::new();
        let mut held = std::collections::BTreeSet::new();
        let mut activations = 0;
        let events = [
            key(0x1d, KEY_PRESSED),
            key(0x38, KEY_PRESSED),
            key(0x2e, KEY_PRESSED),
            key(0x153, KEY_PRESSED),
            key(0x153, KEY_PRESSED),
            key(0x153, KEY_RELEASED),
            key(0x38, KEY_RELEASED),
            key(0x1d, KEY_RELEASED),
            key(0x2e, KEY_RELEASED),
            key(0x15b, KEY_PRESSED),
            key(0x01, KEY_PRESSED),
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
            |update, _| {
                match update {
                    Update::KeyChanged(key) => {
                        forwarded.push((key.scancode, key.pressed));
                        if key.pressed {
                            assert!(held.insert(key.scancode));
                        } else {
                            assert!(held.remove(&key.scancode));
                        }
                    }
                    Update::SecureAttention(..) => {
                        assert!(held.is_empty(), "release client keys before showing SAK");
                        activations += 1;
                    }
                    _ => {}
                }
                Ok(())
            },
        )
        .unwrap();
        assert_eq!(activations, 2);
        assert_eq!(
            forwarded,
            [
                (0x1d, true),
                (0x38, true),
                (0x2e, true),
                (0x1d, false),
                (0x2e, false),
                (0x38, false),
                (0x15b, true),
                (0x15b, false),
                (0x1e, true),
            ]
        );
    }

    #[test]
    fn held_buttons_are_released_once_before_secure_attention() {
        let button = |code: u16, value: i32| {
            let mut event = key(code, value);
            event[0] = KIND_BUTTON;
            event
        };
        let mut keyboard = Keyboard::default();
        let events = [
            button(1, 0),
            button(0, 1),
            button(2, 1),
            key(0x15b, KEY_PRESSED),
            key(0x01, KEY_PRESSED),
            button(0, 0),
            button(0, 1),
            button(0, 0),
        ];
        let mut seen = Vec::new();
        drain_batch(
            &mut keyboard,
            |out| {
                out[..events.len()].copy_from_slice(&events);
                Ok(events.len())
            },
            |update, _| {
                seen.push(update);
                Ok(())
            },
        )
        .unwrap();
        let left = |pressed| Update::PointerButton { pressed };
        let middle = |pressed| Update::PointerOtherButton { button: 2, pressed };
        let meta = |pressed| {
            Update::KeyChanged(KeyEvent {
                scancode: 0x15b,
                pressed,
            })
        };
        assert_eq!(
            seen,
            [
                Update::Ignored,
                left(true),
                middle(true),
                meta(true),
                left(false),
                middle(false),
                meta(false),
                Update::SecureAttention(SakEvent),
                Update::Ignored,
                left(true),
                left(false),
            ]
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
            false,
            &mut (),
            |_, _, _| {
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
                        |update, _| {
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
            assert_eq!(
                keyboard.update(&key(code, KEY_PRESSED)),
                Update::KeyChanged(KeyEvent {
                    scancode: code,
                    pressed: true,
                })
            );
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
            assert_eq!(
                keyboard.update(&key(code, KEY_PRESSED)),
                Update::KeyChanged(KeyEvent {
                    scancode: code,
                    pressed: true,
                })
            );
        }
    }
}
