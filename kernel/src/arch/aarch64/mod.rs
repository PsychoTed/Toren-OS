//! aarch64 (ARM64) – stomme.
//!
//! Kompilerar redan idag så att arkitekturlagret hålls ärligt, men gör ännu
//! inget riktigt. Nästa steg: PL011-UART (QEMU `virt` / Raspberry Pi 5),
//! undantagsvektorer (VBAR_EL1) och PSCI för omstart/avstängning.

use super::{DateTime, Key, Keymap};

pub const NAME: &str = "aarch64";

pub fn init() {}

pub fn serial_write(_byte: u8) {}

pub fn poll_input() -> Option<Key> {
    None
}

pub fn cpu_relax() {
    core::hint::spin_loop();
}

pub fn halt() -> ! {
    loop {
        unsafe { core::arch::asm!("wfi") };
    }
}

pub fn reboot() -> ! {
    halt()
}

pub fn poweroff() -> ! {
    halt()
}

pub fn rtc() -> Option<DateTime> {
    None
}

pub fn cpu_model(buf: &mut [u8; 48]) -> &str {
    let s = b"ARM64 (okand modell)";
    buf[..s.len()].copy_from_slice(s);
    core::str::from_utf8(&buf[..s.len()]).unwrap_or("?")
}

pub fn set_keymap(_map: Keymap) {}

pub fn keymap() -> Keymap {
    Keymap::Us
}

pub fn trigger_exception() {
    unsafe { core::arch::asm!("udf #0") };
}
