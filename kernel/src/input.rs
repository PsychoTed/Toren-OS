//! Keyboard and mouse events for the program that owns the screen (0.5;
//! ADR-0019: the compositor gets input from the kernel and routes it to
//! windows itself).
//!
//! The interrupt handlers only queue raw bytes (`arch::raw_input`) and wake
//! the shell's input loop (`wake_pump`), which sleeps in `wait`. It drains
//! them (`poll_console`): while nobody owns the
//! screen the console decodes them as keys; while a program does
//! (`display`), keyboard and mouse bytes become events in the one input
//! queue, which that program reads through its `input` capability
//! (`input_read`, syscall 24) and can be woken for (`input_bind`, 25). The
//! serial console always stays with the shell. Events are raw: scancodes,
//! not characters (keyboard layouts are the compositor's business).
//!
//! Keys from drivers in user space (`push_keys`) go straight to the owner's
//! queue, without the input loop.

#![deny(clippy::arithmetic_side_effects)] // DOS-229

use crate::cap::rights;
use crate::ipc::Notification;
use crate::mm::tryarc::TryArc;
use crate::ring::RingIndex;
use crate::sync::Mutex;
use core::sync::atomic::{AtomicBool, AtomicU64, Ordering};

/// Event kinds (stable, `docs/ABI.md`).
pub const KIND_KEY: u8 = 1;
pub const KIND_MOVE: u8 = 2;
pub const KIND_BUTTON: u8 = 3;
/// Events were lost (the queue was full): `value` = how many.
pub const KIND_OVERFLOW: u8 = 4;

/// Key codes: the set-1 scancode (`0x01..=0x7F`), plus `EXTENDED` for keys
/// sent with the `0xE0` prefix (arrows, right Ctrl/Alt, ...).
pub const EXTENDED: u16 = 0x100;
/// Move codes and button codes.
pub const AXIS_X: u16 = 0;
pub const AXIS_Y: u16 = 1;
/// Scroll wheel: positive = away from the user (up), as in HID.
pub const AXIS_WHEEL: u16 = 2;
pub const BUTTON_LEFT: u16 = 0;
pub const BUTTON_RIGHT: u16 = 1;
pub const BUTTON_MIDDLE: u16 = 2;

/// One event as `input_read` writes it: 16 bytes.
pub const EVENT_SIZE: usize = 16;
/// Events the queue holds.
pub const QUEUE_EVENTS: usize = 256;

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub struct Event {
    pub kind: u8,
    pub code: u16,
    /// Key/button: 1 pressed, 0 released. Move: the change in pixels-ish
    /// mouse units (x right, y down). Overflow: events lost.
    pub value: i32,
    /// Milliseconds since boot.
    pub time_ms: u64,
}

impl Event {
    /// kind u8, 0 u8, code u16, value i32, time_ms u64 (little-endian).
    pub fn encode(&self) -> [u8; EVENT_SIZE] {
        let mut b = [0u8; EVENT_SIZE];
        b[0] = self.kind;
        b[2..4].copy_from_slice(&self.code.to_le_bytes());
        b[4..8].copy_from_slice(&self.value.to_le_bytes());
        b[8..16].copy_from_slice(&self.time_ms.to_le_bytes());
        b
    }
}

const NO_EVENT: Event = Event { kind: 0, code: 0, value: 0, time_ms: 0 };

struct Inner {
    events: [Event; QUEUE_EVENTS],
    active: bool,
    ring: RingIndex<QUEUE_EVENTS>,
    /// Events dropped since the last read (reported as `KIND_OVERFLOW`).
    lost: u64,
    /// Raised when events arrive (`input_bind`); counted as a sender.
    notify: Option<(TryArc<Notification>, u64)>,
    /// Decoder state: `0xE0` seen; mouse packet so far; buttons down.
    extended: bool,
    packet: [u8; 4],
    have: usize,
    /// When the last byte of a packet was decoded.
    packet_ms: u64,
    /// Packets in a row whose fourth byte was the first of the next one.
    short: u8,
    buttons: u8,
}

/// So many short packets in a row, and the mouse sends three bytes whatever it called itself. A lost
/// byte makes one.
const SHORT_PACKETS: u8 = 8;
/// A packet that stands still for longer than this has lost a byte.
const PACKET_GAP_MS: u64 = 500;

pub struct InputQueue {
    /// For `cap list`.
    pub id: u64,
    inner: Mutex<Inner>,
}

