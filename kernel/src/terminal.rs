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
//! the console's palette), `ESC [ 2 J` (clear the screen) and, in
//! `console_write` alone, those that move the cursor and erase
//! (`Console::control`, ABI 0.49). Every other escape and control character
//! except `\n`, `\r`, `\t` and backspace is dropped, so a program without a
//! `console` capability cannot move the cursor over other output, and none
//! reaches the serial line's terminal with arbitrary sequences.
//!
//! **Pseudo-consoles (ABI 0.33).** A console can also belong to a terminal
//! window instead of the screen ([`Terminal::create_pty`]): its output then
//! goes into a bounded queue that the window reads, and the window types
//! the keys. The window holds a `console-host` capability (kind 13,
//! [`ConsoleHost`], `console_host`, 44); the shell on it holds an ordinary
//! `console` and cannot tell the difference. Every process given that
//! console by the kernel, and every process such a process spawns, writes
//! its `debug_write` text there too (`Process::tty`). When the window's
//! last `console-host` capability closes, the shell is killed; when the
//! shell has ended, the window reads `PEER_DEAD` once the output is drained.

#![deny(clippy::arithmetic_side_effects)] // DOS-229

use crate::arch::Key;
use crate::cap::{Object, rights};
use crate::console::{CONSOLE, Color};
use crate::ipc::Notification;
use crate::mm::tryarc::TryArc;
use crate::ring::RingIndex;
use crate::sync::Mutex;
use crate::process::Process;
use crate::syscall::{CAP_DENIED, INVALID_ARGUMENT, INVALID_HANDLE, NO_MEMORY, OK, PEER_DEAD, WOULD_BLOCK};
use alloc::sync::{Arc, Weak};
use alloc::vec::Vec;
use core::sync::atomic::{AtomicBool, AtomicU64, Ordering};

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
pub const KEY_CTRL_D: u32 = KEY_BASE + 10;
pub const KEY_ESCAPE: u32 = KEY_BASE + 11;
pub const KEY_HOME: u32 = KEY_BASE + 12;
pub const KEY_END: u32 = KEY_BASE + 13;
pub const KEY_INSERT: u32 = KEY_BASE + 14;
pub const KEY_DELETE: u32 = KEY_BASE + 15;
/// Ctrl with a letter that has no code of its own: this plus 1 for A to 26 for Z.
pub const KEY_CTRL: u32 = KEY_BASE + 0x100;

/// Keys the queue holds; more are dropped. The kernel moves a whole burst
/// at once (a line pasted on the serial console, whose UART must be
/// drained), before the shell runs: room for two full lines (`LINE_MAX`
/// 200 in the shell).
const QUEUE_KEYS: usize = 512;
/// Most keys one `console_read` returns.
const READ_MAX: usize = 32;
/// Longest text one `console_write` takes, like `debug_write`.
pub const WRITE_MAX: usize = 4096;
/// Output bytes a pseudo-console holds for its window. A writer waits
/// while it is full (the window reads too slowly), so nothing is lost.
pub const OUTPUT_MAX: usize = 16 * 1024;

struct Inner {
    /// `QUEUE_KEYS` long. In a `Vec`, not an array: a `Terminal` is built on the kernel stack before it moves to the heap.
    keys: Vec<u32>,
    ring: RingIndex<QUEUE_KEYS>,
    notify: Option<(TryArc<Notification>, u64)>,
}

/// The output side of a pseudo-console: a byte ring, always whole UTF-8
/// characters in the slots in use (every write is a `str`).
struct Output {
    buf: Vec<u8>,
    ring: RingIndex<OUTPUT_MAX>,
    /// Raised when output arrives or the shell has ended.
    notify: Option<(TryArc<Notification>, u64)>,
}

struct Pty {
    out: Mutex<Output>,
    /// The process the kernel started on this console (the shell): its id
    /// is set before its first thread runs, the `Weak` right after.
    leader_id: AtomicU64,
    leader: Mutex<Weak<Process>>,
    leader_gone: AtomicBool,
    host_gone: AtomicBool,
    /// Columns in the upper half and rows in the lower; 0 until the window tells.
    size: AtomicU64,
}

