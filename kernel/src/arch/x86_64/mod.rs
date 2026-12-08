//! x86_64 (PC, QEMU q35/i440fx).

mod cmos;
pub mod idt;
mod keyboard;
mod port;
mod serial;

use super::{DateTime, Key, Keymap};
use core::sync::atomic::{AtomicU8, Ordering};

pub const NAME: &str = "x86_64";

pub fn init() {
    unsafe { core::arch::asm!("cli") }; // inga hårdvaruavbrott än – vi pollar
    serial::init();
    idt::init();
}

pub fn serial_write(byte: u8) {
    serial::write(byte);
}

// Liten tillståndsmaskin för escape-sekvenser och UTF-8 från seriell terminal.
static SER_STATE: AtomicU8 = AtomicU8::new(0);
static SER_UTF8: AtomicU8 = AtomicU8::new(0);

fn poll_serial() -> Option<Key> {
    let b = serial::read()?;
    match SER_STATE.load(Ordering::Relaxed) {
        1 => {
            SER_STATE.store(if b == b'[' { 2 } else { 0 }, Ordering::Relaxed);
            return None;
        }
        2 => {
            SER_STATE.store(0, Ordering::Relaxed);
            return match b {
                b'A' => Some(Key::Up),
                b'B' => Some(Key::Down),
                b'C' => Some(Key::Right),
                b'D' => Some(Key::Left),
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
        0x0C => Some(Key::CtrlL),
        0x20..=0x7E => Some(Key::Char(b as char)),
        _ => None,
    }
}

pub fn poll_input() -> Option<Key> {
    keyboard::poll().or_else(poll_serial)
}

pub fn cpu_relax() {
    core::hint::spin_loop();
}

pub fn halt() -> ! {
    loop {
        unsafe { core::arch::asm!("cli; hlt") };
    }
}

pub fn reboot() -> ! {
    unsafe {
        // Be tangentbordskretsen pulsa reset-linjen.
        for _ in 0..100_000 {
            if port::inb(0x64) & 0x02 == 0 {
                break;
            }
        }
        port::outb(0x64, 0xFE);
        // Fungerade inte det: tom IDT + undantag = trippelfel = omstart.
        let null = [0u8; 10];
        core::arch::asm!("lidt [{}]; int3", in(reg) &null);
    }
    halt()
}

pub fn poweroff() -> ! {
    unsafe {
        port::outw(0x604, 0x2000); // QEMU (q35 / nyare i440fx)
        port::outw(0xB004, 0x2000); // äldre QEMU/Bochs
        port::outw(0x4004, 0x3400); // VirtualBox
    }
    halt()
}

pub fn rtc() -> Option<DateTime> {
    cmos::read()
}

fn cpuid(leaf: u32) -> [u32; 4] {
    let r = core::arch::x86_64::__cpuid(leaf);
    [r.eax, r.ebx, r.ecx, r.edx]
}

pub fn cpu_model(buf: &mut [u8; 48]) -> &str {
    if cpuid(0x8000_0000)[0] >= 0x8000_0004 {
        for (i, leaf) in (0x8000_0002..=0x8000_0004u32).enumerate() {
            for (j, reg) in cpuid(leaf).iter().enumerate() {
                buf[i * 16 + j * 4..i * 16 + j * 4 + 4].copy_from_slice(&reg.to_le_bytes());
            }
        }
    } else {
        let r = cpuid(0);
        for (j, reg) in [r[1], r[3], r[2]].iter().enumerate() {
            buf[j * 4..j * 4 + 4].copy_from_slice(&reg.to_le_bytes());
        }
    }
    let end = buf.iter().position(|&b| b == 0).unwrap_or(48);
    core::str::from_utf8(&buf[..end]).unwrap_or("?").trim()
}

pub fn set_keymap(map: Keymap) {
    keyboard::set_keymap(map);
}

pub fn keymap() -> Keymap {
    keyboard::keymap()
}

pub fn trigger_exception() {
    unsafe { core::arch::asm!("ud2") };
}
