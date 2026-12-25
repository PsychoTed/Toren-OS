// SPDX-License-Identifier: MIT OR Apache-2.0
use core::{
    fmt,
    sync::atomic::{AtomicU8, AtomicU32, Ordering::SeqCst},
};

pub(super) const IDS: &[&str] = include!(concat!(env!("OUT_DIR"), "/pin_ids.rs"));
pub const MAX_PINS: usize = 6;
pub(crate) const MAX_TEXT: usize = MAX_PINS * 25 - 1;

/// Local indices only. Both the settings document and IPC use manifest IDs.
/// One byte each: every [`super::Value`] is as large as this one, and batches
/// of them lie on 16 KiB stacks.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Pins([u8; MAX_PINS]);
const _: () = assert!(IDS.len() < 256 && size_of::<super::Value>() <= 12);

impl Pins {
    pub const DEFAULT: Self = Self([1, 0, 0, 0, 0, 0]);
    pub const EMPTY: Self = Self([0; MAX_PINS]);

    pub fn ids(self) -> impl Iterator<Item = &'static str> {
        self.0
            .into_iter()
            .take_while(|&n| n != 0)
            .map(|n| IDS[n as usize - 1])
    }

    pub fn parse(text: &str, stored: bool) -> Option<Self> {
        Self::parse_with(text, stored, IDS)
    }

    fn parse_with(text: &str, stored: bool, installed: &[&str]) -> Option<Self> {
        let mut pins = Self::EMPTY;
        if text.is_empty() {
            return Some(pins);
        }
        if text.len() > MAX_TEXT {
            return None;
        }
        let mut count = 0;
        for (i, id) in text.split(',').enumerate() {
            if i >= MAX_PINS
                || !(1..=24).contains(&id.len())
                || !id
                    .bytes()
                    .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'-')
                || text.split(',').take(i).any(|s| s == id)
            {
                return None;
            }
            let Some(index) = installed.iter().position(|&s| s == id) else {
                if stored {
                    continue;
                }
                return None;
            };
            pins.0[count] = u8::try_from(index + 1).ok()?;
            count += 1;
        }
        Some(pins)
    }
}

impl fmt::Display for Pins {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        for (i, id) in self.ids().enumerate() {
            if i != 0 {
                f.write_str(",")?;
            }
            f.write_str(id)?;
        }
        Ok(())
    }
}

/// One watcher publishes the whole list together, as for ThemeCache.
pub struct PinCache {
    generation: AtomicU32,
    entries: [AtomicU8; MAX_PINS],
}
impl PinCache {
    pub const fn initial() -> Self {
        let mut entries = [const { AtomicU8::new(0) }; MAX_PINS];
        entries[0] = AtomicU8::new(1);
        Self {
            generation: AtomicU32::new(0),
            entries,
        }
    }
    pub fn publish(&self, pins: Pins) {
        self.generation.fetch_add(1, SeqCst);
        for (entry, n) in self.entries.iter().zip(pins.0) {
            entry.store(n, SeqCst);
        }
        self.generation.fetch_add(1, SeqCst);
    }
    pub fn read(&self) -> Pins {
        loop {
            let seq = self.generation.load(SeqCst);
            if !seq.is_multiple_of(2) {
                core::hint::spin_loop();
                continue;
            }
            let pins = Pins(core::array::from_fn(|i| self.entries[i].load(SeqCst)));
            if self.generation.load(SeqCst) == seq {
                return pins;
            }
        }
    }
}

#[test]
fn restored_manifest_recovers_its_original_position() {
    let text = "terminal,missing,calculator";
    assert_eq!(
        Pins::parse_with(text, true, &["terminal", "calculator"]),
        Some(Pins([1, 2, 0, 0, 0, 0]))
    );
    assert_eq!(
        Pins::parse_with(text, true, &["terminal", "calculator", "missing"]),
        Some(Pins([1, 3, 2, 0, 0, 0]))
    );
}
