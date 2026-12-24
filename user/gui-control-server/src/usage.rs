// SPDX-License-Identifier: MIT OR Apache-2.0

//! The two numbers in the desktop's bar: how much of the processor and of the memory is in use.
//!
//! The kernel gives totals (`sys_info` kind 16) and no list of programs. The numbers mean the same as in the
//! Performance app (`apps/usage/src/sample.rs`): the processor use is the time that no core was idle in the last second,
//! counted in whole ticks, and used memory is all that is not free.

use libtoren::sysinfo::Records;

/// Bytes of the kernel's answer, with room for a longer record.
#[cfg(target_os = "none")]
const ANSWER: usize = 128;
/// The kernel adds a tick to the thread that runs when the tick comes (100 a second).
const TICK_MS: u64 = 10;
/// A reading older than this says nothing about now.
const STALE_MS: u64 = 5_000;
/// "CPU 100%".
const LENGTH: usize = 8;

type Label = [u8; LENGTH];

pub struct Usage {
    #[cfg(target_os = "none")]
    source: Option<libtoren::Handle>,
    #[cfg(target_os = "none")]
    second: Option<u64>,
    /// Uptime and idle time, in milliseconds, of the last answer.
    before: Option<(u64, u64)>,
    labels: [Label; 2],
}

impl Usage {
    pub fn new() -> Self {
        Self {
            #[cfg(target_os = "none")]
            source: None,
            #[cfg(target_os = "none")]
            second: None,
            before: None,
            labels: labels(None, None),
        }
    }

    #[cfg(target_os = "none")]
    pub fn read_from(&mut self, source: Option<libtoren::Handle>) {
        self.source = source;
    }

    /// Ask the kernel, at most once in each second of the clock. Whether what is shown changed.
    #[cfg(target_os = "none")]
    pub fn refresh(&mut self, second: u64) -> bool {
        let Some(source) = self.source else {
            return false;
        };
        if self.second == Some(second) {
            return false;
        }
        self.second = Some(second);
        let mut answer = [0; ANSWER];
        let kind = libtoren::sysinfo::kind::TOTALS;
        let length = libtoren::sys_info(source, kind, &mut answer, 0).unwrap_or(0);
        self.update(&answer[..length.min(ANSWER)])
    }

    fn update(&mut self, answer: &[u8]) -> bool {
        let totals = Records::new(answer).find(|record| record.tag == 1);
        let labels = match totals {
            None => {
                self.before = None;
                labels(None, None)
            }
            Some(totals) => {
                let (now, idle) = (totals.u64(0), totals.u64(8));
                let (memory, free) = (totals.u64(16), totals.u64(24));
                let before = self.before.replace((now, idle));
                let processor = before.and_then(|(then, idle_then)| {
                    let passed = now.saturating_sub(then);
                    // Rounded down to whole ticks, an idle core never seems to have done anything.
                    let passed = passed / TICK_MS * TICK_MS;
                    let whole = passed.saturating_mul(u64::from(totals.u32(32)));
                    let idle = idle.saturating_sub(idle_then);
                    (passed <= STALE_MS && whole > 0).then(|| 1000 - share(idle, whole))
                });
                labels(processor, Some(share(memory.saturating_sub(free), memory)))
            }
        };
        core::mem::replace(&mut self.labels, labels) != labels
    }

    /// The processor's half and the memory's.
    pub fn labels(&self) -> [&str; 2] {
        self.labels
            .each_ref()
            .map(|label| core::str::from_utf8(label).unwrap_or(""))
    }
}

/// `part` of `whole` in thousandths, at most all of it.
fn share(part: u64, whole: u64) -> u64 {
    let share = u128::from(part) * 1000 / u128::from(whole.max(1));
    share.min(1000) as u64
}

fn labels(processor: Option<u64>, memory: Option<u64>) -> [Label; 2] {
    [label(b"CPU ", processor), label(b"RAM ", memory)]
}