static NEXT_ID: AtomicU64 = AtomicU64::new(1);
/// The PS/2 mouse sends a fourth byte with the wheel in each packet.
static PS2_WHEEL: AtomicBool = AtomicBool::new(false);

/// What the PS/2 mouse answered when it was turned on, before its first packet.
pub fn mouse_has_wheel(wheel: bool) {
    PS2_WHEEL.store(wheel, Ordering::Relaxed);
}

pub fn packet_has_wheel() -> bool {
    PS2_WHEEL.load(Ordering::Relaxed)
}

impl InputQueue {
    /// A new, empty queue, built in place (4 KiB of events).
    pub fn create() -> Option<TryArc<InputQueue>> {
        // SAFETY: both fields are written.
        unsafe {
            TryArc::new_init(|p: *mut InputQueue| {
                core::ptr::addr_of_mut!((*p).id).write(NEXT_ID.fetch_add(1, Ordering::Relaxed));
                core::ptr::addr_of_mut!((*p).inner).write(Mutex::new(Inner {
                    events: [NO_EVENT; QUEUE_EVENTS],
                    active: true,
                    ring: RingIndex::new(),
                    lost: 0,
                    notify: None,
                    extended: false,
                    packet: [0; 4],
                    have: 0,
                    packet_ms: 0,
                    short: 0,
                    buttons: 0,
                }));
            })
        }
    }

    /// Take up to `out.len()` events, oldest first. A loss is reported first,
    /// as one `KIND_OVERFLOW` event.
    pub fn read(&self, out: &mut [Event]) -> usize {
        let mut q = self.inner.lock();
        let mut n = 0;
        if q.lost > 0 && !out.is_empty() {
            out[0] = Event { kind: KIND_OVERFLOW, code: 0, value: q.lost.min(i32::MAX as u64) as i32, time_ms: crate::time::uptime_ms() };
            q.lost = 0;
            n = 1;
        }
        // An event leaves the queue only when there is a place for it.
        while let Some(slot) = out.get_mut(n) {
            let Some(at) = q.ring.pop() else { break };
            *slot = q.events[at];
            n = n.saturating_add(1);
        }
        n
    }

    /// Raise `bits` in `notify` whenever events arrive (replacing an earlier
    /// binding; `None` removes it). Raised at once if events are waiting.
    pub fn bind(&self, notify: Option<(TryArc<Notification>, u64)>) {
        if let Some((n, _)) = &notify {
            n.holder_added(rights::SEND);
        }
        let (old, pending) = {
            let mut q = self.inner.lock();
            let pending = !q.ring.is_empty() || q.lost > 0;
            (core::mem::replace(&mut q.notify, notify.clone()), pending)
        };
        if let Some((n, _)) = old {
            n.holder_gone(rights::SEND);
        }
        if let (Some((n, bits)), true) = (notify, pending) {
            n.raise(bits);
        }
    }

    /// Set whether device bytes are accepted, clearing the queue, binding
    /// and decoder state atomically at the ownership boundary.
    pub fn reset(&self, active: bool) {
        let old = {
            let mut q = self.inner.lock();
            q.active = active;
            q.ring = RingIndex::new();
            q.lost = 0;
            q.extended = false;
            q.have = 0;
            q.short = 0;
            q.buttons = 0;
            q.notify.take()
        };
        if let Some((n, _)) = old {
            n.holder_gone(rights::SEND);
        }
    }

    /// Events waiting (self-tests).
    #[cfg_attr(not(feature = "selftest"), allow(dead_code))]
    pub fn pending(&self) -> usize {
        self.inner.lock().ring.len()
    }

    /// A keyboard scancode byte.
    pub fn feed_key(&self, code: u8) {
        let raise = {
            let mut q = self.inner.lock();
            if !q.active {
                return;
            }
            if code == 0xE0 {
                q.extended = true;
                return;
            }
            let ext = core::mem::take(&mut q.extended);
            let key = u16::from(code & 0x7F) | if ext { EXTENDED } else { 0 };
            q.push(Event { kind: KIND_KEY, code: key, value: i32::from(code & 0x80 == 0), time_ms: crate::time::uptime_ms() })
        };
        if let Some((n, bits)) = raise {
            n.raise(bits);
        }
    }

