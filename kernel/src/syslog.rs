// SPDX-License-Identifier: MIT OR Apache-2.0
//! The system log (ADR-0046): the text lines of the kernel, the drivers and the system services,
//! with time and program, so they can be read on the desktop too (`log system`, `sys_info`
//! kind 14).
//!
//! What never gets here: other programs' output, what the shell shows, and what is typed. A
//! service's panic message can quote its data, so [`program_panicked`] logs only the place.

pub mod ring;

use crate::sync::Mutex;
use alloc::vec::Vec;
use core::fmt;
use core::sync::atomic::{AtomicU64, Ordering};
use ring::{Line, Origin, Ring};

/// The programs whose `debug_write` lines are kept: drivers and system services, by boot module.
/// Only the kernel starts a process under such a name (`process_spawn` calls every child
/// `spawned`), and it takes the program from the boot module with that name.
///
/// Not here, since what they write is meant for the user or can be secret: `shell`, `installer`
/// (recovery key), `unlock`, `tfs-client`, `fsread`, `terminal` and the apps.
const SOURCES: [&str; 16] = [
    "acpi-server",
    "ahci-driver",
    "gui-control-server",
    "i2c-hid-driver",
    "image-decoder",
    "net-service",
    "nvme-driver",
    "part-server",
    "powerbox",
    "settings-server",
    "tfs-server",
    "theme-importer",
    "theme-reader",
    "virtio-blk-driver",
    "vm-host",
    "xhci-driver",
];

/// About 800 lines. On the heap, so it is not part of the kernel image.
const BYTES: usize = 64 * 1024;
/// Until the heap exists.
const EARLY_BYTES: usize = 1024;

struct Log {
    ring: Ring,
    early: [u8; EARLY_BYTES],
    /// Empty until [`init`].
    heap: Vec<u8>,
}

impl Log {
    fn parts(&mut self) -> (&mut Ring, &mut [u8]) {
        let buf = if self.heap.is_empty() { &mut self.early[..] } else { &mut self.heap[..] };
        (&mut self.ring, buf)
    }
}

static LOG: Mutex<Log> = Mutex::new(Log { ring: Ring::new(), early: [0; EARLY_BYTES], heap: Vec::new() });
/// Writes that found the log busy too long.
static DROPPED: AtomicU64 = AtomicU64::new(0);

/// Move to the large buffer. Without memory for it the small one stays.
pub fn init() {
    let mut heap = Vec::new();
    if heap.try_reserve_exact(BYTES).is_err() {
        crate::println!("System log: no memory, only the latest lines are kept");
        return;
    }
    heap.resize(BYTES, 0);
    let mut log = LOG.lock();
    // The early buffer's records keep their places if they do not wrap; so write them again.
    let mut ring = Ring::new();
    let Log { ring: old, early, heap: to } = &mut *log;
    old.read(&early[..], 0, &mut |line| {
        let from = Origin { time_ms: line.time_ms, pid: line.pid, source: line.source() };
        ring.write(&mut heap, from, line.text());
        ring.write(&mut heap, from, "\n");
    });
    *old = ring;
    *to = heap;
}

/// Run `f` on the log. Never waits for long: the CPU that holds the lock can be the one that is
/// here again because of a fault.
fn with(f: impl FnOnce(&mut Ring, &mut [u8])) {
    for _ in 0..10_000 {
        if let Some(mut log) = LOG.try_lock() {
            let (ring, buf) = log.parts();
            f(ring, buf);
            return;
        }
        core::hint::spin_loop();
    }
    DROPPED.fetch_add(1, Ordering::Relaxed);
}

/// What the kernel prints (`print!`).
pub fn kernel(args: fmt::Arguments) {
    struct Out<'a>(&'a mut Ring, &'a mut [u8], u64);
    impl fmt::Write for Out<'_> {
        fn write_str(&mut self, s: &str) -> fmt::Result {
            self.0.write(self.1, Origin { time_ms: self.2, pid: 0, source: "kernel" }, s);
            Ok(())
        }
    }
    let now = crate::time::uptime_ms();
    with(|ring, buf| {
        let _ = fmt::Write::write_fmt(&mut Out(ring, buf, now), args);
    });
}

