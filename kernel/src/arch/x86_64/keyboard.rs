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
/// The keyboard understood the commands to start from its defaults.
#[cfg(feature = "selftest")]
static KEYBOARD_OBEYS: AtomicBool = AtomicBool::new(false);
#[cfg(feature = "selftest")]
static STARTED_RIGHT: AtomicBool = AtomicBool::new(false);
/// What `started_right` saw: the settings, and the answer about the codes; `u32::MAX` without one.
#[cfg(feature = "selftest")]
static SEEN: [AtomicU32; 2] = [const { AtomicU32::new(u32::MAX) }; 2];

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

/// Turn on the PS/2 mouse: aux port, defaults and streaming. The caller turns on its interrupt (IRQ 12).
/// False without a mouse (no ACK).
fn enable_mouse() -> bool {
    if !controller(0xA8) || !mouse_command(0xF6) { return false; }
    start_as_mouse();
    // An answer that came late is not the next one's.
    if drain_pending().is_err() || !mouse_command(0xF6) { return false; }
    let mut wheel = ask_for_wheel();
    if !wheel {
        // The mouse may have stopped in the middle of the question: from the start again. The defaults do
        // not take the wheel back from one that got as far as that, so ask what it is now.
        if drain_pending().is_err() || !mouse_command(0xF6) { return false; }
        wheel = mouse_number() == Some(3);
    }
    crate::input::mouse_has_wheel(wheel);
    crate::println!("PS/2 mouse: packets of {} bytes", if wheel { 4 } else { 3 });
    mouse_command(0xF4)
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

/// The controller's settings (its command byte).
mod config {
    pub const KEY_IRQ: u8 = 0x01;
    pub const MOUSE_IRQ: u8 = 0x02;
    pub const KEY_OFF: u8 = 0x10;
    pub const MOUSE_OFF: u8 = 0x20;
    /// Translate the keyboard's codes (set 2) to the ones `arch::keymap` reads (set 1).
    pub const TRANSLATE: u8 = 0x40;

    /// What Toren wants while it sets up, whatever was there: the keyboard on, the mouse off, no interrupts.
    /// The other bits belong to the machine.
    pub const fn known(left: u8) -> u8 {
        left & !(KEY_IRQ | MOUSE_IRQ | KEY_OFF) | MOUSE_OFF | TRANSLATE
    }
}

/// A command to the controller itself.
fn controller(cmd: u8) -> bool {
    if !wait_write() { return false; }
    // SAFETY: the i8042 ports.
    unsafe { outb(0x64, cmd) };
    true
}

fn read_config() -> Result<u8, &'static str> {
    if !controller(0x20) { return Err("config read command timed out"); }
    if !wait_read() { return Err("config read response timed out"); }
    // SAFETY: the i8042 ports.
    Ok(unsafe { inb(0x60) })
}

fn write_config(cfg: u8) -> Result<(), &'static str> {
    if !controller(0x60) { return Err("config write command timed out"); }
    if !wait_write() { return Err("config write data timed out"); }
    // SAFETY: the i8042 ports.
    unsafe { outb(0x60, cfg) };
    Ok(())
}

/// Send `cmd` to the keyboard and wait for its answer: 0xFA (done) or 0xFE (not understood). `None` when it is
/// silent. A key pressed just now goes to the queue.
fn keyboard_command(cmd: u8) -> Option<u8> {
    if !wait_write() { return None; }
    // SAFETY: the i8042 ports.
    unsafe { outb(0x60, cmd) };
    for _ in 0..8 {
        if !wait_read() { return None; }
        // SAFETY: the i8042 ports; the status said that there is a byte.
        let (status, byte) = unsafe { (inb(0x64), inb(0x60)) };
        match byte {
            _ if status & 0x20 != 0 => {}
            0xFA | 0xFE => return Some(byte),
            _ => queue(byte, false),
        }
    }
    None
}