    /// A complete key from a keyboard driver in user space (`push_keys`):
    /// no `0xE0` prefix state, so it cannot split a PS/2 sequence.
    fn feed_key_entry(&self, entry: u16) {
        let raise = {
            let mut q = self.inner.lock();
            if !q.active {
                return;
            }
            let key = (entry & 0x7F) | (entry & EXTENDED);
            q.push(Event { kind: KIND_KEY, code: key, value: i32::from(entry & KEY_RELEASE == 0), time_ms: crate::time::uptime_ms() })
        };
        if let Some((n, bits)) = raise {
            n.raise(bits);
        }
    }

    /// Pointer input from a mouse driver in user space (`pointer_push`):
    /// motion (x right, y down), wheel, then the buttons in `changed`
    /// (bits 0-2: left, right, middle) with their new state in `down`.
    pub fn feed_pointer(&self, dx: i32, dy: i32, wheel: i32, changed: u8, down: u8) {
        let raise = {
            let mut q = self.inner.lock();
            if !q.active {
                return;
            }
            let now = crate::time::uptime_ms();
            let mut raise = None;
            for (code, value) in [(AXIS_X, dx), (AXIS_Y, dy), (AXIS_WHEEL, wheel)] {
                if value != 0 {
                    raise = q.push(Event { kind: KIND_MOVE, code, value, time_ms: now }).or(raise);
                }
            }
            for (bit, code) in [(1u8, BUTTON_LEFT), (2, BUTTON_RIGHT), (4, BUTTON_MIDDLE)] {
                if changed & bit != 0 {
                    raise = q.push(Event { kind: KIND_BUTTON, code, value: i32::from(down & bit != 0), time_ms: now }).or(raise);
                }
            }
            raise
        };
        if let Some((n, bits)) = raise {
            n.raise(bits);
        }
    }

    /// Self-tests: a byte of a PS/2 mouse packet of three: buttons and signs, dx, dy.
    #[cfg(feature = "selftest")]
    pub fn feed_mouse(&self, byte: u8) {
        self.feed_packet(byte, false);
    }

    /// A byte from the PS/2 mouse.
    fn feed_ps2_mouse(&self, byte: u8) {
        if self.feed_packet(byte, packet_has_wheel()) {
            mouse_has_wheel(false);
            crate::println!("PS/2 mouse: sends packets of 3 bytes, not 4: no wheel");
        }
    }

    /// A byte of a PS/2 mouse packet, which has a fourth for the wheel if the mouse has one.
    /// True when the mouse is found to send three although `wheel` says four.
    fn feed_packet(&self, byte: u8, wheel: bool) -> bool {
        let raise = {
            let mut q = self.inner.lock();
            if !q.active {
                return false;
            }
            let now = crate::time::uptime_ms();
            if now.saturating_sub(core::mem::replace(&mut q.packet_ms, now)) > PACKET_GAP_MS {
                q.have = 0;
            }
            // The first byte always has bit 3 set: resynchronise on it.
            if q.have == 0 && byte & 0x08 == 0 {
                return false;
            }
            // The wheel moves -8 to 7 steps in a packet. A first byte has bit 3 set and is not one of those
            // (but for a mouse that overflows both ways): a byte was lost, or there is no fourth. What came
            // before cannot be trusted, and the next packet begins here.
            if q.have == 3 && byte & 0x08 != 0 && !(-8..8).contains(&(byte as i8)) {
                q.packet[0] = byte;
                q.have = 1;
                q.short = q.short.saturating_add(1);
                if q.short < SHORT_PACKETS {
                    return false;
                }
                q.short = 0;
                return true;
            }
            let k = q.have;
            q.packet[k] = byte;
            q.have = match k {
                0 => 1,
                1 => 2,
                2 if wheel => 3,
                _ => 0,
            };
            if q.have != 0 {
                return false;
            }
            q.short = 0;
            let [b0, bx, by, bz] = q.packet;
            let mut raise = None;
            // Overflowed packets carry no usable movement.
            if b0 & 0xC0 == 0 {
                // 9-bit two's complement, the sign bits in the first byte.
                let dx = i32::from(bx) | if b0 & 0x10 != 0 { !0xFF } else { 0 };
                let dy = i32::from(by) | if b0 & 0x20 != 0 { !0xFF } else { 0 };
                if dx != 0 {
                    raise = q.push(Event { kind: KIND_MOVE, code: AXIS_X, value: dx, time_ms: now }).or(raise);
                }
                if dy != 0 {
                    // PS/2 counts up as positive; screens count down.
                    raise = q.push(Event { kind: KIND_MOVE, code: AXIS_Y, value: dy.wrapping_neg(), time_ms: now }).or(raise);
                }
            }
            // PS/2 counts towards the user as positive.
            if wheel && bz != 0 {
                let value = i32::from(bz as i8).wrapping_neg();
                raise = q.push(Event { kind: KIND_MOVE, code: AXIS_WHEEL, value, time_ms: now }).or(raise);
            }
            let changed = (b0 ^ q.buttons) & 0x07;
            for (bit, code) in [(1u8, BUTTON_LEFT), (2, BUTTON_RIGHT), (4, BUTTON_MIDDLE)] {
                if changed & bit != 0 {
                    raise = q.push(Event { kind: KIND_BUTTON, code, value: i32::from(b0 & bit != 0), time_ms: now }).or(raise);
                }
            }
            q.buttons = b0 & 0x07;
            raise
        };
        if let Some((n, bits)) = raise {
            n.raise(bits);
        }
        false
    }
}

