//! PS/2-tangentbord via i8042-styrkretsen, avläst med polling (inga avbrott än).
//! Scancode set 1, med svensk och amerikansk layout.

use super::port::{inb, outb};
use super::ring::Ring;
use crate::arch::{Key, Keymap};
use core::sync::atomic::{AtomicBool, AtomicU8, Ordering};

static SHIFT: AtomicBool = AtomicBool::new(false);
static CTRL: AtomicBool = AtomicBool::new(false);
static ALTGR: AtomicBool = AtomicBool::new(false);
static CAPS: AtomicBool = AtomicBool::new(false);
static EXTENDED: AtomicBool = AtomicBool::new(false);
static MAP: AtomicU8 = AtomicU8::new(1); // 0 = se, 1 = us (standard tills bootraden säger annat)

pub fn set_keymap(map: Keymap) {
    MAP.store(if map == Keymap::Se { 0 } else { 1 }, Ordering::Relaxed);
}

pub fn keymap() -> Keymap {
    if MAP.load(Ordering::Relaxed) == 0 { Keymap::Se } else { Keymap::Us }
}

static QUEUE: Ring = Ring::new();
static IRQ_MODE: AtomicBool = AtomicBool::new(false);

/// Anropas från tangentbordsavbrottet: lägg scancoden i kön, inget mer.
pub fn irq() {
    if let Some(code) = read_scancode() {
        QUEUE.push(code);
    }
}

fn wait_write() {
    for _ in 0..100_000 {
        if unsafe { inb(0x64) } & 2 == 0 {
            return;
        }
    }
}

fn wait_read() -> bool {
    for _ in 0..100_000 {
        if unsafe { inb(0x64) } & 1 != 0 {
            return true;
        }
    }
    false
}

/// Se till att tangentbordskretsen skickar avbrott (IRQ1). Vissa
/// UEFI-firmware stänger av det.
pub fn enable_irq() {
    unsafe {
        while inb(0x64) & 1 != 0 {
            inb(0x60);
        }
        wait_write();
        outb(0x64, 0x20); // läs konfigurationsbyte
        if !wait_read() {
            return;
        }
        let cfg = inb(0x60) | 0x01;
        wait_write();
        outb(0x64, 0x60); // skriv konfigurationsbyte
        wait_write();
        outb(0x60, cfg);
    }
    IRQ_MODE.store(true, Ordering::Relaxed);
}

/// Läser en scancode om en finns (och den kommer från tangentbordet, inte musen).
fn read_scancode() -> Option<u8> {
    unsafe {
        let status = inb(0x64);
        if status & 1 == 0 {
            return None;
        }
        let code = inb(0x60);
        if status & 0x20 != 0 {
            return None; // data från musen
        }
        Some(code)
    }
}

pub fn poll() -> Option<Key> {
    loop {
        let code = if IRQ_MODE.load(Ordering::Relaxed) { QUEUE.pop()? } else { read_scancode()? };
        if let Some(k) = decode(code) {
            return Some(k);
        }
    }
}

fn decode(code: u8) -> Option<Key> {
    if code == 0xE0 {
        EXTENDED.store(true, Ordering::Relaxed);
        return None;
    }
    let extended = EXTENDED.swap(false, Ordering::Relaxed);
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
            _ => None,
        };
    }
    match code {
        0x3A => {
            CAPS.fetch_xor(true, Ordering::Relaxed);
            return None;
        }
        0x1C => return Some(Key::Enter),
        0x0E => return Some(Key::Backspace),
        0x0F => return Some(Key::Tab),
        0x39 => return Some(Key::Char(' ')),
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
            'l' => Some(Key::CtrlL),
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