/// Start the keyboard from its defaults: another system may have chosen other codes or told it to be quiet.
/// Not the full reset (0xFF): Linux does not send it by default either, some laptops take it badly.
/// One that does not answer (none there, or the firmware's imitation of one) is used as it is.
fn start_keyboard() {
    let defaults = keyboard_command(0xF6);
    let on = defaults.and_then(|_| keyboard_command(0xF4));
    #[cfg(feature = "selftest")]
    KEYBOARD_OBEYS.store((defaults, on) == (Some(0xFA), Some(0xFA)), Ordering::Relaxed);
    if (defaults, on) != (Some(0xFA), Some(0xFA)) {
        crate::println!("PS/2 keyboard: defaults {defaults:02x?}, on {on:02x?}");
    }
}

/// Take over the controller, the keyboard and the mouse. Nothing they were left with counts.
pub fn enable_irq() -> Result<(), &'static str> {
    #[cfg(feature = "selftest")]
    leave_wrong();
    // Tells a machine without the controller from one that does not obey.
    drain_pending()?;
    // Both quiet, so that a key or a motion is not taken for the settings.
    if !controller(0xAD) || !controller(0xA7) { return Err("ports did not turn off"); }
    drain_pending()?;
    let left = read_config()?;
    let cfg = config::known(left);
    write_config(cfg)?;
    let now = read_config()?;
    if now & (config::KEY_OFF | config::TRANSLATE) != config::TRANSLATE {
        crate::println!("PS/2 controller: settings {now:02x}, asked for {cfg:02x}, were {left:02x}");
    }
    start_keyboard();
    let cfg = cfg | config::KEY_IRQ;
    write_config(cfg)?;
    if enable_mouse() {
        write_config((cfg | config::MOUSE_IRQ) & !config::MOUSE_OFF)?;
    } else {
        // It may have been turned on to be asked.
        write_config(cfg)?;
    }
    #[cfg(feature = "selftest")]
    STARTED_RIGHT.store(started_right(), Ordering::Relaxed);
    IRQ_MODE.store(true, Ordering::Relaxed);
    Ok(())
}

/// Self-test: what another system could leave. The keyboard sends other codes (set 3) and is told to be quiet, its
/// clock is off, nothing is translated.
#[cfg(feature = "selftest")]
fn leave_wrong() {
    if drain_pending().is_err() { return; }
    for cmd in [0xF0, 3, 0xF5] {
        keyboard_command(cmd);
    }
    let _ = write_config(config::KEY_OFF | config::MOUSE_IRQ);
}

/// Is nothing of `leave_wrong` left? Asked before the interrupts are on, for `test_start`: later the handler would
/// take the answers.
#[cfg(feature = "selftest")]
fn started_right() -> bool {
    let cfg = read_config();
    // Which codes the keyboard sends now: the answer 2 comes translated, as 0x41.
    let set = [0xF0, 0].into_iter().all(|cmd| keyboard_command(cmd) == Some(0xFA)) && wait_read();
    // SAFETY: the i8042 ports; the status said that there is a byte.
    let set = set.then(|| unsafe { inb(0x60) });
    crate::println!("ps2_start: settings {cfg:02x?}, codes {set:02x?}");
    for (seen, value) in SEEN.iter().zip([cfg.ok(), set]) {
        seen.store(value.map_or(u32::MAX, u32::from), Ordering::Relaxed);
    }
    cfg.is_ok_and(|cfg| {
        cfg & (config::KEY_IRQ | config::KEY_OFF | config::TRANSLATE) == config::KEY_IRQ | config::TRANSLATE
    // A computer without such a keyboard can only be asked for the settings. QEMU has one.
    }) && (set == Some(0x41) || !KEYBOARD_OBEYS.load(Ordering::Relaxed) && !super::cpu::is_virtual())
}

/// Self-test `ps2_start`: the keyboard starts from a known state, whatever it was left in. True without an i8042.
#[cfg(feature = "selftest")]
pub fn test_start() -> bool {
    let ok = DISABLED.load(Ordering::Relaxed) || STARTED_RIGHT.load(Ordering::Relaxed);
    if !ok {
        // The log of the hardware test does not reach back to the start of the computer.
        let [cfg, set] = SEEN.each_ref().map(|seen| seen.load(Ordering::Relaxed));
        let obeys = KEYBOARD_OBEYS.load(Ordering::Relaxed);
        crate::test::line(format_args!("ps2_start settings={cfg:#x} codes={set:#x} keyboard_obeys={obeys}"));
    }
    ok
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
