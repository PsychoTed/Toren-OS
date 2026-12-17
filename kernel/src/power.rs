//! Power-off and restart (issue #348).
//!
//! The order matters: first the file service stops taking requests and
//! answers the one it is working on (every answered write is committed and
//! flushed), then every user-space driver's device is stopped so no DMA is
//! in flight and, on Intel Panther Point and Lynx Point, the USB ports go
//! back to EHCI (DOS-124), and only then is the power cut or the machine
//! reset (ACPI first, `arch::poweroff` and `arch::reboot`).
//!
//! Only kernel code calls this today (the shell's `shutdown` and `reboot`).
//! A user-space caller (the desktop, the SAK view of ADR-0025) will need a
//! power capability.

use core::sync::atomic::{AtomicBool, Ordering};

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Action {
    PowerOff,
    Restart,
}

/// The first caller runs the shutdown; a second one waits for the end.
static STARTED: AtomicBool = AtomicBool::new(false);

/// Stop the file service and the drivers, then power off or restart. Must
/// run in a kernel thread that may sleep, with interrupts enabled.
pub fn shutdown(action: Action) -> ! {
    if STARTED.swap(true, Ordering::AcqRel) {
        loop {
            crate::sched::sleep_ms(1000);
        }
    }
    crate::fs::stop();
    crate::arch::stop_drivers();
    match action {
        Action::PowerOff => crate::arch::poweroff(),
        Action::Restart => crate::arch::reboot(),
    }
}
