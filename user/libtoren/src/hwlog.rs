// SPDX-License-Identifier: MIT OR Apache-2.0
//! The hardware log (syscall 55, ABI 0.55, ADR-0046): a driver tells step by step what it does
//! with its device, but only while the user has the log on. See [`hwlog!`](crate::hwlog).

use crate::{Error, Handle, call};
use core::fmt;
use core::sync::atomic::{AtomicBool, AtomicU64, Ordering::Relaxed};

/// How often [`refresh`] asks the kernel.
const REFRESH_NS: u64 = 250_000_000;
/// The longest line the kernel takes.
const MAX_LINE: usize = 200;

static ON: AtomicBool = AtomicBool::new(false);
/// When the kernel was asked last; 0 = never.
static ASKED: AtomicU64 = AtomicU64::new(0);

/// Add one line, if the log is on: `hwlog!("port {port} reset")`. The arguments are not evaluated
/// while it is off. Never data that passes through the device, what is typed, or serial numbers.
#[macro_export]
macro_rules! hwlog {
    ($($arg:tt)*) => {
        if $crate::hwlog::is_on() {
            $crate::hwlog::write(format_args!($($arg)*));
        }
    };
}

/// Whether the log was on when the kernel was asked last. One load.
pub fn is_on() -> bool {
    ON.load(Relaxed)
}

/// Ask the kernel whether the log is on, at most four times a second. A driver calls it at the
/// start and wherever its main loop has the time (`clock_get`) already.
pub fn refresh(now_ns: u64) {
    let asked = ASKED.load(Relaxed);
    if asked == 0 || now_ns.saturating_sub(asked) >= REFRESH_NS {
        ASKED.store(now_ns.max(1), Relaxed);
        send("");
    }
}

/// Use [`hwlog!`](crate::hwlog), which formats nothing while the log is off.
#[cold]
#[inline(never)]
pub fn write(args: fmt::Arguments<'_>) {
    let mut buf = [0; MAX_LINE];
    let mut out = crate::sys::Bounded::new(&mut buf);
    let _ = fmt::Write::write_fmt(&mut out, args);
    send(out.text());
}

fn send(line: &str) {
    let on = call(55, [0, line.as_ptr() as u64, line.len() as u64, 0, 0, 0]);
    ON.store(on == Ok(1), Relaxed);
}

/// Turn the log on or off. `system` is a system information capability, as for reading it.
pub fn turn(system: Handle, on: bool) -> Result<(), Error> {
    call(55, [1, system.raw().into(), on.into(), 0, 0, 0]).map(|_| ())
}
