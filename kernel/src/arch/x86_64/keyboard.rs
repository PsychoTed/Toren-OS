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
        crate::arch::RawInput::Mouse(b) => {
            queue(b, true);
            // The tests send three bytes for each packet. The wheel of a mouse that has one stands still.
            static SENT: AtomicU32 = AtomicU32::new(0);
            if SENT.fetch_add(1, Ordering::Relaxed) % 3 == 2 && crate::input::packet_has_wheel() {
                queue(0, true);
            }
        }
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

/// The next byte that answers a mouse command. `wanted` tells an answer from a key pressed just now, which comes
/// from the same port: that one goes to the keyboard's queue.
fn mouse_answer(wanted: impl Fn(u8) -> bool) -> Option<u8> {
    for _ in 0..8 {
        if !wait_read() { return None; }
        // SAFETY: the i8042 ports; the status said that there is a byte.
        let (status, byte) = unsafe { (inb(0x64), inb(0x60)) };
        if status & 0x20 != 0 || wanted(byte) { return Some(byte); }
        queue(byte, false);
    }
    None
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
    }
    mouse_answer(|byte| byte == 0xFA) == Some(0xFA)
}

/// The number the mouse calls itself: 3 with a wheel, 0 without.
fn mouse_number() -> Option<u8> {
    if !mouse_command(0xF2) { return None; }
    mouse_answer(|byte| matches!(byte, 0 | 3))
}

/// What the mouse answers to `0xE9` (its state, three bytes) after `cmds`.
fn mouse_state_after(cmds: &[u8]) -> Option<[u8; 3]> {
    if !cmds.iter().all(|&cmd| mouse_command(cmd)) || !mouse_command(0xE9) { return None; }
    let mut state = [0; 3];
    for byte in &mut state {
        *byte = mouse_answer(|_| false)?;
    }
    Some(state)
}

/// A question to a touchpad, two bits at a time as resolutions (Synaptics' way, which ELAN understands too).
fn touchpad_query(query: u8) -> Option<[u8; 3]> {
    let [a, b, c, d] = [6, 4, 2, 0].map(|shift| query >> shift & 3);
    mouse_state_after(&[0xE6, 0xE8, a, 0xE8, b, 0xE8, c, 0xE8, d])
}

/// The register of an ELAN touchpad whose bit 0 makes it send the places of the fingers, in packets of six bytes,
/// instead of what a mouse sends. It keeps its registers when the computer restarts.
#[derive(Clone, Copy)]
enum Elan {
    /// Version 3 of the hardware: register 0x10.
    V3,
    /// Version 4: register 0x07.
    V4,
}

impl Elan {
    fn register(self) -> Option<u8> {
        let (register, at) = match self { Elan::V3 => (0x10, 0), Elan::V4 => (0x07, 1) };
        mouse_state_after(&[0xF8, 0, 0xF8, register]).map(|state| state[at])
    }

    /// Send what a mouse sends. `register` is what it holds now.
    fn act_as_mouse(self, register: u8) -> bool {
        let value = register & !1;
        let cmds: &[u8] = match self {
            Elan::V3 => &[0xF8, 0, 0xF8, 0x10, 0xF8, value, 0xE6],
            Elan::V4 => &[0xF8, 0, 0xF8, 0x07, 0xF8, 0, 0xF8, value, 0xE6],
        };
        cmds.iter().all(|&cmd| mouse_command(cmd))
    }
}

