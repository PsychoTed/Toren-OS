// SPDX-License-Identifier: MIT OR Apache-2.0
//! Memory that ordinary programs wait for while a trusted one keeps pages to lend (`AddressSpace::map_to_lend`, ADR-0066).
//!
//! What `tfs-server` keeps of files is worth less than what a program asks for, and it lets go of the pages when it is asked to.
//! So a program that asks for more than is free does not hear that there is no memory: its call waits until enough has come back.

use super::frame::{self, Account};
use super::tryarc::TryArc;
use crate::ipc::Notification;
use crate::sync::Mutex;
use core::sync::atomic::{AtomicU64, Ordering};

/// The pages that trusted programs keep to lend.
static KEPT: AtomicU64 = AtomicU64::new(0);
/// The most pages that a program waits for. 0: none does.
static WANTED: AtomicU64 = AtomicU64::new(0);
/// Raised when a program begins to wait.
static ASK: Mutex<Option<(TryArc<Notification>, u64)>> = Mutex::new(None);
/// How long a call waits at most, if whoever keeps the pages does not answer.
const LONGEST_MS: u64 = 5_000;

pub(super) fn kept(pages: u64) {
    KEPT.fetch_add(pages, Ordering::AcqRel);
}

pub(super) fn gave_back(pages: u64) {
    KEPT.fetch_sub(pages, Ordering::AcqRel);
}

/// Nobody gets pages to lend unless more than this is left.
pub(super) fn wanted() -> u64 {
    WANTED.load(Ordering::Acquire)
}

/// Whom to ask from now on. The caller checks that it is a trusted program.
pub fn ask_from_now(notification: TryArc<Notification>, bits: u64) {
    let _old = ASK.lock().replace((notification, bits));
}

#[cfg(feature = "selftest")]
pub(super) fn kept_now() -> u64 {
    KEPT.load(Ordering::Acquire)
}

/// For a self-test, which puts back what it gets.
#[cfg(feature = "selftest")]
pub(super) fn ask_instead(ask: Option<(TryArc<Notification>, u64)>) -> Option<(TryArc<Notification>, u64)> {
    core::mem::replace(&mut *ASK.lock(), ask)
}

/// What `make` made. If it says that memory is `short`, and what is kept to lend is enough for its `pages`, it is tried again
/// when that has come back. Only for ordinary programs, and without a lock held.
pub fn wait_for<T, E>(pages: u64, short: impl Fn(&E) -> bool, killed: &dyn Fn() -> bool, mut make: impl FnMut() -> Result<T, E>) -> Result<T, E> {
    let mut made = make();
    if !made.as_ref().is_err_and(&short) {
        return made;
    }
    let until = crate::sched::deadline_after_ms(LONGEST_MS);
    while made.as_ref().is_err_and(&short) && !killed() && crate::time::ticks() < until {
        let kept = KEPT.load(Ordering::Acquire);
        if kept == 0 || frame::available(Account::Apps).saturating_add(kept) < pages {
            break;
        }
        // Again each time, since another that waited may just have ended its own.
        WANTED.fetch_max(pages, Ordering::AcqRel);
        let ask = ASK.lock().clone();
        if let Some((notification, bits)) = ask {
            notification.raise(bits);
        }
        crate::sched::sleep_ms(1);
        if frame::available(Account::Apps) >= pages {
            made = make();
        }
    }
    WANTED.store(0, Ordering::Release);
    made
}
