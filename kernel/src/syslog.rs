// SPDX-License-Identifier: MIT OR Apache-2.0
//! The system log (ADR-0046): the text lines of the kernel, the drivers and the system services,
//! with time and program, so they can be read on the desktop too (`log system`, `sys_info`
//! kind 14). And the hardware log, which can be turned off (`log hw`, kind 15): what the kernel
//! ([`hwlog!`](crate::hwlog)) and the drivers (`hw_log`) do with the hardware, step by step.
//!
//! What never gets here: other programs' output, what the shell shows, and what is typed. A
//! service's panic message can quote its data, so [`program_panicked`] logs only the place.

pub mod ring;

use crate::sync::Mutex;
use alloc::vec::Vec;
use core::fmt;
use core::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use ring::{Line, Origin, Ring};

/// The programs whose `debug_write` and `hw_log` lines are kept: drivers and system services, by boot module.
/// Only the kernel starts a process under such a name (`process_spawn` calls every child
/// `spawned`), and it takes the program from the boot module with that name.
///
/// Not here, since what they write is meant for the user or can be secret: `shell`, `installer`
/// (recovery key), `unlock`, `tfs-client`, `fsread`, `terminal` and the apps.
const SOURCES: [&str; 20] = [
    "acpi-server",
    "ahci-driver",
    "gem-driver",
    "gui-control-server",
    "i2c-hid-driver",
    "image-decoder",
    "net-service",
    "nvme-driver",
    "part-server",
    "powerbox",
    "sdhci-driver",
    "settings-server",
    "sound-service",
    "swap-service",
    "tfs-server",
    "theme-importer",
    "theme-reader",
    "virtio-blk-driver",
    "vm-host",
    "xhci-driver",
];

/// About 800 lines. On the heap, so it is not part of the kernel image.
const SYSTEM_BYTES: usize = 64 * 1024;
/// About 1300 lines. A quarter of each buffer is for the first lines, which stay ([`ring`]).
const HARDWARE_BYTES: usize = 128 * 1024;
pub struct Log {
    lines: Mutex<Lines>,
    /// Writes that found the log busy too long.
    dropped: AtomicU64,
}

struct Lines {
    ring: Ring,
    /// Empty until there is memory for it: nothing is kept before that.
    buf: Vec<u8>,
}

pub static SYSTEM: Log = Log::new();
pub static HARDWARE: Log = Log::new();

impl Log {
    const fn new() -> Log {
        Log { lines: Mutex::new(Lines { ring: Ring::new(), buf: Vec::new() }), dropped: AtomicU64::new(0) }
    }

    /// Get the buffer, unless there is one. False: no memory.
    fn start(&self, bytes: usize) -> bool {
        let mut buf = Vec::new();
        if self.lines.lock().buf.is_empty() {
            if buf.try_reserve_exact(bytes).is_err() {
                return false;
            }
            buf.resize(bytes, 0);
            let mut lines = self.lines.lock();
            if lines.buf.is_empty() {
                core::mem::swap(&mut lines.buf, &mut buf);
            }
        }
        true
    }

    /// Add `args`. Never waits for long: the CPU that holds the lock can be the one that is here
    /// again because of a fault.
    #[inline(never)]
    fn write(&self, pid: u64, source: &str, args: fmt::Arguments) {
        struct Out<'a>(&'a mut Lines, Origin<'a>);
        impl fmt::Write for Out<'_> {
            fn write_str(&mut self, s: &str) -> fmt::Result {
                self.0.ring.write(&mut self.0.buf, self.1, s);
                Ok(())
            }
        }
        let from = Origin { time_ms: crate::time::uptime_ms(), pid: pid as u32, source };
        for _ in 0..10_000 {
            if let Some(mut lines) = self.lines.try_lock() {
                let _ = fmt::Write::write_fmt(&mut Out(&mut lines, from), args);
                return;
            }
            core::hint::spin_loop();
        }
        self.dropped.fetch_add(1, Ordering::Relaxed);
    }

    /// Every line from number `seq` on, oldest first, under the log's lock: `f` must not print or
    /// allocate. Returns how many lines were ever written, and how many writes were lost.
    pub fn read(&self, seq: u64, f: &mut dyn FnMut(&Line)) -> (u64, u64) {
        let lines = self.lines.lock();
        lines.ring.read(&lines.buf, seq, f);
        (lines.ring.next().saturating_sub(1), self.dropped.load(Ordering::Relaxed))
    }
}

/// Start the system log, as soon as there is a heap: before the kernel's first line.
pub fn init() {
    if !SYSTEM.start(SYSTEM_BYTES) {
        crate::println!("System log: no memory, no lines are kept");
    }
}

/// What the kernel prints (`print!`).
pub fn kernel(args: fmt::Arguments) {
    SYSTEM.write(0, "kernel", args);
}

/// Whether the boot module `name` is a driver or a system service.
pub fn is_service(name: &str) -> bool {
    SOURCES.contains(&name)
}

/// `text` that process `pid`, started as `name`, wrote with `debug_write`.
pub fn program(pid: u64, name: &str, text: &str) {
    if is_service(name) && !text.starts_with("panicked") {
        SYSTEM.write(pid, name, format_args!("{text}"));
    }
}