/// The object behind a `console` capability: the shell's key queue.
pub struct Terminal {
    /// For `cap list`.
    pub id: u64,
    inner: Mutex<Inner>,
    /// `Some` for a pseudo-console (module comment).
    pty: Option<Pty>,
}

/// The object behind a `console-host` capability (kind 13): the window's
/// side of a pseudo-console. Dropped when its last capability closes,
/// which kills the shell on it.
pub struct ConsoleHost {
    /// For `cap list`.
    pub id: u64,
    term: TryArc<Terminal>,
}

impl ConsoleHost {
    /// The pseudo-console this host drives.
    pub fn terminal(&self) -> &TryArc<Terminal> {
        &self.term
    }
}

impl Drop for ConsoleHost {
    fn drop(&mut self) {
        self.term.host_gone();
    }
}

static NEXT_ID: AtomicU64 = AtomicU64::new(1);

impl Inner {
    fn new() -> Option<Inner> {
        let mut keys = Vec::new();
        keys.try_reserve_exact(QUEUE_KEYS).ok()?;
        keys.resize(QUEUE_KEYS, 0);
        Some(Inner { keys, ring: RingIndex::new(), notify: None })
    }
}

impl Terminal {
    pub fn create() -> Option<TryArc<Terminal>> {
        TryArc::new(Terminal {
            id: NEXT_ID.fetch_add(1, Ordering::Relaxed),
            inner: Mutex::new(Inner::new()?),
            pty: None,
        })
        .ok()
    }

    /// A pseudo-console and the host capability object for its window.
    pub fn create_pty() -> Option<(TryArc<Terminal>, TryArc<ConsoleHost>)> {
        let mut buf = Vec::new();
        buf.try_reserve_exact(OUTPUT_MAX).ok()?;
        buf.resize(OUTPUT_MAX, 0);
        let term = TryArc::new(Terminal {
            id: NEXT_ID.fetch_add(1, Ordering::Relaxed),
            inner: Mutex::new(Inner::new()?),
            pty: Some(Pty {
                out: Mutex::new(Output { buf, ring: RingIndex::new(), notify: None }),
                leader_id: AtomicU64::new(0),
                leader: Mutex::new(Weak::new()),
                leader_gone: AtomicBool::new(false),
                host_gone: AtomicBool::new(false),
                size: AtomicU64::new(0),
            }),
        })
        .ok()?;
        let host = TryArc::new(ConsoleHost { id: term.id, term: term.clone() }).ok()?;
        Some((term, host))
    }

    pub fn is_pty(&self) -> bool {
        self.pty.is_some()
    }

    /// The kernel gives this console to `p` (before `p` runs). The first
    /// such process on a pseudo-console is its leader (the shell).
    pub(crate) fn attach(&self, p: &Process) {
        if let Some(pty) = &self.pty {
            let _ = pty.leader_id.compare_exchange(0, p.id, Ordering::AcqRel, Ordering::Acquire);
        }
    }

    /// Remember the leader so the window's hangup can kill it. If the
    /// window is already gone, kill it now.
    pub(crate) fn set_leader(&self, p: &Arc<Process>) {
        let Some(pty) = &self.pty else { return };
        if pty.leader_id.load(Ordering::Acquire) != p.id {
            return;
        }
        *pty.leader.lock() = Arc::downgrade(p);
        if pty.host_gone.load(Ordering::Acquire) {
            p.kill();
        }
    }

    /// Process `p`, which writes here (`Process::tty`), has fully ended.
    pub(crate) fn process_left(&self, p: &Process) {
        let Some(pty) = &self.pty else { return };
        if pty.leader_id.load(Ordering::Acquire) == p.id && !pty.leader_gone.swap(true, Ordering::AcqRel) {
            let notify = pty.out.lock().notify.clone();
            if let Some((n, bits)) = notify {
                n.raise(bits);
            }
        }
    }