impl Inner {
    /// Queue `e` (or count it lost); the notification to raise, if any.
    fn push(&mut self, e: Event) -> Option<(TryArc<Notification>, u64)> {
        if e.kind == KIND_MOVE {
            // A mouse reports X, Y and the wheel separately. Search the trailing
            // three axes, stopping at a key or button to preserve its ordering.
            for offset in 0..3 {
                let Some(at) = self.ring.nth_back(offset) else { break };
                let previous = &mut self.events[at];
                if previous.kind != KIND_MOVE {
                    break;
                }
                if previous.code == e.code {
                    if let Some(value) = previous.value.checked_add(e.value) {
                        previous.value = value;
                        previous.time_ms = e.time_ms;
                        return self.notify.clone();
                    }
                    break;
                }
            }
        }
        match self.ring.push() {
            Some(at) => self.events[at] = e,
            None => self.lost = self.lost.saturating_add(1),
        }
        self.notify.clone()
    }
}

/// Bit 7 of a pushed key entry: the key was released (as in set 1).
pub const KEY_RELEASE: u16 = 0x80;
/// Key entries one `input_push` call may carry.
pub const PUSH_MAX: usize = 32;
const PUSHED_KEYS: usize = 256;

/// The right to add keys to the console and the screen owner's input, as a
/// keyboard does (`input_push`, syscall 32), and pointer motion and buttons,
/// as a mouse does (`pointer_push`, 33). The kernel gives it only to the
/// input drivers it starts itself (the USB host driver at boot); it carries
/// no right to read input.
pub struct InputSource {
    /// For `cap list`.
    pub id: u64,
}

static NEXT_SOURCE_ID: AtomicU64 = AtomicU64::new(1);

impl InputSource {
    pub fn create() -> Option<TryArc<InputSource>> {
        TryArc::new(InputSource { id: NEXT_SOURCE_ID.fetch_add(1, Ordering::Relaxed) }).ok()
    }
}

/// Keys from user-space keyboard drivers, as whole entries: bits 0-6 the
/// set-1 code, bit 7 `KEY_RELEASE`, bit 8 `EXTENDED` (the `0xE0` prefix).
struct Pushed {
    keys: [u16; PUSHED_KEYS],
    ring: RingIndex<PUSHED_KEYS>,
    /// What the screen's owner believes is held down: keys by code (the extended ones from 128
    /// on) and mouse buttons ([`release_pushed`]).
    down: [u128; 2],
    buttons: u8,
}

static PUSHED: Mutex<Pushed> = Mutex::new(Pushed { keys: [0; PUSHED_KEYS], ring: RingIndex::new(), down: [0; 2], buttons: 0 });

/// The input drivers are gone, and what was held down then would stay so for the screen's owner:
/// nobody is left to report its release. The click that starts a save of the log is one.
pub fn release_pushed() {
    let (down, buttons) = {
        let mut p = PUSHED.lock();
        (core::mem::take(&mut p.down), p.buttons)
    };
    for (keys, extended) in down.into_iter().zip([0, EXTENDED]) {
        for code in (1..128u16).filter(|&code| keys >> code & 1 != 0) {
            push_keys(&[code | extended | KEY_RELEASE]);
        }
    }
    if buttons != 0 {
        push_pointer(0, 0, 0, buttons, 0);
    }
}

