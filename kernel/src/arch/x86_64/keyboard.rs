//! PS/2-tangentbord via i8042-styrkretsen, avläst med polling (inga avbrott än).
//! Scancode set 1, med svensk och amerikansk layout.

use super::port::{inb, outb};
use super::ring::Ring;
use crate::arch::{Key, Keymap};
use core::sync::atomic::{AtomicBool, AtomicU8, AtomicU32, Ordering};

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

/// Whether Num Lock is on (`keytest`).
pub fn num_lock() -> bool {
    NUM_LOCK.load(Ordering::Relaxed)
}

pub fn keymap() -> Keymap {
    if MAP.load(Ordering::Relaxed) == 0 { Keymap::Se } else { Keymap::Us }
}

static QUEUE: Ring = Ring::new();
/// Bytes from the PS/2 mouse (aux port), for `crate::input`.
static MOUSE_QUEUE: Ring = Ring::new();
/// Numbers the bytes of both queues in the order they came.
static ARRIVED: AtomicU32 = AtomicU32::new(0);
static DISABLED: AtomicBool = AtomicBool::new(false);
static IRQ_MODE: AtomicBool = AtomicBool::new(false);

/// From the keyboard and mouse interrupts (IRQ 1 and 12): put the byte in
/// the keyboard's or the mouse's queue, nothing more.
pub fn irq() {
    if DISABLED.load(Ordering::Relaxed) { return; }
    // SAFETY: the i8042 ports; reading 0x60 only after status says a byte
    // is there.
    unsafe {
        let status = inb(0x64);
        if status == u8::MAX || status & 1 == 0 {
            return;
        }
        let byte = inb(0x60);
        queue(byte, status & 0x20 != 0);
    }
}

/// Queue a byte with its place in the order of arrival. Two queues, so that a
/// flood of motion cannot push out a key.
fn queue(byte: u8, mouse: bool) {
    let mark = ARRIVED.fetch_add(1, Ordering::Relaxed);
    if mouse { MOUSE_QUEUE.push_at(byte, mark) } else { QUEUE.push_at(byte, mark) }
}

/// Is the next byte the mouse's? `None` when both queues are empty.
fn mouse_next() -> Option<bool> {
    let key = QUEUE.peek_mark();
    let mouse = MOUSE_QUEUE.peek_mark();
    // A key may have come between the two looks, before the mouse's byte.
    match (key.or_else(|| QUEUE.peek_mark()), mouse) {
        // The marks are 24 bits and wrap; the queues are far shorter.
        (Some(key), Some(mouse)) => Some(key.wrapping_sub(mouse) & 0xFF_FFFF < 0x80_0000),
        (None, None) => None,
        (key, _) => Some(key.is_none()),
    }
}

/// Self-tests: queue a byte as if it came from the device. The test thread
/// is then the only writer: no real input arrives in the test VMs.
#[cfg(feature = "selftest")]
pub fn inject(raw: crate::arch::RawInput) {
    match raw {
        crate::arch::RawInput::Key(b) => queue(b, false),
        crate::arch::RawInput::Mouse(b) => queue(b, true),
    }
}

/// One raw byte from the keyboard or the mouse, in the order they came: a key
/// must not overtake the click before it.
pub fn raw_input() -> Option<crate::arch::RawInput> {
    use crate::arch::RawInput;
    // The queues hold what the interrupt handler read and, in self-tests, what `inject`
    // put there. Those come out even without an i8042 (PS/2 disabled): machines without
    // one failed the `display` self-test when injected keys were never read (DOS-207).
    if let Some(mouse) = mouse_next() {
        return if mouse { MOUSE_QUEUE.pop().map(RawInput::Mouse) } else { QUEUE.pop().map(RawInput::Key) };
    }
    if DISABLED.load(Ordering::Relaxed) || IRQ_MODE.load(Ordering::Relaxed) { return None; }
    read_scancode().map(RawInput::Key)
}

/// Send `cmd` to the mouse (through the i8042) and wait for its ACK (0xFA).
/// Before interrupts are on for the mouse, so the ACK is read here.
fn mouse_command(cmd: u8) -> bool {
    // SAFETY: the i8042 ports.
    unsafe {
        if !wait_write() { return false; }
        outb(0x64, 0xD4);
        if !wait_write() { return false; }
        outb(0x60, cmd);
        wait_read() && inb(0x60) == 0xFA
    }
}

/// Turn on the PS/2 mouse: aux port, its interrupt (IRQ 12), defaults and
/// streaming. Without a mouse (no ACK) nothing changes for the keyboard.
fn enable_mouse(cfg: u8) {
    // SAFETY: the i8042 ports.
    unsafe {
        if !wait_write() { return; }
        outb(0x64, 0xA8);
        if !(mouse_command(0xF6) && mouse_command(0xF4) && wait_write()) { return; }
        outb(0x64, 0x60);
        if !wait_write() { return; }
        outb(0x60, (cfg | 0x02) & !0x20);
    }
}

fn wait_write() -> bool {
    for _ in 0..100_000 {
        let status = unsafe { inb(0x64) };
        if status == u8::MAX { return false; }
        if status & 2 == 0 { return true; }
    }
    false
}

fn wait_read() -> bool {
    for _ in 0..100_000 {
        let status = unsafe { inb(0x64) };
        if status == u8::MAX { return false; }
        if status & 1 != 0 { return true; }
    }
    false
}

pub fn disable() {
    DISABLED.store(true, Ordering::Relaxed);
}

fn drain_pending() -> Result<(), &'static str> {
    for _ in 0..256 {
        let status = unsafe { inb(0x64) };
        if status == u8::MAX { return Err("controller absent (status 0xff)"); }
        if status & 1 == 0 { return Ok(()); }
        unsafe { inb(0x60); }
    }
    Err("output buffer did not drain")
}

/// Enable keyboard interrupts on firmware that leaves IRQ1 disabled.
pub fn enable_irq() -> Result<(), &'static str> {
    drain_pending()?;
    unsafe {
        if !wait_write() { return Err("config read command timed out"); }
        outb(0x64, 0x20);
        if !wait_read() { return Err("config read response timed out"); }
        let cfg = inb(0x60) | 0x01;
        if !wait_write() { return Err("config write command timed out"); }
        outb(0x64, 0x60);
        if !wait_write() { return Err("config write data timed out"); }
        outb(0x60, cfg);
        enable_mouse(cfg);
    }
    IRQ_MODE.store(true, Ordering::Relaxed);
    Ok(())
}

/// Läser en scancode om en finns (och den kommer från tangentbordet, inte musen).
fn read_scancode() -> Option<u8> {
    unsafe {
        let status = inb(0x64);
        if status == u8::MAX || status & 1 == 0 {
            return None;
        }
        let code = inb(0x60);
        if status & 0x20 != 0 {
            return None; // data från musen
        }
        Some(code)
    }
}

/// A scancode (set 1) as a console key, keeping modifier state.
pub fn decode(code: u8) -> Option<Key> {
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
    decode_event(extended, code)
}

/// A complete set-1 key (`extended` = sent after `0xE0`, bit 7 of `code` =
/// release) as a console key. Leaves the PS/2 prefix state alone, so keys
/// from a USB keyboard cannot split a PS/2 `0xE0` sequence.
pub fn decode_event(extended: bool, code: u8) -> Option<Key> {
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