    /// The window's last `console-host` capability closed: end the shell.
    fn host_gone(&self) {
        let Some(pty) = &self.pty else { return };
        pty.host_gone.store(true, Ordering::Release);
        let leader = pty.leader.lock().upgrade();
        if let Some(p) = leader {
            p.kill();
        }
        // Nobody reads the output any more: a waiting writer stops waiting.
        if let Some((n, _)) = pty.out.lock().notify.take() {
            n.holder_gone(rights::SEND);
        }
    }

    /// Put `text` in the pseudo-console's output, waiting while it is full
    /// and the window still reads. `false` for the screen's console.
    pub(crate) fn pty_write(&self, text: &str) -> bool {
        let Some(pty) = &self.pty else { return false };
        let mut rest = text;
        while !rest.is_empty() {
            if pty.host_gone.load(Ordering::Acquire) {
                return true;
            }
            let raise = {
                let mut o = pty.out.lock();
                // Whole characters only, so the window never reads half
                // of one.
                let (fits, left) = rest.split_at(rest.floor_char_boundary(o.ring.room()));
                for &b in fits.as_bytes() {
                    let Some(at) = o.ring.push() else { break };
                    o.buf[at] = b;
                }
                rest = left;
                if !fits.is_empty() { o.notify.clone() } else { None }
            };
            if let Some((n, bits)) = raise {
                n.raise(bits);
            }
            if !rest.is_empty() {
                // A killed writer stops waiting; it leaves at its next
                // syscall (`process::check_killed`).
                if crate::sched::current_process().is_some_and(|p| p.status().is_some()) {
                    return true;
                }
                crate::sched::sleep_ms(1);
            }
        }
        true
    }

    /// Take up to `out.len()` output bytes, whole characters only.
    pub(crate) fn pty_read(&self, out: &mut [u8]) -> Result<usize, u64> {
        let Some(pty) = &self.pty else { return Err(CAP_DENIED) };
        let mut o = pty.out.lock();
        if o.ring.is_empty() {
            return if pty.leader_gone.load(Ordering::Acquire) { Err(PEER_DEAD) } else { Ok(0) };
        }
        // The longest cut that does not leave a continuation byte behind.
        let starts_char = |n: &usize| o.ring.nth(*n).is_none_or(|at| o.buf[at] & 0xC0 != 0x80);
        let n = (0..=o.ring.len().min(out.len())).rev().find(starts_char).unwrap_or(0);
        for slot in out[..n].iter_mut() {
            let Some(at) = o.ring.pop() else { break };
            *slot = o.buf[at];
        }
        Ok(n)
    }

    /// Raise `bits` in `notify` when output arrives or the shell has
    /// ended (at once if either is so already); `None` removes it.
    pub(crate) fn pty_bind(&self, notify: Option<(TryArc<Notification>, u64)>) -> Result<(), u64> {
        let Some(pty) = &self.pty else { return Err(CAP_DENIED) };
        if let Some((n, _)) = &notify {
            n.holder_added(rights::SEND);
        }
        let (old, now) = {
            let mut o = pty.out.lock();
            (core::mem::replace(&mut o.notify, notify.clone()), !o.ring.is_empty() || pty.leader_gone.load(Ordering::Acquire))
        };
        if let Some((n, _)) = old {
            n.holder_gone(rights::SEND);
        }
        if let (Some((n, bits)), true) = (notify, now) {
            n.raise(bits);
        }
        Ok(())
    }

    /// Type keys from the window: how many fit in the queue.
    pub(crate) fn host_push(&self, keys: &[u32]) -> Result<usize, u64> {
        let Some(pty) = &self.pty else { return Err(CAP_DENIED) };
        if pty.leader_gone.load(Ordering::Acquire) {
            return Err(PEER_DEAD);
        }
        if !keys.iter().all(|&k| valid_key(k)) {
            return Err(INVALID_ARGUMENT);
        }
        let (raise, n) = {
            let mut q = self.inner.lock();
            let n = keys.len().min(q.ring.room());
            if n == 0 {
                return Err(WOULD_BLOCK);
            }
            for &k in &keys[..n] {
                let Some(at) = q.ring.push() else { break };
                q.keys[at] = k;
            }
            (q.notify.clone(), n)
        };
        if let Some((note, bits)) = raise {
            note.raise(bits);
        }
        Ok(n)
    }

