// SPDX-License-Identifier: MIT OR Apache-2.0
//! What is on trial (ADR-0043): a look, or a scale or resolution. It lies over the saved settings in memory and
//! is never written to disk, so the end of the timer, a crash or a restart all
//! bring back what was saved.
#![forbid(unsafe_code)]

use toren_settings::{Key, MAX_BATCH, Running, TRIAL_NS, Tried, Value, Values};

#[derive(Clone, Copy)]
pub struct Trial {
    /// Only the keys that `running.tried` covers count.
    values: Values,
    running: Running,
}

impl Trial {
    pub fn look(look: Values, now: u64) -> Self {
        Self::new(look, Tried::Look, now)
    }

    /// `None` for a setting that cannot be on trial by itself.
    pub fn display(value: Value, now: u64) -> Option<Self> {
        let tried = Tried::of(value.key()).filter(|tried| *tried != Tried::Look)?;
        let mut values = toren_settings::defaults();
        values[value.key() as usize] = value;
        Some(Self::new(values, tried, now))
    }

    fn new(values: Values, tried: Tried, now: u64) -> Self {
        let until = now.saturating_add(TRIAL_NS).min(u64::MAX - 1);
        let running = Running { until, tried };
        Self { values, running }
    }

    pub fn running(&self) -> Running {
        self.running
    }

    fn covered(&self) -> impl Iterator<Item = Value> {
        let tried = self.running.tried;
        self.values
            .into_iter()
            .filter(move |v| tried.covers(v.key()))
    }

    pub fn over(&self, now: u64) -> bool {
        now >= self.running.until
    }

    /// `saved` with what is on trial over it.
    pub fn over_saved(&self, saved: &Values) -> Values {
        let mut shown = *saved;
        for value in self.covered() {
            shown[value.key() as usize] = value;
        }
        shown
    }

    /// The writes that keep it, `count` of them.
    pub fn changes(&self) -> ([Value; MAX_BATCH], usize) {
        let mut changes = [Key::Theme.default_value(); MAX_BATCH];
        let mut count = 0;
        for value in self.covered() {
            changes[count] = value;
            count += 1;
        }
        (changes, count)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use toren_settings::{Resolution, Scale, Theme, defaults};

    #[test]
    fn a_trial_covers_only_the_look_and_ends_by_itself() {
        let mut saved = defaults();
        saved[Key::RepeatDelay as usize] = Key::RepeatDelay.parse("300").unwrap();
        let mut look = defaults();
        look[Key::Theme as usize] = Value::Theme(Theme::Day);
        look[Key::CornerRadius as usize] = Key::CornerRadius.parse("0").unwrap();
        let trial = Trial::look(look, 1_000);
        let shown = trial.over_saved(&saved);
        for key in Key::ALL {
            let from = if key.is_theme() { &look } else { &saved };
            assert_eq!(shown[key as usize], from[key as usize], "{key:?}");
        }
        let until = 1_000 + TRIAL_NS;
        let tried = Tried::Look;
        assert_eq!(trial.running(), Running { until, tried });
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

    #[test]
    fn a_trial_of_the_screen_leaves_everything_else_alone() {
        let mut saved = defaults();
        saved[Key::Theme as usize] = Value::Theme(Theme::Day);
        for value in [
            Value::Scale(Scale::percent(150).unwrap()),
            Value::Resolution(Resolution::percent(50).unwrap()),
        ] {
            let trial = Trial::display(value, 0).unwrap();
            let shown = trial.over_saved(&saved);
            for key in Key::ALL {
                let expected = if key == value.key() {
                    value
                } else {
                    saved[key as usize]
                };
                assert_eq!(shown[key as usize], expected, "{key:?}");
            }
            let (changes, count) = trial.changes();
            assert_eq!(changes[..count], [value]);
        }
        assert!(Trial::display(Value::Theme(Theme::Day), 0).is_none());
        assert!(Trial::display(Value::LayoutLocked(true), 0).is_none());
    }
}