/// `text` that process `pid`, started as `name`, wrote with `debug_write`.
pub fn program(pid: u64, name: &str, text: &str) {
    if SOURCES.contains(&name) && !text.starts_with("panicked") {
        let from = Origin { time_ms: crate::time::uptime_ms(), pid: pid as u32, source: name };
        with(|ring, buf| ring.write(buf, from, text));
    }
}

/// The exit code of a program that panicked (`libtoren::PANIC_EXIT_CODE`).
pub const PANIC_EXIT_CODE: u32 = 101;
/// The longest file path read from a program that panicked.
const MAX_PATH: usize = 256;

/// The current process ends with [`PANIC_EXIT_CODE`]: an event and a line here. `exit` can carry
/// where it was (ABI 0.54): the address and length of the source file's path, and the line. A
/// program can write anything there, so only printable ASCII is taken, and only the file's name.
pub fn program_panicked(path: u64, len: u64, line: u64) {
    use crate::event::{Event, EventId, Key, Severity};
    let Some(p) = crate::sched::current_process() else { return };
    let mut bytes = [0u8; MAX_PATH];
    let file = usize::try_from(len)
        .ok()
        .filter(|&len| len != 0)
        .and_then(|len| bytes.get_mut(..len))
        .filter(|to| crate::mm::addrspace::user_range_end(path, to.len() as u64).is_some())
        .and_then(|to| {
            p.space().copy_from_user(path, to).ok()?;
            file_name(to)
        });
    let mut ev = Event::new(EventId::ProgramPanicked, Severity::Warning).with(Key::Pid, p.id).with(Key::Program, p.name());
    if let Some(file) = file {
        ev = ev.with(Key::File, file).with(Key::Line, line);
    }
    ev.emit();
    match file {
        Some(file) => kernel(format_args!("Process {} ({}) panicked at {file}:{line}\n", p.id, p.name())),
        None => kernel(format_args!("Process {} ({}) panicked\n", p.id, p.name())),
    }
}

fn file_name(path: &[u8]) -> Option<&str> {
    let name = path.rsplit(|b| matches!(b, b'/' | b'\\')).next()?;
    let ok = !name.is_empty() && name.iter().all(|b| b.is_ascii_graphic());
    ok.then(|| core::str::from_utf8(name).ok()).flatten()
}

/// Every line from number `seq` on, oldest first, under the log's lock: `f` must not print or
/// allocate. Returns how many lines were ever written, and how many writes were lost.
pub fn read(seq: u64, f: &mut dyn FnMut(&Line)) -> (u64, u64) {
    let mut log = LOG.lock();
    let (ring, buf) = log.parts();
    ring.read(buf, seq, f);
    (ring.bounds().1.saturating_sub(1), DROPPED.load(Ordering::Relaxed))
}

#[cfg(feature = "selftest")]
pub fn test() -> bool {
    let next = || read(u64::MAX, &mut |_| {}).0.saturating_add(1);
    let from = next();
    // Neither a program outside the list nor a service's panic message gets in.
    program(9, "shell", "syslog-test secret\n");
    program(9, "spawned", "syslog-test secret\n");
    program(9, "tfs-server", "panicked at a.rs:1:1: syslog-test secret\n");
    // The line break first: the kernel's last line may not have ended.
    kernel(format_args!("\nsyslog-test {}", 1));
    kernel(format_args!("23\n"));
    program(9, "ahci-driver", "syslog-test serial=\"secret\"\n");
    let (mut good, mut secret) = (0, false);
    read(from, &mut |line| {
        good += match (line.pid, line.source(), line.text()) {
            (0, "kernel", "syslog-test 123") => 1,
            (9, "ahci-driver", "syslog-test serial=\"(hidden)\"") => 2,
            _ => 0,
        };
        secret |= line.text().contains("secret");
    });
    let names = file_name(b"/home/x/src/main.rs") == Some("main.rs")
        && file_name(b"a\\b.rs") == Some("b.rs")
        && file_name(b"dir/").is_none()
        && file_name(b"\x1b[2Jx").is_none()
        && file_name(b"").is_none();
    let ok = good == 3 && !secret && names && !LOG.lock().heap.is_empty();
    if !ok {
        crate::test::line(format_args!("system_log good={good} secret={secret} names={names}"));
    }
    ok
}
