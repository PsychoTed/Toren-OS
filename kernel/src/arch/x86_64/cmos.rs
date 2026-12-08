//! Realtidsklockan (CMOS RTC).

use super::port::{inb, outb};
use crate::arch::DateTime;

fn reg(r: u8) -> u8 {
    unsafe {
        outb(0x70, r);
        inb(0x71)
    }
}

fn updating() -> bool {
    reg(0x0A) & 0x80 != 0
}

fn snapshot() -> [u8; 6] {
    while updating() {
        core::hint::spin_loop();
    }
    [reg(0x00), reg(0x02), reg(0x04), reg(0x07), reg(0x08), reg(0x09)]
}

pub fn read() -> Option<DateTime> {
    // Läs tills två avläsningar i rad är lika, så vi inte får en halvuppdaterad tid.
    let mut a = snapshot();
    loop {
        let b = snapshot();
        if a == b {
            break;
        }
        a = b;
    }
    let status_b = reg(0x0B);
    let bcd = status_b & 0x04 == 0;
    let conv = |v: u8| if bcd { (v & 0x0F) + (v >> 4) * 10 } else { v };
    let [s, m, h, d, mo, y] = a;
    let pm = h & 0x80 != 0;
    let mut hour = conv(h & 0x7F);
    if status_b & 0x02 == 0 && pm {
        hour = (hour % 12) + 12; // 12-timmarsläge
    }
    Some(DateTime {
        year: 2000 + conv(y) as u16,
        month: conv(mo),
        day: conv(d),
        hour,
        minute: conv(m),
        second: conv(s),
    })
}