/// Whether the hardware log is on.
static HARDWARE_ON: AtomicBool = AtomicBool::new(false);
/// Whether its lines go on the screen too: the boot entry, for a machine without a working
/// keyboard to ask for the log.
static HARDWARE_SHOWN: AtomicBool = AtomicBool::new(false);

/// Add one step to the hardware log, if it is on: a line for `log hw`. The arguments are not
/// even evaluated while it is off. Never data that passes through a device, keys or serial
/// numbers (ADR-0046 section 2).
#[macro_export]
macro_rules! hwlog {
    ($($arg:tt)*) => {
        if $crate::syslog::hardware_on() {
            $crate::syslog::hardware(0, "kernel", format_args!($($arg)*));
        }
    };
}

pub fn hardware_on() -> bool {
    HARDWARE_ON.load(Ordering::Relaxed)
}

/// Turn the hardware log on or off. What it holds stays. False: no memory for it.
pub fn turn_hardware(on: bool) -> bool {
    if on && !HARDWARE.start(HARDWARE_BYTES) {
        return false;
    }
    if HARDWARE_ON.swap(on, Ordering::Relaxed) != on {
        let state = if on { "on" } else { "off" };
        hardware(0, "kernel", format_args!("hardware log {state}"));
    }
    true
}

/// Whether the user's saved choice (`system.hardware_log`) is still to be applied. The first
/// program that can read it does that, once per boot: a shell or the log worker.
static CHOICE_WAITS: AtomicBool = AtomicBool::new(false);

pub fn choice_waits() -> bool {
    CHOICE_WAITS.load(Ordering::Relaxed)
}

/// True for the caller that is to apply the saved choice.
pub fn take_choice() -> bool {
    CHOICE_WAITS.swap(false, Ordering::Relaxed)
}

/// On from the start, for as long as Toren is in development: to be decided again before 1.0
/// (ADR-0046). `shown`: on the screen too (`hwlog` on the boot line), whatever the saved choice is.
pub fn start_hardware(shown: bool) {
    CHOICE_WAITS.store(!shown, Ordering::Relaxed);
    HARDWARE_SHOWN.store(shown, Ordering::Relaxed);
    if !turn_hardware(true) {
        crate::println!("Hardware log: no memory");
    }
}

/// One line in the hardware log. The kernel's own go through [`hwlog!`](crate::hwlog).
#[cold]
#[inline(never)]
pub fn hardware(pid: u64, source: &str, args: fmt::Arguments) {
    HARDWARE.write(pid, source, format_args!("{args}\n"));
    if HARDWARE_SHOWN.load(Ordering::Relaxed) {
        let ms = crate::time::uptime_ms();
        crate::console::print_unlogged(format_args!("hw {}.{:03} {source}: {args}\n", ms / 1000, ms % 1000));
    }
}

/// A driver or a service ended by itself or by a fault.
pub fn program_ended(p: &crate::process::Process, status: crate::process::ExitStatus) {
    if hardware_on() && is_service(p.name()) {
        hardware(p.id, p.name(), format_args!("ended: {status:?}"));
    }
}

/// `hw_log(0, buf, len)`: one step of a driver. Value: whether the log is on, so a driver asks
/// with `len` 0 and formats nothing while it is off.
pub fn hardware_step(p: &crate::process::Process, buf: u64, len: u64) -> (u64, u64) {
    use crate::syscall::{INVALID_ARGUMENT, OK};
    let mut bytes = [0u8; ring::MAX_TEXT];
    let Some(to) = usize::try_from(len).ok().and_then(|len| bytes.get_mut(..len)) else { return (INVALID_ARGUMENT, 0) };
    let on = hardware_on() && is_service(p.name());
    if on && !to.is_empty() {
        if crate::mm::addrspace::user_range_end(buf, len).is_none() || p.space().copy_from_user(buf, to).is_err() {
            return (INVALID_ARGUMENT, 0);
        }
        // The screen takes no control characters from a program.
        let text = core::str::from_utf8(to).ok().filter(|text| !text.contains(char::is_control));
        let Some(text) = text else { return (INVALID_ARGUMENT, 0) };
        hardware(p.id, p.name(), format_args!("{text}"));
    }
    (OK, u64::from(on))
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

#[cfg(feature = "selftest")]
pub fn test() -> bool {
    let from = SYSTEM.read(u64::MAX, &mut |_| {}).0.saturating_add(1);
    // Neither a program outside the list nor a service's panic message gets in.
    program(9, "shell", "syslog-test secret\n");
    program(9, "spawned", "syslog-test secret\n");
    program(9, "tfs-server", "panicked at a.rs:1:1: syslog-test secret\n");
    // The line break first: the kernel's last line may not have ended.
    kernel(format_args!("\nsyslog-test {}", 1));
    kernel(format_args!("23\n"));
    program(9, "ahci-driver", "syslog-test serial=\"secret\"\n");
    let (mut good, mut secret) = (0, false);
    SYSTEM.read(from, &mut |line| {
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
    let ok = good == 3 && !secret && names;
    if !ok {
        crate::test::line(format_args!("system_log good={good} secret={secret} names={names}"));
    }
    ok
}