/// Ask which touchpad this is, and write the answers in the log. Touchpads act as an ordinary mouse until they are
/// asked in their maker's way. A mouse takes the questions as settings and answers with its state. The caller
/// resets the mouse after this.
fn find_touchpad() -> Option<Elan> {
    let synaptics = touchpad_query(0);
    let elan = mouse_state_after(&[0xE6, 0xE6, 0xE6]);
    let mut version = None;
    let maker = match (synaptics, elan) {
        (Some([_, 0x47, _]), _) => "Synaptics touchpad",
        (_, Some([0x3C, 0x03, 0xC8 | 0x00])) => {
            version = touchpad_query(1);
            "ELAN touchpad"
        }
        _ => "maker not known",
    };
    crate::println!("PS/2 mouse: {maker}, answers {synaptics:02x?} {elan:02x?} {version:02x?}");
    // Some mice answer as ELAN does, with a sample rate where a touchpad has its version.
    match version {
        // Newer touchpads have versions that look like the two lowest rates.
        Some([major, minor, 10 | 20]) if major & 0x0F >= 6 && minor & 0xAF == 0x0F => Some(Elan::V4),
        Some([_, minor, 10 | 20 | 40 | 60 | 80 | 100 | 200]) if minor != 0 => None,
        Some([major, ..]) if major & 0x0F == 5 => Some(Elan::V3),
        Some([major, ..]) if major & 0x0F >= 6 => Some(Elan::V4),
        _ => None,
    }
}

/// How long a mouse may take to test itself after a reset. Most need less than half a second.
const RESET_MS: u64 = 2000;

/// Start the mouse from the beginning: also what the firmware or another system had set in it is gone.
fn reset_mouse() -> bool {
    // What is left of an answer to a question it did not understand is not the answer to this.
    if drain_pending().is_err() || !mouse_command(0xFF) { return false; }
    let start = crate::time::uptime_ms();
    loop {
        // It says 0xAA when it is well, 0xFC if not, and then its number.
        match mouse_answer(|_| false) {
            Some(0xAA) => return mouse_answer(|_| false).is_some(),
            Some(0xFC) => return false,
            _ if crate::time::uptime_ms().saturating_sub(start) >= RESET_MS => return false,
            _ => {}
        }
    }
}

/// Make whatever is in the mouse's place act as a mouse: a touchpad may still send what another system asked it for.
fn start_as_mouse() {
    let touchpad = find_touchpad();
    let before = touchpad.and_then(Elan::register);
    let start = crate::time::uptime_ms();
    let reset = reset_mouse();
    let ms = crate::time::uptime_ms().saturating_sub(start);
    crate::println!("PS/2 mouse: reset {} in {ms} ms", if reset { "done" } else { "failed" });
    let Some(touchpad) = touchpad else { return };
    let after = touchpad.register();
    crate::println!("PS/2 mouse: ELAN mode {before:02x?} before the reset, {after:02x?} after");
    if let Some(register) = after.filter(|register| register & 1 != 0) {
        let done = touchpad.act_as_mouse(register);
        crate::println!("PS/2 mouse: ELAN told to act as a mouse, {done}, mode {:02x?}", touchpad.register());
    }
}

/// Ask for packets with a wheel: a mouse that has one takes these sample rates as the question, and then calls
/// itself number 3 instead of 0 (Microsoft's IntelliMouse; every mouse knows the commands). The packets are then
/// four bytes long.
fn ask_for_wheel() -> bool {
    [200, 100, 80].into_iter().all(|rate| mouse_command(0xF3) && mouse_command(rate))
        && mouse_number() == Some(3)
        // The rate it had after 0xF6.
        && mouse_command(0xF3)
        && mouse_command(100)
}

/// Turn on the PS/2 mouse: aux port, its interrupt (IRQ 12), defaults and
/// streaming. Without a mouse (no ACK) nothing changes for the keyboard.
fn enable_mouse(cfg: u8) {
    // SAFETY: the i8042 ports.
    unsafe {
        if !wait_write() { return; }
        outb(0x64, 0xA8);
        if !mouse_command(0xF6) { return; }
        start_as_mouse();
        // An answer that came late is not the next one's.
        if drain_pending().is_err() || !mouse_command(0xF6) { return; }
        let mut wheel = ask_for_wheel();
        if !wheel {
            // The mouse may have stopped in the middle of the question: from the start again. The defaults do
            // not take the wheel back from one that got as far as that, so ask what it is now.
            if drain_pending().is_err() || !mouse_command(0xF6) { return; }
            wheel = mouse_number() == Some(3);
        }
        crate::input::mouse_has_wheel(wheel);
        crate::println!("PS/2 mouse: packets of {} bytes", if wheel { 4 } else { 3 });
        if !(mouse_command(0xF4) && wait_write()) { return; }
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
