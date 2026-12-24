// SPDX-License-Identifier: MIT OR Apache-2.0

//! Hardware and firmware data the kernel left out (docs/HARDWARE_PORTABILITY.md,
//! "Never skip silently"). Each place that skips something calls [`note`]: it prints one
//! boot log line and keeps the numbers, which `hwinfo` and the hardware test show as
//! warnings (`sys_info` kind 13).

use crate::sync::Mutex;

/// One kind of skipped data.
#[derive(Clone, Copy)]
pub struct Skipped {
    /// What was skipped, e.g. "ACPI tables". English, like the rest of `hwinfo`.
    pub what: &'static str,
    /// Why, e.g. "limit 32" or "bad checksum".
    pub why: &'static str,
    /// How many (or how many bytes) there were, and how many of them are used.
    pub seen: u64,
    pub used: u64,
}

const MAX: usize = 16;

/// The entries, and how many calls did not fit (shown too: this list follows its own rule).
static LIST: Mutex<([Option<Skipped>; MAX], usize)> = Mutex::new(([None; MAX], 0));

/// Record that only `used` of `seen` are used, and why. Call once per kind of data, with
/// the totals: a second call for the same kind and reason replaces the first. Does nothing when
/// nothing was skipped.
pub fn note(what: &'static str, seen: u64, used: u64, why: &'static str) {
    if used >= seen {
        return;
    }
    crate::println!("Skipped: {what}: {used} of {seen} used ({why})");
    let mut list = LIST.lock();
    let entry = Skipped { what, why, seen, used };
    if let Some(slot) = list.0.iter_mut().find(|slot| slot.is_none_or(|old| old.what == what && old.why == why)) {
        *slot = Some(entry);
    } else {
        list.1 = list.1.saturating_add(1);
    }
}

/// The entries, and the number of calls past [`MAX`].
pub fn list() -> ([Option<Skipped>; MAX], usize) {
    *LIST.lock()
}
