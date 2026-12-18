// SPDX-License-Identifier: MIT OR Apache-2.0

//! The text console as a capability (ABI 0.27), for a shell in user mode.
//!
//! A `console` capability (kind 10) reads the console's keys, already
//! decoded with the keyboard layout (`console_read`, 39; `console_bind`,
//! 40), and writes text with a few colour codes (`console_write`, 41). The
//! kernel gives one to the user shell (`crate::user_shell`),
//! whose supervisor loop in the kernel then puts every console key into
//! that shell's queue instead of reading lines itself. While a program owns
//! the screen (`display`), keyboard keys still go to that program; the
//! serial console always comes here.
//!
//! Keys are u32 records: a Unicode scalar value for a character, or one of
//! the `KEY_*` codes above U+10FFFF for an editing key. Text is UTF-8; the
//! only escape sequences honoured are SGR colours (`ESC [ … m`, mapped to
//! the console's palette) and `ESC [ 2 J` (clear the screen). Every other
//! escape and control character except `\n`, `\r`, `\t` and backspace is
//! dropped, so a program cannot move the cursor over other output or reach
//! the serial line's terminal with arbitrary sequences.

use crate::arch::Key;
use crate::cap::{Object, rights};
use crate::console::{CONSOLE, Color};
use crate::ipc::Notification;
use crate::mm::tryarc::TryArc;
use crate::sync::Mutex;
use crate::syscall::{CAP_DENIED, INVALID_ARGUMENT, INVALID_HANDLE, NO_MEMORY, OK};
use core::sync::atomic::{AtomicU64, Ordering};

/// Editing keys (docs/ABI.md, "Console keys"). Characters are their own
/// scalar value, always below `KEY_BASE`.
pub const KEY_BASE: u32 = 0x11_0000;
pub const KEY_ENTER: u32 = KEY_BASE + 1;
pub const KEY_BACKSPACE: u32 = KEY_BASE + 2;
pub const KEY_TAB: u32 = KEY_BASE + 3;
pub const KEY_CTRL_C: u32 = KEY_BASE + 4;
pub const KEY_CTRL_L: u32 = KEY_BASE + 5;
pub const KEY_UP: u32 = KEY_BASE + 6;
pub const KEY_DOWN: u32 = KEY_BASE + 7;
pub const KEY_LEFT: u32 = KEY_BASE + 8;
pub const KEY_RIGHT: u32 = KEY_BASE + 9;

/// Keys the queue holds; more are dropped. The kernel moves a whole burst
/// at once (a line pasted on the serial console, whose UART must be
/// drained), before the shell runs: room for two full lines (`LINE_MAX`
/// 200 in the shell).
const QUEUE_KEYS: usize = 512;
/// Most keys one `console_read` returns.
const READ_MAX: usize = 32;
/// Longest text one `console_write` takes, like `debug_write`.
pub const WRITE_MAX: usize = 4096;

struct Inner {
    keys: [u32; QUEUE_KEYS],
    head: usize,
    len: usize,
    notify: Option<(TryArc<Notification>, u64)>,
}

/// The object behind a `console` capability: the shell's key queue.
pub struct Terminal {
    /// For `cap list`.
    pub id: u64,
    inner: Mutex<Inner>,
}

static NEXT_ID: AtomicU64 = AtomicU64::new(1);

impl Terminal {
    pub fn create() -> Option<TryArc<Terminal>> {
        TryArc::new(Terminal {
            id: NEXT_ID.fetch_add(1, Ordering::Relaxed),
            inner: Mutex::new(Inner { keys: [0; QUEUE_KEYS], head: 0, len: 0, notify: None }),
        })
        .ok()
    }

    /// Queue one key and raise the bound notification.
    pub fn push(&self, key: u32) {
        let raise = {
            let mut q = self.inner.lock();
            if q.len == QUEUE_KEYS {
                return;
            }
            let at = (q.head + q.len) % QUEUE_KEYS;
            q.keys[at] = key;
            q.len += 1;
            q.notify.clone()
        };
        if let Some((n, bits)) = raise {
            n.raise(bits);
        }
    }

    /// Keys waiting (the test case types no faster than the shell reads).
    pub fn pending(&self) -> usize {
        self.inner.lock().len
    }