/// Whether `entry` is a key entry `push_keys` accepts.
pub fn valid_key_entry(entry: u16) -> bool {
    entry & !(EXTENDED | KEY_RELEASE | 0x7F) == 0 && entry & 0x7F != 0
}

/// Take whole key entries from a keyboard driver, all or none (`false`:
/// no room, nothing queued). They go to the program that owns the screen
/// at once; without one the shell's input loop is woken for them (DOS-243).
pub fn push_keys(keys: &[u16]) -> bool {
    {
        let mut p = PUSHED.lock();
        if p.ring.room() < keys.len() {
            return false;
        }
        for &key in keys {
            let Some(at) = p.ring.push() else { return false };
            p.keys[at] = key;
            let bit = 1 << (key & 0x7F);
            let down = &mut p.down[usize::from(key & EXTENDED != 0)];
            *down = if key & KEY_RELEASE == 0 { *down | bit } else { *down & !bit };
        }
    }
    // Through the queue also with an owner: older keys come first.
    let routed = {
        let _routing = ROUTING.lock();
        crate::display::input_owner().map(|q| {
            feed_waiting_ps2(q);
            while let Some(entry) = pop_pushed() {
                q.feed_key_entry(entry);
            }
        })
    };
    if routed.is_none() {
        wake_pump();
    }
    true
}

/// A pointer event from a driver (`feed_pointer`), to the program that owns
/// the screen. Dropped when nobody does.
pub fn push_pointer(dx: i32, dy: i32, wheel: i32, changed: u8, down: u8) {
    let _routing = ROUTING.lock();
    if let Some(q) = crate::display::input_owner() {
        feed_waiting_ps2(q);
        {
            let mut p = PUSHED.lock();
            p.buttons = p.buttons & !changed | down & changed;
        }
        q.feed_pointer(dx, dy, wheel, changed, down);
    }
}

/// PS/2 bytes wait for the shell's input loop, events from drivers do not:
/// take what waits first, so that a click on a USB mouse does not overtake a
/// key typed before it on a PS/2 keyboard (DOS-251). Call with `ROUTING` held.
fn feed_waiting_ps2(q: &InputQueue) {
    for _ in 0..PS2_WAITING {
        match crate::arch::raw_input() {
            Some(crate::arch::RawInput::Key(c)) => q.feed_key(c),
            Some(crate::arch::RawInput::Mouse(b)) => q.feed_ps2_mouse(b),
            None => break,
        }
    }
}

/// The thread that waits for console keys (`wait`). 0 is a thread like any
/// other: the one that started the kernel, which runs the shell's input loop.
static PUMP: AtomicU64 = AtomicU64::new(NOBODY);
const NOBODY: u64 = u64::MAX;

/// There is something for `poll_console`. Safe in an interrupt handler.
pub fn wake_pump() {
    let id = PUMP.load(Ordering::Acquire);
    if id != NOBODY {
        crate::sched::wake(id);
    }
}

/// Sleep until there may be something for `poll_console`, at most until the
/// next timer tick or the one after: the callers also look at other things,
/// and a keyboard without an interrupt wakes nobody.
pub fn wait() {
    if crate::sched::started() {
        wait_until(crate::time::start_of_tick(crate::sched::deadline_after_ms(1)));
    } else {
        crate::arch::wait_for_interrupt();
    }
}

fn wait_until(at: u64) {
    let me = crate::sched::current_id();
    // A key may have come before this thread was known: look again first.
    // After that a wake-up between looking and sleeping is kept by `block`.
    if PUMP.swap(me, Ordering::AcqRel) == me {
        crate::sched::block(at);
    }
}

fn pop_pushed() -> Option<u16> {
    let mut p = PUSHED.lock();
    let at = p.ring.pop()?;
    Some(p.keys[at])
}

// Keep the raw rings single-consumer when the display changes owner on
// another CPU while the shell is pumping input.
static ROUTING: Mutex<()> = Mutex::new(());
/// Whether the last PS/2 byte was `0xE0`, only for `keytest` lines.
static PS2_EXTENDED: AtomicBool = AtomicBool::new(false);

/// Two PS/2 rings of 256 bytes each. Bounds the work even if input keeps
/// arriving meanwhile.
const PS2_WAITING: usize = 512;

pub(crate) fn activate_display(queue: &InputQueue) {
    let _routing = ROUTING.lock();
    for _ in 0..PS2_WAITING {
        if crate::arch::raw_input().is_none() {
            break;
        }
    }
    for _ in 0..PUSHED_KEYS {
        if pop_pushed().is_none() {
            break;
        }
    }
    queue.reset(true);
}

