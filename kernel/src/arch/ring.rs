//! Ringbuffert mellan avbrottshanterare (skriver) och resten av kärnan (läser).
//! En skrivare, en läsare, inga lås: avbrottshanteraren får aldrig vänta.

use core::sync::atomic::{AtomicU32, AtomicUsize, Ordering};

const SIZE: usize = 256;

pub struct Ring {
    buf: [AtomicU32; SIZE],
    head: AtomicUsize,
    tail: AtomicUsize,
}

impl Ring {
    pub const fn new() -> Self {
        Self { buf: [const { AtomicU32::new(0) }; SIZE], head: AtomicUsize::new(0), tail: AtomicUsize::new(0) }
    }

    pub fn push(&self, b: u8) {
        self.push_at(b, 0);
    }

    /// `push`, with a mark `peek_mark` gives back: when it came (24 bits).
    pub fn push_at(&self, b: u8, mark: u32) {
        let h = self.head.load(Ordering::Relaxed);
        if h.wrapping_sub(self.tail.load(Ordering::Acquire)) >= SIZE {
            return; // full: släng hellre än att blockera i ett avbrott
        }
        self.buf[h % SIZE].store(u32::from(b) | (mark << 8), Ordering::Relaxed);
        self.head.store(h.wrapping_add(1), Ordering::Release);
    }

    pub fn pop(&self) -> Option<u8> {
        let t = self.tail.load(Ordering::Relaxed);
        if t == self.head.load(Ordering::Acquire) {
            return None;
        }
        let b = self.buf[t % SIZE].load(Ordering::Relaxed) as u8;
        self.tail.store(t.wrapping_add(1), Ordering::Release);
        Some(b)
    }

    /// The mark of the byte `pop` gives next.
    pub fn peek_mark(&self) -> Option<u32> {
        let t = self.tail.load(Ordering::Relaxed);
        if t == self.head.load(Ordering::Acquire) {
            return None;
        }
        Some(self.buf[t % SIZE].load(Ordering::Relaxed) >> 8)
    }
}
