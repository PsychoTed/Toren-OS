// SPDX-License-Identifier: MIT OR Apache-2.0
//! What the view behind Ctrl+Alt+Del says when somebody wants less protection (ADR-0028 section 8). The settings
//! service keeps the wish, `unlock_view` takes the password, and `unlock_worker` tells the service that the user
//! allowed it.
#![forbid(unsafe_code)]

use crate::unlock_view::{FAILED, GONE, Needs};
use toren_settings::{Barrier, Branches, Change, NetworkCards, Threads, Value};

pub const TITLE: &str = "trusted-protect-ask";

/// What a change means, on a line of its own. The user allows these and nothing else, so each says all of it.
pub fn line(change: Change) -> &'static str {
    match change.to {
        Value::Threads(Threads::Guard) => "trusted-protect-threads-guard",
        Value::Threads(Threads::One) => "trusted-protect-threads-one",
        Value::Threads(Threads::Apart) => "trusted-protect-threads-apart",
        Value::Threads(Threads::Shared) => "trusted-protect-threads-shared",
        Value::Barrier(Barrier::On) => "trusted-protect-barrier-on",
        Value::Barrier(Barrier::Off) => "trusted-protect-barrier-off",
        Value::Branches(Branches::All) => "trusted-protect-branches-all",
        Value::Branches(Branches::Guard) => "trusted-protect-branches-guard",
        Value::Branches(Branches::Off) => "trusted-protect-branches-off",
        Value::NetworkCards(NetworkCards::All) => "trusted-protect-cards-all",
        Value::NetworkCards(NetworkCards::Shielded) => "trusted-protect-cards-shielded",
        // `Changes` holds nothing else.
        _ => change.to.key().name(),
    }
}

/// Until something went wrong.
pub fn hint(needs: Needs) -> &'static str {
    match needs {
        Needs::Yes => "trusted-protect-confirm",
        Needs::Password => "trusted-protect-password",
        // Never asked for here.
        Needs::Words | Needs::Code => "trusted-protect-words",
    }
}

/// `unlock_view`'s message, where it would speak of Files.
pub fn note(why: &'static str) -> &'static str {
    match why {
        GONE => "trusted-protect-gone",
        FAILED => "trusted-protect-failed",
        other => other,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::secure_places::INSIDE;

    #[test]
    fn every_change_has_a_line_that_fits_the_panel() {
        let mut lines = Vec::new();
        for to in [
            Value::Threads(Threads::Guard),
            Value::Threads(Threads::One),
            Value::Threads(Threads::Apart),
            Value::Threads(Threads::Shared),
            Value::Barrier(Barrier::On),
            Value::Barrier(Barrier::Off),
            Value::Branches(Branches::All),
            Value::Branches(Branches::Guard),
            Value::Branches(Branches::Off),
            Value::NetworkCards(NetworkCards::All),
            Value::NetworkCards(NetworkCards::Shielded),
        ] {
            let id = line(Change { from: to, to });
            assert!(!lines.contains(&id));
            lines.push(id);
        }
        lines.extend([Needs::Yes, Needs::Password, Needs::Words].map(hint));
        lines.push(note(FAILED));
        for id in lines {
            for text in crate::i18n::all(id) {
                assert_ne!(text, id);
                assert!(text.chars().count() as u32 * 8 <= INSIDE, "{text}");
            }
        }
        for id in [TITLE, note(GONE)] {
            for text in crate::i18n::all(id) {
                assert_ne!(text, id);
                let needs = crate::vector::width(text, crate::vector::TITLE);
                assert!(needs <= INSIDE, "{text}");
            }
        }
    }
}