/// The next console key. Drains the keyboard and mouse bytes first: to the
/// screen owner's queue if a program owns the screen, else keys to the
/// console (mouse bytes are dropped). The serial console always goes to
/// the shell.
///
/// Page Up/Down and Scroll Lock/Pause never reach the caller: they move or
/// freeze the console view (`console::scroll_key`). Any other key returns
/// the view to the live screen first.
///
/// Shift+Page Up/Down scroll as in the Linux console; plain Page Up/Down
/// scroll too while no console program can read those keys. With Num Lock
/// off, keypad 9/3 are Page Up/Down (DOS-206).
pub fn poll_console() -> Option<crate::arch::Key> {
    loop {
        let key = next_console_key()?;
        // `keytest` shows the key instead: nothing scrolls away from it.
        if keytest_on() || !crate::console::scroll_key(key) {
            return Some(key);
        }
    }
}

/// `keytest` (launcher op 9, DOS-206): until this uptime (ms), the console
/// logs every keyboard key it routes and does not scroll.
static KEYTEST_UNTIL: AtomicU64 = AtomicU64::new(0);

/// Log keys for `seconds` from now (at most 120), or stop (0).
pub fn set_keytest(seconds: u64) {
    let until = match seconds {
        0 => 0,
        s => crate::time::uptime_ms().saturating_add(s.min(120).saturating_mul(1000)),
    };
    KEYTEST_UNTIL.store(until, Ordering::Relaxed);
}

/// Self-tests: `keytest` behaviour without its log lines.
#[cfg(feature = "selftest")]
pub static KEYTEST_QUIET: AtomicBool = AtomicBool::new(false);

fn keytest_on() -> bool {
    crate::time::uptime_ms() < KEYTEST_UNTIL.load(Ordering::Relaxed)
}

/// One `keytest` line: where the key came from, its set-1 code (`E0` =
/// extended), press or release, and the console key it became.
fn log_key(source: &str, extended: bool, code: u8, key: Option<crate::arch::Key>) {
    if !keytest_on() {
        return;
    }
    // The self-test must not print into `selftest --json` output.
    #[cfg(feature = "selftest")]
    if KEYTEST_QUIET.load(Ordering::Relaxed) {
        return;
    }
    let state = if code & 0x80 != 0 { "up  " } else { "down" };
    let prefix = if extended { "E0 " } else { "   " };
    let num = if crate::arch::num_lock() { "on" } else { "off" };
    // Typed keys never go in the system log (ADR-0046).
    use crate::console::print_unlogged as show;
    match key {
        Some(key) => show(format_args!("keytest: {source} {prefix}{:02X} {state} num-lock {num} -> {key:?}\n", code & 0x7F)),
        None => show(format_args!("keytest: {source} {prefix}{:02X} {state} num-lock {num}\n", code & 0x7F)),
    }
}

fn next_console_key() -> Option<crate::arch::Key> {
    use crate::arch::RawInput;
    let _routing = ROUTING.lock();
    while let Some(raw) = crate::arch::raw_input() {
        let owner = crate::display::input_owner();
        match (raw, owner) {
            (RawInput::Key(c), Some(q)) => q.feed_key(c),
            (RawInput::Mouse(b), Some(q)) => q.feed_ps2_mouse(b),
            (RawInput::Key(c), None) => {
                let key = crate::arch::decode_key(c);
                // A PS/2 prefix byte is logged with the code after it.
                if !matches!(c, 0xE0 | 0xE1) {
                    log_key("ps2", PS2_EXTENDED.swap(false, Ordering::Relaxed), c, key);
                } else if c == 0xE0 {
                    PS2_EXTENDED.store(true, Ordering::Relaxed);
                }
                if let Some(k) = key {
                    return Some(k);
                }
            }
            (RawInput::Mouse(_), None) => {}
        }
    }
    while let Some(entry) = pop_pushed() {
        match crate::display::input_owner() {
            Some(q) => q.feed_key_entry(entry),
            None => {
                let (extended, code) = (entry & EXTENDED != 0, (entry & 0xFF) as u8);
                let key = crate::arch::decode_key_event(extended, code);
                log_key("usb", extended, code, key);
                if let Some(k) = key {
                    return Some(k);
                }
            }
        }
    }
    crate::arch::poll_serial_key()
}