    fn read(&self, out: &mut [u32]) -> usize {
        let mut q = self.inner.lock();
        let n = q.len.min(out.len());
        for slot in out[..n].iter_mut() {
            *slot = q.keys[q.head];
            q.head = (q.head + 1) % QUEUE_KEYS;
        }
        q.len -= n;
        n
    }

    /// Raise `bits` in `notify` when keys arrive (at once if some wait);
    /// `None` removes the binding.
    fn bind(&self, notify: Option<(TryArc<Notification>, u64)>) {
        if let Some((n, _)) = &notify {
            n.holder_added(rights::SEND);
        }
        let (old, pending) = {
            let mut q = self.inner.lock();
            (core::mem::replace(&mut q.notify, notify.clone()), q.len > 0)
        };
        if let Some((n, _)) = old {
            n.holder_gone(rights::SEND);
        }
        if let (Some((n, bits)), true) = (notify, pending) {
            n.raise(bits);
        }
    }

    /// Drop the binding (the shell has ended), so the notification is not
    /// kept alive by the kernel's reference to this queue.
    pub fn unbind(&self) {
        self.bind(None);
    }

    /// The current binding, to put back with [`Terminal::rebind`] after a
    /// program the console was lent to (the installer) has ended.
    pub fn binding(&self) -> Option<(TryArc<Notification>, u64)> {
        self.inner.lock().notify.clone()
    }

    /// Put `binding` back (see [`Terminal::binding`]).
    pub fn rebind(&self, binding: Option<(TryArc<Notification>, u64)>) {
        self.bind(binding);
    }
}

/// The console key as a record, or `None` for keys the console consumes.
pub fn encode(key: Key) -> Option<u32> {
    Some(match key {
        Key::Char(c) => c as u32,
        Key::Enter => KEY_ENTER,
        Key::Backspace => KEY_BACKSPACE,
        Key::Tab => KEY_TAB,
        Key::CtrlC => KEY_CTRL_C,
        Key::CtrlL => KEY_CTRL_L,
        Key::Up => KEY_UP,
        Key::Down => KEY_DOWN,
        Key::Left => KEY_LEFT,
        Key::Right => KEY_RIGHT,
        Key::PageUp | Key::PageDown | Key::Freeze => return None,
    })
}

/// Write `text` on the console, honouring the colour and clear sequences
/// (module comment) and dropping every other escape or control character.
/// The console lock is held for the whole text, so it is never split by
/// another writer.
pub fn write(text: &str) {
    let mut c = CONSOLE.lock();
    let mut chars = text.chars();
    while let Some(ch) = chars.next() {
        match ch {
            '\x1b' => {
                if chars.next() != Some('[') {
                    continue;
                }
                // Parameters: digits and ';', at most 16 of them.
                let mut params = [0u8; 16];
                let mut n = 0;
                let mut last = None;
                for p in chars.by_ref() {
                    if (p.is_ascii_digit() || p == ';') && n < params.len() {
                        params[n] = p as u8;
                        n += 1;
                    } else {
                        last = Some(p);
                        break;
                    }
                }
                let params = core::str::from_utf8(&params[..n]).unwrap_or("");
                match last {
                    Some('m') => c.set_color(sgr_color(params)),
                    Some('J') if params == "2" => c.clear(),
                    _ => {}
                }
            }
            '\n' | '\r' | '\t' | '\x08' => c.put_char(ch),
            ch if ch.is_control() => {}
            ch => c.put_char(ch),
        }
    }
}

/// The palette colour for an SGR parameter list: the last colour code
/// wins; `1` alone (bold) is the bright colour; anything else is normal.
fn sgr_color(params: &str) -> Color {
    let mut color = Color::Normal;
    for p in params.split(';') {
        color = match p {
            "" | "0" | "39" => Color::Normal,
            "1" | "97" | "37" => Color::Bright,
            "2" | "90" => Color::Dim,
            "32" | "92" => Color::Green,
            "36" | "96" => Color::Cyan,
            "33" | "93" => Color::Yellow,
            "31" | "91" => Color::Red,
            _ => color,
        };
    }
    color
}

