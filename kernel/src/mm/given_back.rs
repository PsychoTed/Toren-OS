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

/// How much memory a call needs.
#[derive(Clone, Copy)]
pub enum Need {
    /// So many pages, and some for page tables.
    Pages(u64),
    /// It is not known before it is tried, but not more than this: some of a program's pages may already be its own, or never change.
    AtMost(u64),
}

/// What `make` made. If it says that memory is `short`, and what is kept to lend can be enough, it is tried again when that has
/// come back. Only for ordinary programs, and without a lock held. `make` changes nothing when it fails.
pub fn wait_for<T, E>(need: Need, short: impl Fn(&E) -> bool, killed: &dyn Fn() -> bool, mut make: impl FnMut() -> Result<T, E>) -> Result<T, E> {
    let mut made = make();
    if !made.as_ref().is_err_and(&short) {
        return made;
    }
    let until = crate::sched::deadline_after_ms(LONGEST_MS);
    let free = || frame::available(Account::Apps);
    // What was free when it was tried last.
    let mut tried = free();
    let mut asked = false;
    while made.as_ref().is_err_and(&short) && !killed() {
        let (kept, left) = (KEPT.load(Ordering::Acquire), free());
        let enough = match need {
            // As many pages for tables as `pages` can need.
            Need::Pages(pages) => pages.saturating_add(pages / 512 + 4),
            Need::AtMost(pages) => pages.min(left.saturating_add(kept)),
        };
        let cannot = matches!(need, Need::Pages(pages) if left.saturating_add(kept) < pages);
        if kept == 0 || cannot || crate::time::ticks() >= until {
            // Some may have come back since the last time.
            if left > tried {
                made = make();
            }
            break;
        }
        // Again each time, since another that waited may just have ended its own.
        WANTED.fetch_max(enough, Ordering::AcqRel);
        asked = true;
        let ask = ASK.lock().clone();
        if let Some((notification, bits)) = ask {
            notification.raise(bits);
        }
        crate::sched::sleep_ms(1);
        let left = free();
        // To try can take long for a large program, so not after each page that comes back.
        if left >= enough || matches!(need, Need::AtMost(_)) && left > tried.saturating_add(tried / 2) {
            tried = left;
            made = make();
        }
    }
    if asked {
        WANTED.store(0, Ordering::Release);
    }
    made
}