/// Self-test: scancodes and mouse packets become the expected events
/// (extended keys, release, signed movement with y down, button changes,
/// resync on a bad first byte), a full queue reports the loss once, a bound
/// notification is raised, and `reset` forgets everything.
#[cfg(feature = "selftest")]
pub fn test_input() -> bool {
    let notes = crate::ipc::live_notifications();
    let mut ok = true;
    let mut check = |name: &str, c: bool| {
        if !c {
            crate::test::line(format_args!("input {}", name));
            ok = false;
        }
    };
    {
        let Some(q) = InputQueue::create() else { return false };
        let Some(n) = Notification::create() else { return false };
        q.bind(Some((n.clone(), 0x8)));
        let mut out = [NO_EVENT; 8];
        fn ev(out: &[Event], i: usize) -> (u8, u16, i32) {
            (out[i].kind, out[i].code, out[i].value)
        }
        // 'A' down, then right arrow (E0 4D) up.
        q.feed_key(0x1E);
        q.feed_key(0xE0);
        q.feed_key(0xCD);
        let got = q.read(&mut out);
        check("keys", got == 2 && ev(&out, 0) == (KIND_KEY, 0x1E, 1) && ev(&out, 1) == (KIND_KEY, 0x4D | EXTENDED, 0));
        check("raised", n.take_bits() == 0x8);
        // A stray byte, then: left down, dx = -3 (sign bit), dy = +2 (up).
        q.feed_mouse(0x00);
        for b in [0x08 | 0x10 | 0x01, 0xFD, 0x02] {
            q.feed_mouse(b);
        }
        let got = q.read(&mut out);
        check("mouse", got == 3 && ev(&out, 0) == (KIND_MOVE, AXIS_X, -3) && ev(&out, 1) == (KIND_MOVE, AXIS_Y, -2) && ev(&out, 2) == (KIND_BUTTON, BUTTON_LEFT, 1));
        // Left up, no movement.
        for b in [0x08, 0x00, 0x00] {
            q.feed_mouse(b);
        }
        check("release", q.read(&mut out) == 1 && ev(&out, 0) == (KIND_BUTTON, BUTTON_LEFT, 0));
        // Four bytes: one detent towards the user while moving, then two away from the user.
        for b in [0x08, 0x01, 0x00, 0x01, 0x08, 0x00, 0x00, 0xFE, 0x08, 0x00, 0x00, 0x00] {
            q.feed_packet(b, true);
        }
        check("wheel", q.read(&mut out) == 2 && ev(&out, 0) == (KIND_MOVE, AXIS_X, 1) && ev(&out, 1) == (KIND_MOVE, AXIS_WHEEL, 1));
        // The same mouse loses the second byte of a packet: that one is dropped, the next is right.
        for b in [0x28, 0xF0, 0x00, 0x08, 0x02, 0x00, 0x00] {
            q.feed_packet(b, true);
        }
        check("lost byte", q.read(&mut out) == 1 && ev(&out, 0) == (KIND_MOVE, AXIS_X, 2));
        // It says that it has a wheel and sends three bytes: found out, and nothing has moved by then.
        let found = (0..100).position(|i| q.feed_packet([0x08, 0x0A, 0x01][i % 3], true));
        check("short packets", found == Some(3 * usize::from(SHORT_PACKETS)) && q.read(&mut out) == 0);
        // The byte that told is the first of a packet.
        q.feed_mouse(0x0A);
        q.feed_mouse(0x01);
        check("after short", q.read(&mut out) == 2 && ev(&out, 0) == (KIND_MOVE, AXIS_X, 10) && ev(&out, 1) == (KIND_MOVE, AXIS_Y, -1));
        // A burst of diagonal packets occupies one event per axis.
        for _ in 0..8_000 {
            for b in [0x08, 0x01, 0x02] {
                q.feed_mouse(b);
            }
        }
        q.feed_key(0x1E);
        for b in [0x09, 0x03, 0x04] {
            q.feed_mouse(b);
        }
        let got = q.read(&mut out);
        check("motion burst", got == 6
            && ev(&out, 0) == (KIND_MOVE, AXIS_X, 8_000)
            && ev(&out, 1) == (KIND_MOVE, AXIS_Y, -16_000)
            && ev(&out, 2) == (KIND_KEY, 0x1E, 1)
            && ev(&out, 3) == (KIND_MOVE, AXIS_X, 3)
            && ev(&out, 4) == (KIND_MOVE, AXIS_Y, -4)
            && ev(&out, 5) == (KIND_BUTTON, BUTTON_LEFT, 1));
        // Overflow: QUEUE_EVENTS + 5 keys, 5 lost, reported once.
        for _ in 0..QUEUE_EVENTS + 5 {
            q.feed_key(0x1E);
        }
        check("overflow", q.read(&mut out[..1]) == 1 && ev(&out, 0) == (KIND_OVERFLOW, 0, 5) && q.pending() == QUEUE_EVENTS);
        q.reset(true);
        check("reset", q.pending() == 0 && q.read(&mut out) == 0);
        // Unbound: no raise.
        let _ = n.take_bits();
        q.feed_key(0x1E);
        check("unbound", n.take_bits() == 0);
        // Binding with events waiting raises at once.
        q.bind(Some((n.clone(), 0x2)));
        check("bind_pending", n.take_bits() == 0x2);
        q.bind(None);
        // Whole entries from a keyboard driver: no prefix state shared with
        // PS/2, release bit 7, extended bit 8.
        q.reset(true);
        q.feed_key(0xE0);
        q.feed_key_entry(0x1E);
        q.feed_key_entry(0x4D | EXTENDED | KEY_RELEASE);
        q.feed_key(0x4D);
        let got = q.read(&mut out);
        check("pushed", got == 3
            && ev(&out, 0) == (KIND_KEY, 0x1E, 1)
            && ev(&out, 1) == (KIND_KEY, 0x4D | EXTENDED, 0)
            && ev(&out, 2) == (KIND_KEY, 0x4D | EXTENDED, 1));
        q.feed_pointer(-3, 2, 1, 0b101, 0b001);
        let got = q.read(&mut out);
        check("pointer", got == 5
            && ev(&out, 0) == (KIND_MOVE, AXIS_X, -3)
            && ev(&out, 1) == (KIND_MOVE, AXIS_Y, 2)
            && ev(&out, 2) == (KIND_MOVE, AXIS_WHEEL, 1)
            && ev(&out, 3) == (KIND_BUTTON, BUTTON_LEFT, 1)
            && ev(&out, 4) == (KIND_BUTTON, BUTTON_MIDDLE, 0));
        check("entries", valid_key_entry(0x1E) && valid_key_entry(0x1CD)
            && !valid_key_entry(0) && !valid_key_entry(KEY_RELEASE) && !valid_key_entry(0x200));
    }
    check("leaks", crate::ipc::live_notifications() == notes);
    check("pump_woken", pump_is_woken());
    // What a driver that is gone held down, and nothing else, is released once.
    if crate::display::input_owner().is_none() {
        push_keys(&[0x2A, 0x1E, 0x1E | KEY_RELEASE, 0x1D | EXTENDED]);
        release_pushed();
        release_pushed();
        let left: [Option<u16>; 7] = core::array::from_fn(|_| pop_pushed());
        check("released", left[4..] == [Some(0x2A | KEY_RELEASE), Some(0x1D | EXTENDED | KEY_RELEASE), None]);
    }
    ok
}