fn terminal(handle: u64, need: u32) -> Result<TryArc<Terminal>, u64> {
    let p = crate::sched::current_process().ok_or(INVALID_ARGUMENT)?;
    let h = u32::try_from(handle).map_err(|_| INVALID_HANDLE)?;
    match p.caps().object(h, need) {
        Ok(Object::Console(t)) => Ok(t),
        Ok(_) => Err(CAP_DENIED),
        Err(e) => Err(crate::ipc::cap_code(e)),
    }
}

/// `console_read(handle, buf, max)`: take up to `max` (1 to 32) keys, u32
/// little-endian each; never blocks. Needs `READ`. Value: keys written.
pub fn sys_read(handle: u64, buf: u64, max: u64) -> (u64, u64) {
    let Ok(max @ 1..=READ_MAX) = usize::try_from(max) else { return (INVALID_ARGUMENT, 0) };
    let t = match terminal(handle, rights::READ) {
        Ok(t) => t,
        Err(e) => return (e, 0),
    };
    let Some(p) = crate::sched::current_process() else { return (INVALID_ARGUMENT, 0) };
    // Check the buffer first, so no key is lost to a bad pointer.
    if p.space().copy_to_user(buf, &[0u8; READ_MAX * 4][..max * 4]).is_err() {
        return (INVALID_ARGUMENT, 0);
    }
    let mut keys = [0u32; READ_MAX];
    let n = t.read(&mut keys[..max]);
    let mut out = [0u8; READ_MAX * 4];
    for (b, k) in out.chunks_exact_mut(4).zip(&keys[..n]) {
        b.copy_from_slice(&k.to_le_bytes());
    }
    match p.space().copy_to_user(buf, &out[..n * 4]) {
        Ok(()) => (OK, n as u64),
        Err(_) => (INVALID_ARGUMENT, 0),
    }
}

/// `console_bind(handle, notify, bits)`: raise `bits` in notification
/// `notify` (`SEND`) when keys arrive, at once if some wait; both 0 remove
/// the binding. Needs `READ`. Value: 0.
pub fn sys_bind(handle: u64, notify: u64, bits: u64) -> (u64, u64) {
    if (notify == 0) != (bits == 0) {
        return (INVALID_ARGUMENT, 0);
    }
    let t = match terminal(handle, rights::READ) {
        Ok(t) => t,
        Err(e) => return (e, 0),
    };
    let binding = if notify == 0 {
        None
    } else {
        let Some(p) = crate::sched::current_process() else { return (INVALID_ARGUMENT, 0) };
        let Ok(nh) = u32::try_from(notify) else { return (INVALID_HANDLE, 0) };
        match p.caps().object(nh, rights::SEND) {
            Ok(Object::Notification(n)) => Some((n, bits)),
            Ok(_) => return (CAP_DENIED, 0),
            Err(e) => return (crate::ipc::cap_code(e), 0),
        }
    };
    t.bind(binding);
    (OK, 0)
}

/// `console_write(handle, ptr, len)`: write UTF-8 text (at most 4096
/// bytes) on the console. Needs `WRITE`. Value: bytes written.
pub fn sys_write(handle: u64, ptr: u64, len: u64) -> (u64, u64) {
    if let Err(e) = terminal(handle, rights::WRITE) {
        return (e, 0);
    }
    if len > WRITE_MAX as u64 || (len != 0 && crate::mm::addrspace::user_range_end(ptr, len).is_none()) {
        return (INVALID_ARGUMENT, 0);
    }
    let Some(p) = crate::sched::current_process() else { return (INVALID_ARGUMENT, 0) };
    let mut buf = alloc::vec::Vec::new();
    if buf.try_reserve_exact(len as usize).is_err() {
        return (NO_MEMORY, 0);
    }
    buf.resize(len as usize, 0u8);
    if p.space().copy_from_user(ptr, &mut buf).is_err() {
        return (INVALID_ARGUMENT, 0);
    }
    let Ok(text) = core::str::from_utf8(&buf) else { return (INVALID_ARGUMENT, 0) };
    match crate::syscall::capture(text) {
        Some(Err(())) => return (NO_MEMORY, 0),
        Some(Ok(())) => {}
        None => write(text),
    }
    (OK, len)
}