    /// The window's size in characters. Raises the notification for keys, so that a waiting shell looks.
    fn pty_resize(&self, columns: u16, rows: u16) -> Result<(), u64> {
        let Some(pty) = &self.pty else { return Err(CAP_DENIED) };
        let size = u64::from(columns) << 32 | u64::from(rows);
        if pty.size.swap(size, Ordering::AcqRel) != size && let Some((n, bits)) = self.binding() {
            n.raise(bits);
        }
        Ok(())
    }

    /// Columns in the upper half and rows in the lower; 0 if not known.
    fn size(&self) -> u64 {
        match &self.pty {
            Some(pty) => pty.size.load(Ordering::Acquire),
            None => {
                let (columns, rows) = CONSOLE.lock().size();
                (columns as u64) << 32 | rows as u64
            }
        }
    }

    /// Queue one key and raise the bound notification.
    pub fn push(&self, key: u32) {
        let raise = {
            let mut q = self.inner.lock();
            let Some(at) = q.ring.push() else { return };
            q.keys[at] = key;
            q.notify.clone()
        };
        if let Some((n, bits)) = raise {
            n.raise(bits);
        }
    }

    /// Keys waiting (the test case types no faster than the shell reads).
    pub fn pending(&self) -> usize {
        self.inner.lock().ring.len()
    }

    fn read(&self, out: &mut [u32]) -> usize {
        let mut q = self.inner.lock();
        let n = q.ring.len().min(out.len());
        for slot in out[..n].iter_mut() {
            let Some(at) = q.ring.pop() else { break };
            // It may be a letter of the disk's password: no copy stays here.
            *slot = core::mem::take(&mut q.keys[at]);
        }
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
            (core::mem::replace(&mut q.notify, notify.clone()), !q.ring.is_empty())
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

/// A key record a window may type: a Unicode scalar value (no control
/// character) or one of the editing keys.
fn valid_key(k: u32) -> bool {
    match char::from_u32(k) {
        Some(c) => !c.is_control(),
        // C, D and L have their own.
        None => match k.wrapping_sub(KEY_CTRL) {
            letter @ 1..=26 => !matches!(letter, 3 | 4 | 12),
            _ => (KEY_ENTER..=KEY_DELETE).contains(&k),
        },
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
        Key::CtrlD => KEY_CTRL_D,
        Key::CtrlL => KEY_CTRL_L,
        Key::Ctrl(c) => KEY_CTRL.saturating_add(u32::from(c).saturating_sub(0x60)),
        Key::Escape => KEY_ESCAPE,
        Key::Home => KEY_HOME,
        Key::End => KEY_END,
        Key::Insert => KEY_INSERT,
        Key::Delete => KEY_DELETE,
        Key::Up => KEY_UP,
        Key::Down => KEY_DOWN,
        Key::Left => KEY_LEFT,
        Key::Right => KEY_RIGHT,
        Key::PageUp | Key::PageDown | Key::Freeze => return None,
    })
}

/// Write a log writer's `text` (`debug_write`) on the console, honouring
/// the colour and clear sequences (module comment) and dropping every other
/// escape or control character. The console lock is held for the whole
/// text, so it is never split by another writer. It goes on a line of its
/// own, above the console program's unfinished line (`Console::log_begin`).
pub fn write(text: &str) {
    let mut c = CONSOLE.lock();
    c.log_begin();
    emit(&mut c, text, false);
    c.log_end();
}

/// [`write`] for the console's own program (`console_write`): its
/// unfinished line is kept, to be written again under log lines.
fn write_console(text: &str) {
    let mut c = CONSOLE.lock();
    c.shell_begin();
    emit(&mut c, text, true);
    c.shell_end(text);
}

/// `ESC [ parameters final`, once the `ESC` is read.
pub(crate) struct Escape {
    params: [u8; 16],
    pub last: char,
}

impl Escape {
    /// `None` for one that nothing here honours: another kind, a private one (`ESC [ ? 25 l`), or
    /// one with more than 16 bytes of parameters. It is read to its end all the same.
    pub fn read(chars: &mut core::str::Chars) -> Option<Escape> {
        if chars.next() != Some('[') {
            return None;
        }
        let mut params = [0u8; 16];
        let mut slots = params.iter_mut();
        let mut known = true;
        for p in chars {
            match p {
                '0'..='9' | ';' => match slots.next() {
                    Some(slot) => *slot = p as u8,
                    None => known = false,
                },
                // The other parameter bytes and the intermediate ones (ECMA-48, 5.4).
                ' '..='?' => known = false,
                last => return known.then_some(Escape { params, last }),
            }
        }
        None
    }

