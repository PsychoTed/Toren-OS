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
/// The same, for programs that wait for memory that they were promised (`ask`). 0 again when enough is free (`enough`).
static FOR_STOW: AtomicU64 = AtomicU64::new(0);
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
    WANTED.load(Ordering::Acquire).max(FOR_STOW.load(Ordering::Acquire))
}

/// Nobody waits for memory that was promised any more.
pub(super) fn enough() {
    FOR_STOW.store(0, Ordering::Release);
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

/// Ask who keeps pages to lend to give some back, so that about `pages` are free (`mm::stow`). Whether there is anybody to ask.
pub(super) fn ask(pages: u64) -> bool {
    if KEPT.load(Ordering::Acquire) == 0 {
        return false;
    }
    let Some((notification, bits)) = ASK.lock().clone() else { return false };
    FOR_STOW.store(pages, Ordering::Release);
    notification.raise(bits);
    true
}

/// How much memory a call needs.
#[derive(Clone, Copy)]
pub enum Need {
    /// So many pages of the program's own, and some for page tables.
    Pages(u64),
    /// The same, but they can never be stowed (`mm::stow`).
    Fixed(u64),
    /// It is not known before it is tried, but not more than this: some of a program's pages may already be its own, or never change.
    AtMost(u64),
}

/// What `make` made. If it says that memory is `short`, and what is kept to lend can be enough, it is tried again when that has
/// come back. It is also tried again when there is room on the disk to swap to, and only the free pages were too few for a moment.
/// Only for ordinary programs, and without a lock held. `make` changes nothing when it fails.
pub fn wait_for<T, E>(need: Need, short: impl Fn(&E) -> bool, killed: &dyn Fn() -> bool, mut make: impl FnMut() -> Result<T, E>) -> Result<T, E> {
    let mut made = make();
    if !made.as_ref().is_err_and(&short) {
        return made;
    }
    let until = crate::sched::deadline_after_ms(LONGEST_MS);
    // All pages, if it is known how many, and those of them that have to stay in memory, with as many for tables as can be needed.
    let (all, fixed) = match need {
        Need::Pages(pages) => (Some(pages), pages / 512 + 4),
        Need::Fixed(pages) => (Some(pages), pages.saturating_add(pages / 512 + 4)),
        Need::AtMost(_) => (None, 1),
    };
    let fits = || frame::room_for_fixed(Account::Apps) >= fixed;
    let free = || if let Need::Pages(_) = need { frame::available(Account::Apps) } else { frame::room_for_fixed(Account::Apps) };
    // What was free when it was tried last.
    let mut tried = free();
    let mut asked = false;
    // So often it is tried again although enough pages are free: they may have been too few just then.
    let mut by_chance = 3;
    while made.as_ref().is_err_and(&short) && !killed() {
        let (kept, left) = (KEPT.load(Ordering::Acquire), free());
        let enough = match need {
            Need::Pages(pages) | Need::Fixed(pages) => pages.saturating_add(pages / 512 + 4),
            Need::AtMost(pages) => pages.min(left.saturating_add(kept)),
        };
        // With a disk to swap to there can be memory for it, and only too few free pages until others are stowed.
        let at_once = enough.min(frame::LARGE_PAGE);
        let few = frame::free_now() < frame::wanted_for(Account::Apps, at_once);
        if frame::swaps() && left >= all.unwrap_or(1) && fits() && (few || by_chance > 0) && crate::time::ticks() < until {
            if !few {
                by_chance -= 1;
                crate::sched::sleep_ms(1);
            }
            if !super::stow::room(Account::Apps, at_once) {
                break;
            }
            made = make();
            continue;
        }
        let cannot = all.is_some_and(|pages| left.saturating_add(kept) < pages);
        if kept == 0 || cannot || crate::time::ticks() >= until {
            // Some may have come back since the last time.
            if left > tried {
                made = make();
            }
            break;
        }
        // Again each time, since another that waited may just have ended its own.
        // Who keeps them goes by `frame::spare`, which is more than what can be used for pages that have to stay in memory.
        let missing = enough.saturating_sub(left).max(fixed.saturating_sub(frame::room_for_fixed(Account::Apps)));
        WANTED.fetch_max(enough.max(frame::spare().saturating_add(missing)), Ordering::AcqRel);
        asked = true;
        let ask = ASK.lock().clone();
        if let Some((notification, bits)) = ask {
            notification.raise(bits);
        }
        crate::sched::sleep_ms(1);
        let left = free();
        // To try can take long for a large program, so not after each page that comes back.
        if left >= enough && fits() || matches!(need, Need::AtMost(_)) && left > tried.saturating_add(tried / 2) {
            tried = left;
            made = make();
        }
    }
    if asked {
        WANTED.store(0, Ordering::Release);
    }
    made
}
