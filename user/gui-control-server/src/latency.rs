// SPDX-License-Identifier: MIT OR Apache-2.0
//! The typing meter of the `test-latency` image: how long a key press takes
//! until the frame it changed is on the screen, split into stages. The
//! compositor sees every stage, so the app needs no change. It keeps times
//! only, never which key it was.

/// Keys the table covers: the newest ones.
const KEYS: usize = 50;
/// A key that changed nothing on screen (Shift, an ignored key) stops
/// counting after this long, so the next one starts afresh.
const GIVE_UP_NS: u64 = 2_000_000_000;

pub const STAGES: [&str; 6] = [
    "kernel queue to desktop",
    "until the app has the key",
    "app and shell, new frame",
    "copy the frame",
    "draw it on the screen",
    "TOTAL",
];

#[derive(Clone, Copy)]
struct Key {
    /// When the kernel queued it, when the compositor read it, and when the
    /// app took it.
    pushed: u64,
    seen: u64,
    taken: Option<u64>,
    /// When the newest frame since then arrived and was copied.
    submitted: Option<u64>,
    copied: u64,
    /// Time the meter itself used, left out of the result.
    own: u64,
}

pub struct Meter {
    key: Option<Key>,
    /// Microseconds per stage.
    samples: [[u32; STAGES.len()]; KEYS],
    count: usize,
}

impl Meter {
    pub const fn new() -> Self {
        Self {
            key: None,
            samples: [[0; STAGES.len()]; KEYS],
            count: 0,
        }
    }

    /// A key press the compositor just read, stamped `pushed` by the kernel
    /// (whole milliseconds). Presses behind it wait their turn uncounted.
    pub fn pressed(&mut self, pushed: u64, now: u64) {
        if self
            .key
            .is_none_or(|key| now.saturating_sub(key.seen) > GIVE_UP_NS)
        {
            self.key = Some(Key {
                pushed: pushed.min(now),
                seen: now,
                taken: None,
                submitted: None,
                copied: 0,
                own: 0,
            });
        }
    }

    pub fn taken(&mut self, now: u64) {
        if let Some(key) = &mut self.key {
            key.taken.get_or_insert(now);
        }
    }

    pub fn submitted(&mut self, now: u64) {
        if let Some(key) = self.key.as_mut().filter(|key| key.taken.is_some()) {
            key.submitted = Some(now);
        }
    }

    pub fn copied(&mut self, now: u64) {
        if let Some(key) = &mut self.key {
            key.copied = now;
        }
    }

    /// Whether a frame that arrives now can be the answer to a key.
    pub fn waiting(&self) -> bool {
        self.key.is_some_and(|key| key.submitted.is_some())
    }

    /// The frame shows the same pixels as before: not the answer. Its
    /// comparison took `own`.
    pub fn compared(&mut self, same: bool, own: u64) {
        if let Some(key) = &mut self.key {
            key.own += own;
            if same {
                key.submitted = None;
            }
        }
    }

    /// The frame is on the screen. True if it answered a key.
    pub fn shown(&mut self, now: u64) -> bool {
        let Some(Key {
            pushed,
            seen,
            taken: Some(taken),
            submitted: Some(submitted),
            copied,
            own,
        }) = self.key
        else {
            return false;
        };
        self.key = None;
        let now = now.saturating_sub(own);
        let us = |from: u64, to: u64| {
            u32::try_from(to.saturating_sub(from) / 1000).unwrap_or(u32::MAX)
        };
        self.samples[self.count % KEYS] = [
            us(pushed, seen),
            us(seen, taken),
            us(taken, submitted),
            us(submitted, copied),
            us(copied, now),
            us(pushed, now),
        ];
        self.count += 1;
        true
    }

    pub fn count(&self) -> usize {
        self.count.min(KEYS)
    }

    /// Mean and largest time of a stage over the covered keys, in
    /// microseconds.
    pub fn stage(&self, stage: usize) -> (u32, u32) {
        let covered = &self.samples[..self.count()];
        let sum: u64 = covered.iter().map(|s| u64::from(s[stage])).sum();
        let mean = sum.checked_div(covered.len() as u64).unwrap_or(0) as u32;
        (mean, covered.iter().map(|s| s[stage]).max().unwrap_or(0))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const MS: u64 = 1_000_000;

    #[test]
    fn splits_a_key_into_stages_and_skips_unchanged_frames() {
        let mut meter = Meter::new();
        assert!(!meter.shown(1));
        meter.pressed(10 * MS, 11 * MS);
        // A second key while the first is under way is not mixed in.
        meter.pressed(12 * MS, 12 * MS);
        meter.submitted(13 * MS);
        assert!(!meter.waiting(), "a frame before the app took the key");
        meter.taken(15 * MS);
        meter.submitted(16 * MS);
        meter.copied(17 * MS);
        meter.compared(true, MS);
        assert!(!meter.shown(18 * MS), "the frame changed nothing");
        meter.submitted(20 * MS);
        meter.copied(22 * MS);
        meter.compared(false, 2 * MS);
        assert!(meter.shown(30 * MS));
        let stages: [u32; 6] = core::array::from_fn(|i| meter.stage(i).0);
        assert_eq!(stages, [1000, 4000, 5000, 2000, 5000, 17_000]);
        assert!(!meter.shown(31 * MS));
    }

    #[test]
    fn covers_the_newest_keys_and_gives_up_on_silent_ones() {
        let mut meter = Meter::new();
        for n in 1..=60u64 {
            let start = n * 100 * MS;
            meter.pressed(start, start);
            meter.taken(start);
            meter.submitted(start);
            meter.copied(start);
            assert!(meter.shown(start + n * MS));
        }
        assert_eq!(meter.count(), KEYS);
        assert_eq!(meter.stage(5), (35_500, 60_000));
        // Shift alone never draws; the letter later counts from its own press.
        meter.pressed(10_000 * MS, 10_000 * MS);
        meter.pressed(13_000 * MS, 13_000 * MS);
        meter.taken(13_000 * MS);
        meter.submitted(13_000 * MS);
        meter.copied(13_000 * MS);
        assert!(meter.shown(13_005 * MS));
        assert_eq!(meter.stage(5).1, 60_000);
    }
}