    fn params(&self) -> &str {
        core::str::from_utf8(&self.params).unwrap_or("").trim_end_matches('\0')
    }

    /// The first two parameters; 0 if left out.
    pub fn numbers(&self) -> [usize; 2] {
        let mut all = self.params().split(';').map(|p| p.parse().unwrap_or(0));
        [all.next().unwrap_or(0), all.next().unwrap_or(0)]
    }
}

/// The filter of [`write`] on a locked console. With `cursor` it also honours the sequences that
/// move the cursor and erase ([`crate::console::Console::control`]).
pub(crate) fn emit(c: &mut crate::console::Console, text: &str, cursor: bool) {
    let mut chars = text.chars();
    while let Some(ch) = chars.next() {
        match ch {
            '\x1b' => match Escape::read(&mut chars) {
                Some(e) if e.last == 'm' => c.set_color(sgr_color(e.params())),
                Some(e) if e.last == 'J' && e.params() == "2" => c.clear(),
                Some(e) if cursor => c.control(e.last, e.numbers()),
                _ => {}
            },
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
    let mut out = [[0u8; 4]; READ_MAX];
    if p.space().copy_to_user(buf, out[..max].as_flattened()).is_err() {
        return (INVALID_ARGUMENT, 0);
    }
    let mut keys = [0u32; READ_MAX];
    let n = t.read(&mut keys[..max]);
    for (b, k) in out.iter_mut().zip(&keys[..n]) {
        *b = k.to_le_bytes();
    }
    match p.space().copy_to_user(buf, out[..n].as_flattened()) {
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
    let t = match terminal(handle, rights::WRITE) {
        Ok(t) => t,
        Err(e) => return (e, 0),
    };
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
    if t.pty_write(text) {
        return (OK, len);
    }
    match crate::syscall::capture(text) {
        Some(Err(())) => return (NO_MEMORY, 0),
        Some(Ok(())) => {}
        None => write_console(text),
    }
    (OK, len)
}

/// `console_size(handle)`: how many characters fit, columns in the upper 32 bits of the value and rows
/// in the lower, 0 if a window has not told yet. Needs `WRITE`.
pub fn sys_size(handle: u64) -> (u64, u64) {
    match terminal(handle, rights::WRITE) {
        Ok(t) => (OK, t.size()),
        Err(e) => (e, 0),
    }
}

/// The startup name of a terminal window's `console-host` capability.
pub const HOST_CAP: &str = "console-host";

/// `console_host` operations (ABI 0.33).
pub const HOST_INPUT: u64 = 1;
pub const HOST_OUTPUT: u64 = 2;
pub const HOST_BIND: u64 = 3;
pub const HOST_SIZE: u64 = 4;

fn host(handle: u64, need: u32) -> Result<TryArc<ConsoleHost>, u64> {
    let p = crate::sched::current_process().ok_or(INVALID_ARGUMENT)?;
    let h = u32::try_from(handle).map_err(|_| INVALID_HANDLE)?;
    match p.caps().object(h, need) {
        Ok(Object::ConsoleHost(c)) => Ok(c),
        Ok(_) => Err(CAP_DENIED),
        Err(e) => Err(crate::ipc::cap_code(e)),
    }
}

/// `console_host(handle, op, a, b)` on a `console-host` capability:
/// 1 input (`WRITE`): type `b` (1 to 32) key records from buffer `a`, u32
/// little-endian each, as `console_read` gives them; value = keys taken
/// (`WOULD_BLOCK` if none fit). 2 output (`READ`): move at most `b` (1 to
/// 4096) bytes of the shell's output to buffer `a`, whole UTF-8 characters
/// only; value = bytes, 0 if none wait. 3 bind (`READ`): raise bits `b` in
/// notification `a` (`SEND`) when output arrives or the shell has ended,
/// at once if so already; both 0 remove it. 4 size (`WRITE`, ABI 0.52): the
/// window has `a` columns and `b` rows (1 to 65535). Input and output answer
/// `PEER_DEAD` once the shell has ended (output only after it is drained).
pub fn sys_host(handle: u64, op: u64, a: u64, b: u64) -> (u64, u64) {
    let need = if matches!(op, HOST_INPUT | HOST_SIZE) { rights::WRITE } else { rights::READ };
    if !matches!(op, HOST_INPUT | HOST_OUTPUT | HOST_BIND | HOST_SIZE) {
        return (INVALID_ARGUMENT, 0);
    }
    let h = match host(handle, need) {
        Ok(h) => h,
        Err(e) => return (e, 0),
    };
    let t = h.terminal();
    let Some(p) = crate::sched::current_process() else { return (INVALID_ARGUMENT, 0) };
    match op {
        HOST_INPUT => {
            let Ok(n @ 1..=READ_MAX) = usize::try_from(b) else { return (INVALID_ARGUMENT, 0) };
            let mut raw = [[0u8; 4]; READ_MAX];
            if p.space().copy_from_user(a, raw[..n].as_flattened_mut()).is_err() {
                return (INVALID_ARGUMENT, 0);
            }
            let mut keys = [0u32; READ_MAX];
            for (k, b) in keys.iter_mut().zip(&raw) {
                *k = u32::from_le_bytes(*b);
            }
            match t.host_push(&keys[..n]) {
                Ok(n) => (OK, n as u64),
                Err(e) => (e, 0),
            }
        }
        HOST_SIZE => {
            let (Ok(columns @ 1..), Ok(rows @ 1..)) = (u16::try_from(a), u16::try_from(b)) else {
                return (INVALID_ARGUMENT, 0);
            };
            match t.pty_resize(columns, rows) {
                Ok(()) => (OK, 0),
                Err(e) => (e, 0),
            }
        }
        HOST_OUTPUT => {
            let Ok(n @ 1..=WRITE_MAX) = usize::try_from(b) else { return (INVALID_ARGUMENT, 0) };
            let mut buf = Vec::new();
            if buf.try_reserve_exact(n).is_err() {
                return (NO_MEMORY, 0);
            }
            buf.resize(n, 0u8);
            // Check the whole buffer first, so no output is lost to a bad
            // pointer.
            if p.space().copy_to_user(a, &buf).is_err() {
                return (INVALID_ARGUMENT, 0);
            }
            match t.pty_read(&mut buf) {
                Ok(got) => match p.space().copy_to_user(a, &buf[..got]) {
                    Ok(()) => (OK, got as u64),
                    Err(_) => (INVALID_ARGUMENT, 0),
                },
                Err(e) => (e, 0),
            }
        }
        _ => {
            if (a == 0) != (b == 0) {
                return (INVALID_ARGUMENT, 0);
            }
            let binding = if a == 0 {
                None
            } else {
                let Ok(nh) = u32::try_from(a) else { return (INVALID_HANDLE, 0) };
                match p.caps().object(nh, rights::SEND) {
                    Ok(Object::Notification(n)) => Some((n, b)),
                    Ok(_) => return (CAP_DENIED, 0),
                    Err(e) => return (crate::ipc::cap_code(e), 0),
                }
            };
            match t.pty_bind(binding) {
                Ok(()) => (OK, 0),
                Err(e) => (e, 0),
            }
        }
    }
}

/// Pseudo-console checks without a shell, for `test=user_shell`: keys
/// are checked and bounded, output is read in whole characters, a waiting
/// binding is raised at once, and the window's hangup is final.
#[cfg(feature = "test-cases")]
pub fn test_pty_unit() -> bool {
    let Some((t, host)) = Terminal::create_pty() else { return false };
    let mut ok = t.is_pty() && !Terminal::create().is_some_and(|c| c.is_pty());
    for wrong in [KEY_BASE, KEY_DELETE + 1, KEY_CTRL, KEY_CTRL + 3, KEY_CTRL + 27, u32::MAX] {
        ok &= t.host_push(&[wrong]) == Err(INVALID_ARGUMENT);
    }
    ok &= encode(Key::Ctrl('a')) == Some(KEY_CTRL + 1) && valid_key(KEY_CTRL + 1) && valid_key(KEY_CTRL + 26);
    ok &= t.host_push(&[0x07]) == Err(INVALID_ARGUMENT) && t.host_push(&[0xD800]) == Err(INVALID_ARGUMENT);
    ok &= t.host_push(&['a' as u32, KEY_CTRL_D]) == Ok(2) && t.pending() == 2;
    let mut keys = [0u32; 4];
    ok &= t.read(&mut keys) == 2 && keys[..2] == ['a' as u32, KEY_CTRL_D];
    let full = [u32::from(b'x'); READ_MAX];
    let mut typed = 0usize;
    while let Ok(n) = t.host_push(&full) {
        typed = typed.saturating_add(n);
    }
    ok &= typed == QUEUE_KEYS && t.host_push(&full) == Err(WOULD_BLOCK);
    // "a" then a two-byte character: a 2-byte read stops before it.
    ok &= t.pty_write("a\u{e5}b");
    let mut out = [0u8; 2];
    ok &= t.pty_read(&mut out) == Ok(1) && out[0] == b'a';
    ok &= t.pty_read(&mut out) == Ok(2) && &out == "\u{e5}".as_bytes();
    ok &= t.pty_read(&mut out) == Ok(1) && t.pty_read(&mut out) == Ok(0);
    // Fill the output exactly, wrapping inside a character, and read it back.
    let part = "\u{e5}".repeat(32);
    for _ in 0..OUTPUT_MAX / 64 {
        ok &= t.pty_write(&part);
    }
    let (mut chunk, mut left) = ([0u8; 63], OUTPUT_MAX);
    while let Ok(n @ 1..) = t.pty_read(&mut chunk) {
        ok &= core::str::from_utf8(&chunk[..n]).is_ok_and(|s| s.chars().all(|c| c == '\u{e5}'));
        left = left.saturating_sub(n);
    }
    ok &= left == 0;
    // The screen's console has none of this.
    let screen = Terminal::create();
    ok &= t.size() == 0 && t.pty_resize(80, 24).is_ok() && t.size() == 80 << 32 | 24;
    ok &= screen.as_ref().is_some_and(|c| c.pty_resize(1, 1) == Err(CAP_DENIED) && c.size() != 0);
    ok &= screen.as_ref().is_some_and(|c| !c.pty_write("x") && c.pty_read(&mut out) == Err(CAP_DENIED));
    // A binding with output waiting is raised at once.
    if let Some(n) = Notification::create() {
        ok &= t.pty_write("z");
        ok &= t.pty_bind(Some((n.clone(), 4))).is_ok() && n.take_bits() & 4 != 0;
        ok &= t.pty_bind(None).is_ok();
    } else {
        ok = false;
    }
    // Hangup: writes are dropped at once instead of waiting.
    drop(host);
    let big = [b'y'; OUTPUT_MAX];
    ok &= t.pty_write(core::str::from_utf8(&big).unwrap_or("")) && t.pty_write("more");
    ok
}