/// A key wakes the thread that waits for it, long before its deadline. The
/// other thread runs on another core if there is one.
#[cfg(feature = "selftest")]
fn pump_is_woken() -> bool {
    const LIMIT_MS: u64 = 5_000;
    const KEYS: [u16; 2] = [0x1E, 0x1E | KEY_RELEASE];
    if crate::display::input_owner().is_some() {
        return true;
    }
    let threads = crate::sched::list().len();
    while poll_console().is_some() {}
    wait_until(0);
    let woken = (0..20).all(|round| {
        let pushed = crate::sched::spawn("input-push", move || {
            // Before, and while, the other thread sleeps.
            if round % 2 == 0 {
                crate::sched::sleep_ms(1);
            }
            push_keys(&KEYS);
        });
        let start = crate::time::uptime_ms();
        let deadline = crate::sched::deadline_after_ms(LIMIT_MS);
        while pushed.is_ok() && crate::time::ticks() < deadline {
            if let Some(key) = poll_console() {
                return key == crate::arch::Key::Char('a') && crate::time::uptime_ms().saturating_sub(start) < LIMIT_MS;
            }
            wait_until(deadline);
        }
        false
    });
    while poll_console().is_some() {}
    PUMP.store(NOBODY, Ordering::Release);
    woken && crate::sched::wait_threads(threads, LIMIT_MS)
}
