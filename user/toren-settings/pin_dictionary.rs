// SPDX-License-Identifier: MIT OR Apache-2.0
use crate::pin_capacity::MAX_PINS;

// Reserve zero for the end of the list. Require room for every digit
// sequence so the order of the installed IDs cannot affect encodability.
pub fn check(ids: &[String]) {
    let fits = u32::try_from(ids.len())
        .ok()
        .and_then(|n| n.checked_add(1))
        .and_then(|base| base.checked_pow(MAX_PINS as u32))
        .is_some();
    assert!(
        fits,
        "{} installed IDs including terminal exceed the dock IPC capacity for {MAX_PINS} pins. Widen settings IPC before adding more apps (GUI-155).",
        ids.len()
    );
}
