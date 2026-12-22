//! PS/2-tangentbord via i8042-styrkretsen, avläst med polling (inga avbrott än).
//! Scancodes become keys in `arch::keymap`.

use super::port::{inb, outb};
use super::ring::Ring;
use core::sync::atomic::{AtomicBool, AtomicU32, Ordering};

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
