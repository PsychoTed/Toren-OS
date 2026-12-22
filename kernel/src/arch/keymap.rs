//! Scancodes (set 1) as console keys: the layouts and the modifier state. For a PS/2 keyboard
//! and for the drivers in user space, on every architecture.

use super::{Key, Keymap};
use core::sync::atomic::{AtomicBool, AtomicU8, Ordering};

static SHIFT: AtomicBool = AtomicBool::new(false);
static CTRL: AtomicBool = AtomicBool::new(false);
static ALTGR: AtomicBool = AtomicBool::new(false);
static CAPS: AtomicBool = AtomicBool::new(false);
/// Num Lock: on, as firmware leaves it on most PCs and as the GUI keymap
/// starts (`gui/keymap`): the keypad types digits. Off, keypad 8/2/4/6 are
/// the arrows and 9/3 Page Up/Down, as on Windows and Linux (DOS-206).
/// The keyboard's LED does not follow yet.
static NUM_LOCK: AtomicBool = AtomicBool::new(true);
static EXTENDED: AtomicBool = AtomicBool::new(false);
/// Bytes left of a PS/2 `0xE1` sequence (Pause: `E1 1D 45 E1 9D C5`).
static PAUSE_BYTES: AtomicU8 = AtomicU8::new(0);
static MAP: AtomicU8 = AtomicU8::new(1); // 0 = se, 1 = us (standard tills bootraden säger annat)

pub fn set_keymap(map: Keymap) {
    MAP.store(if map == Keymap::Se { 0 } else { 1 }, Ordering::Relaxed);
}

/// Whether Num Lock is on for the console's keypad (DOS-206, `keytest`).
pub fn num_lock() -> bool {
    NUM_LOCK.load(Ordering::Relaxed)
}

pub fn keymap() -> Keymap {
    if MAP.load(Ordering::Relaxed) == 0 { Keymap::Se } else { Keymap::Us }
}
/// A scancode (set 1) as a console key, keeping modifier state.
pub fn decode_key(code: u8) -> Option<Key> {
    // Pause has no break code and its own prefix: swallow both halves of
    // the sequence so its 0x1D/0x9D never touch the Ctrl state, and report
    // the key once, on the make half.
    if code == 0xE1 {
        PAUSE_BYTES.store(2, Ordering::Relaxed);
        return None;
    }
    let left = PAUSE_BYTES.load(Ordering::Relaxed);
    if left > 0 {
        PAUSE_BYTES.store(left - 1, Ordering::Relaxed);
        return (code == 0x45).then_some(Key::Freeze);
    }
    if code == 0xE0 {
        EXTENDED.store(true, Ordering::Relaxed);
        return None;
    }
    let extended = EXTENDED.swap(false, Ordering::Relaxed);
    decode_key_event(extended, code)
}

/// A complete set-1 key (`extended` = sent after `0xE0`, bit 7 of `code` =
/// release) as a console key. Leaves the PS/2 prefix state alone, so keys
/// from a USB keyboard cannot split a PS/2 `0xE0` sequence.
pub fn decode_key_event(extended: bool, code: u8) -> Option<Key> {
    let released = code & 0x80 != 0;
    let code = code & 0x7F;

    // Modifierare
    match (extended, code) {
        (false, 0x2A) | (false, 0x36) => {
            SHIFT.store(!released, Ordering::Relaxed);
            return None;
        }
        (_, 0x1D) => {
            CTRL.store(!released, Ordering::Relaxed);
            return None;
        }
        (true, 0x38) => {
            ALTGR.store(!released, Ordering::Relaxed);
            return None;
        }
        _ => {}
    }
    if released {
        return None;
    }
    if extended {
        return match code {
            0x48 => Some(Key::Up),
            0x50 => Some(Key::Down),
            0x4B => Some(Key::Left),
            0x4D => Some(Key::Right),
            0x1C => Some(Key::Enter), // Enter på numeriska tangentbordet
            0x35 => Some(Key::Char('/')), // keypad /
            0x49 => Some(Key::PageUp),
            0x51 => Some(Key::PageDown),
            0x47 => Some(Key::Home),
            0x4F => Some(Key::End),
            0x52 => Some(Key::Insert),
            0x53 => Some(Key::Delete),
            // Ctrl+Pause (Break) in set 1, and Pause from a USB keyboard.
            0x46 => Some(Key::Freeze),
            _ => None,
        };
    }
    match code {
        0x3A => {
            CAPS.fetch_xor(true, Ordering::Relaxed);
            return None;
        }
        0x01 => return Some(Key::Escape),
        0x1C => return Some(Key::Enter),
        0x0E => return Some(Key::Backspace),
        0x0F => return Some(Key::Tab),
        0x46 => return Some(Key::Freeze), // Scroll Lock
        0x39 => return Some(Key::Char(' ')),
        0x45 => {
            NUM_LOCK.fetch_xor(true, Ordering::Relaxed);
            return None;
        }
        0x37 => return Some(Key::Char('*')), // keypad *
        0x4A => return Some(Key::Char('-')), // keypad -
        0x4E => return Some(Key::Char('+')), // keypad +
        0x47..=0x53 => return keypad(code),
        _ => {}
    }

    let shift = SHIFT.load(Ordering::Relaxed);
    let ctrl = CTRL.load(Ordering::Relaxed);
    let altgr = ALTGR.load(Ordering::Relaxed);
    let se = MAP.load(Ordering::Relaxed) == 0;

    let c = if se { map_se(code, shift, altgr) } else { map_us(code, shift) }?;

    if ctrl {
        return match c.to_ascii_lowercase() {
            'c' => Some(Key::CtrlC),
            'd' => Some(Key::CtrlD),
            'l' => Some(Key::CtrlL),
            c @ 'a'..='z' => Some(Key::Ctrl(c)),
            _ => None,
        };
    }
    // Caps Lock vänder skiftläget på bokstäver
    let c = if CAPS.load(Ordering::Relaxed) && c.is_alphabetic() {
        if c.is_lowercase() { upper(c) } else { lower(c) }
    } else {
        c
    };
    Some(Key::Char(c))
}

