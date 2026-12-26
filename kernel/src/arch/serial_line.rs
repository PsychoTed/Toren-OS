//! What the serial ports of both architectures do when they do not empty: QEMU's port when nobody reads its other end,
//! or a port that the firmware left switched off.
//!
//! The caller often holds the console's lock, with interrupts off. A full wait for each byte would keep the CPU there for
//! many seconds, and another CPU that asks this one to forget a mapping gives up after two (DOS-219). So the first
//! byte that finds no room waits, and those after it do not until there is room again. What they said is lost on this
//! port, which then says how much. The system log and the screen have it.

use core::fmt::Write;
use core::sync::atomic::{AtomicBool, AtomicU32, Ordering};

/// The registers of a port.
pub trait Port {
    /// How often to look before the port counts as stuck.
    const PATIENCE: u32;
    /// A byte that is written without room pushes out an old one, not itself. So the end of a panic gets out.
    const KEEPS_LAST: bool;
    fn has_room(&self) -> bool;
    fn put(&self, byte: u8);
}

pub struct Line {
    stuck: AtomicBool,
    lost: AtomicU32,
}

impl Line {
    pub const fn new() -> Self {
        Self { stuck: AtomicBool::new(false), lost: AtomicU32::new(0) }
    }

    pub fn write(&self, port: &impl Port, byte: u8) {
        if self.waits(port) {
            let lost = self.lost.swap(0, Ordering::Relaxed);
            if lost != 0 {
                let _ = write!(Note(self, port), "\r\n[{lost} bytes lost: nobody read the serial port]\r\n");
            }
        }
        self.send(port, byte);
    }

    fn send<P: Port>(&self, port: &P, byte: u8) {
        if self.waits(port) || P::KEEPS_LAST && crate::panic::in_progress() {
            port.put(byte);
        } else {
            self.lost.fetch_add(1, Ordering::Relaxed);
        }
    }

    /// `true`: there is room.
    fn waits<P: Port>(&self, port: &P) -> bool {
        // Nothing else runs after a panic, and its text matters more than time, if waiting helps it at all.
        let hurry = self.stuck.load(Ordering::Relaxed) && !(P::KEEPS_LAST && crate::panic::in_progress());
        let mut left = if hurry { 0 } else { P::PATIENCE };
        while !port.has_room() {
            if left == 0 {
                self.stuck.store(true, Ordering::Relaxed);
                return false;
            }
            left -= 1;
            if left % 64 == 0 {
                // A port that empties slowly is not stuck, and a long line on it takes long too.
                super::smp_poll();
            }
        }
        self.stuck.store(false, Ordering::Relaxed);
        true
    }
}

struct Note<'a, P: Port>(&'a Line, &'a P);

impl<P: Port> Write for Note<'_, P> {
    fn write_str(&mut self, text: &str) -> core::fmt::Result {
        text.bytes().for_each(|byte| self.0.send(self.1, byte));
        Ok(())
    }
}

/// A port with four places that nobody reads, then somebody does.
#[cfg(feature = "selftest")]
pub fn test() -> bool {
    use core::cell::{Cell, RefCell};
    struct Fake {
        room: Cell<usize>,
        looks: Cell<u32>,
        out: RefCell<alloc::vec::Vec<u8>>,
    }
    impl Port for Fake {
        const PATIENCE: u32 = 1000;
        const KEEPS_LAST: bool = true;
        fn has_room(&self) -> bool {
            self.looks.set(self.looks.get() + 1);
            self.room.get() > 0
        }
        fn put(&self, byte: u8) {
            self.room.set(self.room.get().saturating_sub(1));
            self.out.borrow_mut().push(byte);
        }
    }
    let port = Fake { room: Cell::new(4), looks: Cell::new(0), out: RefCell::new(alloc::vec::Vec::new()) };
    let line = Line::new();
    (0..104).for_each(|_| line.write(&port, b'a'));
    // One full wait, not a hundred.
    let quick = port.looks.get() < 2 * Fake::PATIENCE;
    let kept = *port.out.borrow() == b"aaaa";
    port.room.set(1000);
    line.write(&port, b'b');
    line.write(&port, b'c');
    let told = *port.out.borrow() == b"aaaa\r\n[100 bytes lost: nobody read the serial port]\r\nbc";
    if !(quick && kept && told) {
        crate::test::line(format_args!("serial_line looks={} kept={kept} told={told}", port.looks.get()));
    }
    quick && kept && told
}
