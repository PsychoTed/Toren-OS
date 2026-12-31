//! Power-off and restart (issue #348).
//!
//! The order matters: first the file service stops taking requests and
//! answers the one it is working on (every answered write is committed and
//! flushed), then every user-space driver's device is stopped so no DMA is
//! in flight and, on Intel Panther Point and Lynx Point, the USB ports go
//! back to EHCI (DOS-124), and only then is the power cut or the machine
//! reset (ACPI first, `arch::poweroff` and `arch::reboot`).
//!
//! Callers: the shell's `shutdown` and `reboot`, and the `power` syscall
//! (ABI 0.24) with a `power` capability. The kernel gives that capability
//! only to the desktop compositor (its Apps menu and the SAK view of
//! ADR-0025), the user shell, and the installer behind its window, with SEND alone: it cannot be passed on or derived into a
//! transferable copy, and no syscall creates one.

use crate::cap::{Object, Table, rights};
use crate::mm::tryarc::TryArc;
use core::sync::atomic::{AtomicBool, AtomicU64, Ordering};

/// The `power` capability's object: it carries no state, only the right.
pub struct PowerCap {
    /// For `cap list`.
    pub id: u64,
}

static NEXT_ID: AtomicU64 = AtomicU64::new(1);

impl PowerCap {
    pub fn create() -> Option<TryArc<PowerCap>> {
        TryArc::new(PowerCap { id: NEXT_ID.fetch_add(1, Ordering::Relaxed) }).ok()
    }
}

/// The capability's name in the compositor's startup block.
pub const CAP: &str = "power";

/// Whether handle `h` in `t` is a `power` capability with SEND: the
/// syscall's error code otherwise.
pub fn authorized(t: &Table, h: u32) -> Result<(), u64> {
    match t.object(h, rights::SEND) {
        Ok(Object::Power(_)) => Ok(()),
        Ok(_) => Err(crate::syscall::CAP_DENIED),
        Err(e) => Err(crate::ipc::cap_code(e)),
    }
}

/// Run `shutdown(action)` in a kernel thread of its own, so a user caller
/// does not have to be the thread that waits for the file service and the
/// drivers.
pub fn request(action: Action) -> Result<(), ()> {
    if STARTED.load(Ordering::Acquire) {
        return Ok(());
    }
    crate::sched::spawn("power", move || shutdown(action)).map(drop).map_err(drop)
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Action {
    PowerOff,
    Restart,
}

/// The first caller runs the shutdown; a second one waits for the end.
static STARTED: AtomicBool = AtomicBool::new(false);

/// Stop the settings and file services and the drivers, then power off or restart. Must
/// run in a kernel thread that may sleep, with interrupts enabled.
pub fn shutdown(action: Action) -> ! {
    if STARTED.swap(true, Ordering::AcqRel) {
        loop {
            crate::sched::sleep_ms(1000);
        }
    }
    // Settings first: a save in progress still needs the file service.
    crate::settings::stop();
    crate::fs::stop();
    crate::arch::stop_drivers();
    match action {
        Action::PowerOff => crate::arch::poweroff(),
        Action::Restart => crate::arch::reboot(),
    }
}

/// Only a `power` capability with SEND passes `authorized`; other kinds and
/// weaker rights are refused, and a copy without GRANT cannot be detached
/// for transfer.
#[cfg(feature = "selftest")]
pub fn test_power_cap() -> bool {
    let Ok(t) = Table::with_owner(1) else { return false };
    let (Some(cap), Some(other)) = (PowerCap::create(), crate::input::InputSource::create()) else { return false };
    let (Ok(power), Ok(weak), Ok(wrong)) = (
        t.insert_root(Object::Power(cap.clone()), rights::SEND, 0),
        t.insert_root(Object::Power(cap), rights::READ, 0),
        t.insert_root(Object::InputSource(other), rights::SEND, 0),
    ) else {
        return false;
    };
    let ok = authorized(&t, power).is_ok()
        && authorized(&t, weak).is_err()
        && authorized(&t, wrong) == Err(crate::syscall::CAP_DENIED)
        && authorized(&t, power + 1000).is_err()
        && t.detach(&[power]).is_err();
    t.close_all();
    ok
}