/// Keypad 7 8 9 4 5 6 1 2 3 0 . (set-1 0x47..=0x53 without `0xE0`): digits
/// with Num Lock on, else the navigation key printed on them (as
/// `gui/keymap`).
fn keypad(code: u8) -> Option<Key> {
    const DIGITS: &[u8; 13] = b"789-456+1230.";
    let index = usize::from(code - 0x47);
    if NUM_LOCK.load(Ordering::Relaxed) {
        let c = match DIGITS[index] {
            b'.' if MAP.load(Ordering::Relaxed) == 0 => ',',
            d => char::from(d),
        };
        return Some(Key::Char(c));
    }
    match code {
        0x47 => Some(Key::Home),
        0x48 => Some(Key::Up),
        0x49 => Some(Key::PageUp),
        0x4B => Some(Key::Left),
        0x4D => Some(Key::Right),
        0x50 => Some(Key::Down),
        0x4F => Some(Key::End),
        0x51 => Some(Key::PageDown),
        0x52 => Some(Key::Insert),
        0x53 => Some(Key::Delete),
        _ => None,
    }
}

/// Self-tests: put Num Lock in a known state.
#[cfg(feature = "selftest")]
pub fn set_num_lock(on: bool) {
    NUM_LOCK.store(on, Ordering::Relaxed);
}

fn upper(c: char) -> char {
    match c {
        'å' => 'Å',
        'ä' => 'Ä',
        'ö' => 'Ö',
        c => c.to_ascii_uppercase(),
    }
}

fn lower(c: char) -> char {
    match c {
        'Å' => 'å',
        'Ä' => 'ä',
        'Ö' => 'ö',
        c => c.to_ascii_lowercase(),
    }
}

/// Plocka tecken nummer `code - first` ur en rad.
fn pick(row: &str, first: u8, code: u8) -> Option<char> {
    row.chars().nth(code.checked_sub(first)? as usize)
}

fn map_us(code: u8, shift: bool) -> Option<char> {
    let sel = |n: &'static str, s: &'static str| if shift { s } else { n };
    match code {
        0x02..=0x0D => pick(sel("1234567890-=", "!@#$%^&*()_+"), 0x02, code),
        0x10..=0x1B => pick(sel("qwertyuiop[]", "QWERTYUIOP{}"), 0x10, code),
        0x1E..=0x29 => pick(sel("asdfghjkl;'`", "ASDFGHJKL:\"~"), 0x1E, code),
        0x2B..=0x35 => pick(sel("\\zxcvbnm,./", "|ZXCVBNM<>?"), 0x2B, code),
        0x56 => Some(if shift { '|' } else { '\\' }),
        _ => None,
    }
}

fn map_se(code: u8, shift: bool, altgr: bool) -> Option<char> {
    if altgr {
        return match code {
            0x03 => Some('@'),
            0x04 => Some('£'),
            0x05 => Some('$'),
            0x08 => Some('{'),
            0x09 => Some('['),
            0x0A => Some(']'),
            0x0B => Some('}'),
            0x0C => Some('\\'),
            0x1B => Some('~'),
            0x56 => Some('|'),
            _ => None,
        };
    }
    let sel = |n: &'static str, s: &'static str| if shift { s } else { n };
    match code {
        0x02..=0x0D => pick(sel("1234567890+´", "!\"#¤%&/()=?`"), 0x02, code),
        0x10..=0x1B => pick(sel("qwertyuiopå¨", "QWERTYUIOPÅ^"), 0x10, code),
        0x1E..=0x29 => pick(sel("asdfghjklöä§", "ASDFGHJKLÖÄ½"), 0x1E, code),
        0x2B..=0x35 => pick(sel("'zxcvbnm,.-", "*ZXCVBNM;:_"), 0x2B, code),
        0x56 => Some(if shift { '>' } else { '<' }),
        _ => None,
    }
}
