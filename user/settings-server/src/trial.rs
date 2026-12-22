// SPDX-License-Identifier: MIT OR Apache-2.0
//! The look on trial (ADR-0043). It lies over the saved settings in memory and
//! is never written to disk, so the end of the timer, a crash or a restart all
//! bring the saved look back.
#![forbid(unsafe_code)]

use toren_settings::{Key, MAX_BATCH, TRIAL_NS, Value, Values};

#[derive(Clone, Copy)]
pub struct Trial {
    /// Only the theme keys count.
    look: Values,
    until: u64,
}

impl Trial {
    pub fn new(look: Values, now: u64) -> Self {
        Self {
            look,
            until: now.saturating_add(TRIAL_NS).min(u64::MAX - 1),
        }
    }

    pub fn until(&self) -> u64 {
        self.until
    }

    pub fn over(&self, now: u64) -> bool {
        now >= self.until
    }

    /// `saved` with the look on trial over it.
    pub fn over_saved(&self, saved: &Values) -> Values {
        let mut shown = *saved;
        for value in self.look.into_iter().filter(|v| v.key().is_theme()) {
            shown[value.key() as usize] = value;
        }
        shown
    }

    /// The writes that keep it, `count` of them.
    pub fn changes(&self) -> ([Value; MAX_BATCH], usize) {
        let mut changes = [Key::Theme.default_value(); MAX_BATCH];
        let mut count = 0;
        for value in self.look.into_iter().filter(|v| v.key().is_theme()) {
            changes[count] = value;
            count += 1;
        }
        (changes, count)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use toren_settings::{Theme, defaults};

    #[test]
    fn a_trial_covers_only_the_look_and_ends_by_itself() {
        let mut saved = defaults();
        saved[Key::RepeatDelay as usize] = Key::RepeatDelay.parse("300").unwrap();
        let mut look = defaults();
        look[Key::Theme as usize] = Value::Theme(Theme::Day);
        look[Key::CornerRadius as usize] = Key::CornerRadius.parse("0").unwrap();
        let trial = Trial::new(look, 1_000);
        let shown = trial.over_saved(&saved);
        for key in Key::ALL {
            let from = if key.is_theme() { &look } else { &saved };
            assert_eq!(shown[key as usize], from[key as usize], "{key:?}");
        }
        assert_eq!(trial.until(), 1_000 + TRIAL_NS);
        assert!(!trial.over(1_000 + TRIAL_NS - 1));
        assert!(trial.over(1_000 + TRIAL_NS));
        let (changes, count) = trial.changes();
        assert_eq!(count, Key::ALL.iter().filter(|k| k.is_theme()).count());
        assert!(
            changes[..count]
                .iter()
                .all(|v| look[v.key() as usize] == *v)
        );
    }
}
