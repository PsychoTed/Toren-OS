//! 16550 UART på COM1 (0x3F8). Används för logg och som andra terminal.

use super::port::{inb, outb};
use super::ring::Ring;
use crate::arch::serial_line::{Line, Port};
use core::sync::atomic::{AtomicBool, Ordering};

static QUEUE: Ring = Ring::new();
static LINE: Line = Line::new();
static IRQ_MODE: AtomicBool = AtomicBool::new(false);

const COM1: u16 = 0x3F8;

pub fn init() {
    unsafe {
        outb(COM1 + 1, 0x00); // inga avbrott
        outb(COM1 + 3, 0x80); // DLAB på
        outb(COM1, 0x01); // 115200 baud
        outb(COM1 + 1, 0x00);
        outb(COM1 + 3, 0x03); // 8N1
        outb(COM1 + 2, 0xC7); // FIFO
        outb(COM1 + 4, 0x03); // DTR + RTS
    }
}

struct Com1;

impl Port for Com1 {
    const PATIENCE: u32 = 100_000;
    const KEEPS_LAST: bool = true;
    fn has_room(&self) -> bool {
        // SAFETY: the line status register; bit 5 says that the FIFO is empty.
        unsafe { inb(COM1 + 5) & 0x20 != 0 }
    }
    fn put(&self, byte: u8) {
        // SAFETY: the port's own data register.
        unsafe { outb(COM1, byte) }
    }
}

pub fn write(byte: u8) {
    LINE.write(&Com1, byte);
}

/// Avbrott när data tagits emot (IRQ4).
pub fn enable_irq() {
    unsafe {
        outb(COM1 + 1, 0x01); // avbrott: data mottagen
        outb(COM1 + 4, 0x0B); // DTR, RTS, OUT2 (OUT2 kopplar ut avbrottslinjen)
    }
    IRQ_MODE.store(true, Ordering::Relaxed);
}

pub fn irq() {
    while let Some(b) = read_hw() {
        QUEUE.push(b);
    }
}

pub fn read() -> Option<u8> {
    if IRQ_MODE.load(Ordering::Relaxed) { QUEUE.pop() } else { read_hw() }
}

fn read_hw() -> Option<u8> {
    // SAFETY: the port's own registers.
    unsafe {
        let status = inb(COM1 + 5);
        // Without a port every bit is set, for ever: `irq` would never get to the end (DOS-295).
        (status != u8::MAX && status & 1 != 0).then(|| inb(COM1))
    }
}