/// Whole percent as the Performance app rounds it, always as wide, so that nothing moves when it changes.
fn label(name: &[u8; 4], share: Option<u64>) -> Label {
    let digit = |n: u64| b'0' + (n % 10) as u8;
    let number = match share {
        None => *b"  --",
        Some(1..10) => *b" <1%",
        Some(share) => match (share + 5) / 10 {
            n @ 0..10 => [b' ', b' ', digit(n), b'%'],
            n @ 10..100 => [b' ', digit(n / 10), digit(n), b'%'],
            _ => *b"100%",
        },
    };
    let mut label = [0; LENGTH];
    label[..4].copy_from_slice(name);
    label[4..].copy_from_slice(&number);
    label
}

#[cfg(test)]
mod tests {
    use super::*;

    const MIB: u64 = 1 << 20;

    /// The kernel's record: uptime, idle time, memory, free, cores.
    fn answer(uptime: u64, idle: u64, total: u64, free: u64, cores: u32) -> [u8; 48] {
        let mut bytes = [0; 48];
        bytes[..4].copy_from_slice(&[1, 0, 48, 0]);
        for (at, value) in [(8, uptime), (16, idle), (24, total), (32, free)] {
            bytes[at..at + 8].copy_from_slice(&value.to_le_bytes());
        }
        bytes[40..44].copy_from_slice(&cores.to_le_bytes());
        bytes
    }

    #[test]
    fn the_first_reading_has_memory_but_nothing_to_compare_the_processor_with() {
        let mut usage = Usage::new();
        assert_eq!(usage.labels(), ["CPU   --", "RAM   --"]);
        assert!(usage.update(&answer(5000, 9000, 1000 * MIB, 750 * MIB, 2)));
        assert_eq!(usage.labels(), ["CPU   --", "RAM  25%"]);
        // One of two cores was busy.
        assert!(usage.update(&answer(6000, 10_000, 1000 * MIB, 750 * MIB, 2)));
        assert_eq!(usage.labels(), ["CPU  50%", "RAM  25%"]);
    }

    #[test]
    fn it_only_changes_when_what_is_shown_does() {
        let mut usage = Usage::new();
        usage.update(&answer(1000, 4000, 1000 * MIB, 750 * MIB, 4));
        usage.update(&answer(2000, 8000, 1000 * MIB, 750 * MIB, 4));
        assert_eq!(usage.labels(), ["CPU   0%", "RAM  25%"]);
        assert!(!usage.update(&answer(3000, 12_000, 1000 * MIB, 749 * MIB, 4)));
        // A late wake is no use: 1009 ms are 100 whole ticks.
        assert!(!usage.update(&answer(4009, 16_000, 1000 * MIB, 749 * MIB, 4)));
    }

    #[test]
    fn a_long_gap_or_no_answer_shows_no_old_number() {
        let mut usage = Usage::new();
        usage.update(&answer(1000, 1000, 100, 50, 1));
        usage.update(&answer(2000, 1000, 100, 50, 1));
        assert_eq!(usage.labels(), ["CPU 100%", "RAM  50%"]);
        usage.update(&answer(60_000, 1000, 100, 50, 1));
        assert_eq!(usage.labels(), ["CPU   --", "RAM  50%"]);
        assert!(usage.update(&[]));
        assert_eq!(usage.labels(), ["CPU   --", "RAM   --"]);
        // The same uptime twice, and no memory at all.
        usage.update(&answer(60_000, 1000, 0, 0, 0));
        usage.update(&answer(60_000, 1000, 0, 0, 0));
        assert_eq!(usage.labels(), ["CPU   --", "RAM   0%"]);
    }

    #[test]
    fn rounds_like_the_performance_app() {
        let shown = |share| label(b"CPU ", Some(share));
        for (share, text) in [
            (0, b"CPU   0%"),
            (1, b"CPU  <1%"),
            (9, b"CPU  <1%"),
            (10, b"CPU   1%"),
            (94, b"CPU   9%"),
            (95, b"CPU  10%"),
            (994, b"CPU  99%"),
            (995, b"CPU 100%"),
            (1000, b"CPU 100%"),
        ] {
            assert_eq!(&shown(share), text, "{share}");
        }
    }
}
