//! Keys from a serial terminal: escape sequences and UTF-8, a small state
//! machine that every architecture's serial port feeds byte by byte.

use super::Key;
use core::sync::atomic::{AtomicU8, Ordering};

static SER_STATE: AtomicU8 = AtomicU8::new(0);
static SER_UTF8: AtomicU8 = AtomicU8::new(0);

/// The next byte from the serial terminal: a key when it ends one.
pub fn decode(b: u8) -> Option<Key> {
    match SER_STATE.load(Ordering::Relaxed) {
        1 => {
            SER_STATE.store(if b == b'[' { 2 } else { 0 }, Ordering::Relaxed);
            // The key alone could also be the start of a sequence, so it takes two.
            return (b == 0x1B).then_some(Key::Escape);
        }
        2 => {
            SER_STATE.store(0, Ordering::Relaxed);
            return match b {
                b'A' => Some(Key::Up),
                b'B' => Some(Key::Down),
                b'C' => Some(Key::Right),
                b'D' => Some(Key::Left),
                b'H' => Some(Key::Home),
                b'F' => Some(Key::End),
                b'0'..=b'9' => {
                    SER_UTF8.store(b, Ordering::Relaxed);
                    SER_STATE.store(4, Ordering::Relaxed);
                    None
                }
                _ => None,
            };
        }
        // `ESC [ digit`: up to the last character of the sequence.
        4 => {
            if matches!(b, b' '..=b'?') {
                // More than one digit: none of ours.
                SER_UTF8.store(0, Ordering::Relaxed);
                return None;
            }
            SER_STATE.store(0, Ordering::Relaxed);
            return match (b, SER_UTF8.load(Ordering::Relaxed)) {
                (b'~', b'1' | b'7') => Some(Key::Home),
                (b'~', b'4' | b'8') => Some(Key::End),
                (b'~', b'2') => Some(Key::Insert),
                (b'~', b'3') => Some(Key::Delete),
                _ => None,
            };
        }
        3 => {
            SER_STATE.store(0, Ordering::Relaxed);
            let lead = SER_UTF8.load(Ordering::Relaxed) as u32;
            let cp = ((lead & 0x1F) << 6) | (b as u32 & 0x3F);
            return char::from_u32(cp).map(Key::Char);
        }
        _ => {}
    }
    match b {
        0x1B => {
            SER_STATE.store(1, Ordering::Relaxed);
            None
        }
        0xC0..=0xDF => {
            SER_UTF8.store(b, Ordering::Relaxed);
            SER_STATE.store(3, Ordering::Relaxed);
            None
        }
        b'\r' | b'\n' => Some(Key::Enter),
        0x08 | 0x7F => Some(Key::Backspace),
        b'\t' => Some(Key::Tab),
        0x03 => Some(Key::CtrlC),
        0x04 => Some(Key::CtrlD),
        0x0C => Some(Key::CtrlL),
        0x01..=0x1A => Some(Key::Ctrl(char::from(b'a' + b - 1))),
        0x20..=0x7E => Some(Key::Char(b as char)),
        _ => None,
    }
}
