// SPDX-License-Identifier: MIT OR Apache-2.0
//! The daily check (ADR-0058 section 8): when to ask, what is remembered on the encrypted disk, and when there is something to
//! say. The user hears of a newer version, or that Toren has not been able to check for [`BLIND`], and of nothing else.

use super::Version;
use super::notice::DAY;

/// For so long the user hears nothing of checks that fail (John, 2027-01-01).
pub const BLIND: u64 = 30 * DAY;
/// So many checks in a row have failed before that is said: after a month off, the network may not be up at the first one.
const FAILURES: u32 = 3;
const MINUTE: u64 = 60;
const HOUR: u64 = 60 * MINUTE;

/// The size of [`Kept`] on the disk.
pub const KEPT: usize = 16;

/// What is remembered over a restart. Times are in seconds since 1970.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Kept {
    /// When the newest right notice was signed. None that is older is believed. 0: none yet.
    pub newest: u64,
    /// Since when the check is on. 0: it is off.
    pub since: u64,
}

impl Kept {
    pub fn to_bytes(self) -> [u8; KEPT] {
        let mut bytes = [0; KEPT];
        bytes[..8].copy_from_slice(&self.newest.to_le_bytes());
        bytes[8..].copy_from_slice(&self.since.to_le_bytes());
        bytes
    }

    pub fn from_bytes(bytes: &[u8]) -> Option<Self> {
        let (numbers, []) = bytes.as_chunks::<8>() else {
            return None;
        };
        let &[newest, since] = numbers else {
            return None;
        };
        Some(Self {
            newest: u64::from_le_bytes(newest),
            since: u64::from_le_bytes(since),
        })
    }

    /// Can the time be `now`? Not before the newest notice was signed, which may be a day ahead, or the running system was `made`.
    /// A computer whose clock has no battery begins years ago, until the time has come from the network.
    pub fn is_possible(&self, now: u64, made: u64) -> bool {
        now.saturating_add(DAY) >= self.newest.max(made)
    }

    /// The switch is `on` now.
    pub fn switch(&mut self, on: bool, now: u64) {
        match (on, self.since) {
            (false, _) => self.since = 0,
            (true, 0) => self.since = now,
            // The clock was ahead then.
            (true, since) => self.since = since.min(now),
        }
    }

    /// The days since Toren could last know which version is the latest, when the user is to be told. `failures`: the checks that
    /// have failed in a row since the start.
    pub fn blind(&self, now: u64, failures: u32) -> Option<u32> {
        let age = now.saturating_sub(self.newest.max(self.since));
        let is_told = self.since != 0 && age > BLIND && failures >= FAILURES;
        is_told.then(|| u32::try_from(age / DAY).unwrap_or(u32::MAX))
    }
}

/// How long the switch has to be off before that is remembered. The settings service answers "off" until it has read the disk, which it
/// tries for up to 13 minutes (`read_late` in settings-server, DOS-298). What was read as "off" too early would begin the 30 days again.
pub const SURE: u64 = 15 * MINUTE;

/// What is known of the switch since the program started.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Switch {
    is_on: bool,
    /// Since when every answer has been "off", in seconds since the start of the computer.
    off: Option<u64>,
}

/// What an answer about the switch means.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Turn {
    On,
    /// Ask nobody and say nothing. `now`: it was on until now. `is_sure`: it can be remembered.
    Off {
        now: bool,
        is_sure: bool,
    },
}

impl Switch {
    /// The settings service has said that the switch is `on`, at `up` seconds since the start of the computer. No answer is not "off":
    /// then this is not called.
    pub fn seen(&mut self, on: bool, up: u64) -> Turn {
        let was_on = core::mem::replace(&mut self.is_on, on);
        if on {
            self.off = None;
            return Turn::On;
        }
        let off = *self.off.get_or_insert(up);
        Turn::Off {
            now: was_on,
            is_sure: up.saturating_sub(off) >= SURE,
        }
    }
}

/// The seconds until the first check after the start: time for the network, and not everybody at once.
pub fn first(random: u64) -> u64 {
    MINUTE + random % (4 * MINUTE)
}

/// The seconds until the next check. `failures`: how many have failed in a row.
pub fn pause(failures: u32, random: u64) -> u64 {
    let Some(doubled) = failures.checked_sub(1) else {
        return 18 * HOUR + random % (12 * HOUR);
    };
    let wait = ((10 * MINUTE) << doubled.min(10)).min(6 * HOUR);
    wait + random % (wait / 2)
}

/// The size of a [`Status`] as the desktop gets it.
pub const STATUS: usize = 20;

/// What there is to tell the user.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Status {
    /// Nothing.
    Quiet,
    /// There is a newer version, signed with the main key.
    Newer(Version),
    /// Toren has not been able to check for so many days.
    Blind(u32),
}

impl Status {
    pub fn to_bytes(self) -> [u8; STATUS] {
        let (kind, days, version) = match self {
            Self::Quiet => (0, 0, [0; 3]),
            Self::Newer(Version(parts)) => (1, 0, parts),
            Self::Blind(days) => (2, days, [0; 3]),
        };
        let mut bytes = [0; STATUS];
        let numbers = [kind, days, version[0], version[1], version[2]];
        for (to, number) in bytes.as_chunks_mut::<4>().0.iter_mut().zip(numbers) {
            *to = number.to_le_bytes();
        }
        bytes
    }

    pub fn from_bytes(bytes: &[u8]) -> Option<Self> {
        let (numbers, []) = bytes.as_chunks::<4>() else {
            return None;
        };
        let &[kind, days, a, b, c] = numbers else {
            return None;
        };
        let number = u32::from_le_bytes;
        let status = match number(kind) {
            0 => Self::Quiet,
            1 => Self::Newer(Version([a, b, c].map(number))),
            2 => Self::Blind(number(days)),
            _ => return None,
        };
        (status.to_bytes() == *bytes).then_some(status)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const NOW: u64 = 1_800_000_000;

    #[test]
    fn the_user_hears_nothing_for_thirty_days() {
        let mut kept = Kept::default();
        // Off: never.
        assert_eq!(kept.blind(NOW, 3), None);
        kept.switch(true, NOW);
        assert_eq!(kept.blind(NOW + BLIND, 3), None);
        assert_eq!(kept.blind(NOW + BLIND + 1, 3), Some(30));
        // It stays on, which changes nothing, and a right notice comes.
        kept.switch(true, NOW + DAY);
        assert_eq!(kept.since, NOW);
        kept.newest = NOW + 20 * DAY;
        assert_eq!(kept.blind(NOW + 50 * DAY, 3), None);
        assert_eq!(kept.blind(NOW + 51 * DAY, 3), Some(31));
        // Off for a year, and then on: the days begin again, and the newest notice is not forgotten.
        kept.switch(false, NOW + 51 * DAY);
        assert_eq!(kept.blind(NOW + 400 * DAY, 3), None);
        kept.switch(true, NOW + 400 * DAY);
        assert_eq!(kept.blind(NOW + 401 * DAY, 3), None);
        assert_eq!(kept.newest, NOW + 20 * DAY);
        // The clock was years ahead when it was turned on.
        kept.switch(true, NOW + 30 * DAY);
        assert_eq!(kept.since, NOW + 30 * DAY);
    }

    #[test]
    fn one_failure_after_a_month_off_says_nothing() {
        let kept = Kept {
            newest: NOW,
            since: NOW,
        };
        let now = NOW + 40 * DAY;
        for failures in 0..FAILURES {
            assert_eq!(kept.blind(now, failures), None);
        }
        assert_eq!(kept.blind(now, FAILURES), Some(40));
    }

    #[test]
    fn off_is_remembered_only_when_it_is_sure() {
        let off = |now, is_sure| Turn::Off { now, is_sure };
        let mut switch = Switch::default();
        // The settings are not read from the disk yet, and then they are.
        assert_eq!(switch.seen(false, 20), off(false, false));
        assert_eq!(switch.seen(false, 20 + SURE - 1), off(false, false));
        assert_eq!(switch.seen(true, 20 + SURE), Turn::On);
        // The user turns it off. The time begins from there, and only the first answer is the change.
        let up = 9 * SURE;
        assert_eq!(switch.seen(false, up), off(true, false));
        assert_eq!(switch.seen(false, up + 1), off(false, false));
        assert_eq!(switch.seen(false, up + SURE), off(false, true));
        // On for a moment begins it again.
        assert_eq!(switch.seen(true, up + 2 * SURE), Turn::On);
        assert_eq!(switch.seen(false, up + 2 * SURE + 1), off(true, false));
    }

    #[test]
    fn a_clock_that_is_behind_is_not_believed() {
        let empty_battery = 946_684_800;
        let mut kept = Kept::default();
        // No notice yet: the running system was made after that.
        assert!(!kept.is_possible(empty_battery, NOW));
        assert!(kept.is_possible(NOW, NOW));
        kept.newest = NOW + 10 * DAY;
        assert!(!kept.is_possible(NOW + 8 * DAY, NOW));
        // A notice may be signed up to a day ahead of this clock.
        assert!(kept.is_possible(NOW + 9 * DAY, NOW));
    }

    #[test]
    fn it_asks_once_a_day_and_sooner_after_a_failure() {
        for random in [0, 1, NOW, u64::MAX] {
            assert!((MINUTE..5 * MINUTE).contains(&first(random)));
            assert!((18 * HOUR..30 * HOUR).contains(&pause(0, random)));
            assert!((10 * MINUTE..15 * MINUTE).contains(&pause(1, random)));
            assert!((20 * MINUTE..30 * MINUTE).contains(&pause(2, random)));
            for failures in [7, 100, u32::MAX] {
                assert!((6 * HOUR..9 * HOUR).contains(&pause(failures, random)));
            }
        }
    }

    #[test]
    fn what_is_kept_and_told_can_be_read_again() {
        let kept = Kept {
            newest: 7,
            since: NOW,
        };
        assert_eq!(Kept::from_bytes(&kept.to_bytes()), Some(kept));
        assert_eq!(Kept::from_bytes(&[0; KEPT - 1]), None);
        assert_eq!(Kept::from_bytes(&[0; KEPT + 8]), None);
        let newer = Status::Newer(Version([0, 5, 1]));
        for status in [Status::Quiet, newer, Status::Blind(31)] {
            let bytes = status.to_bytes();
            assert_eq!(Status::from_bytes(&bytes), Some(status));
            assert_eq!(Status::from_bytes(&bytes[..16]), None);
        }
        let mut odd = Status::Quiet.to_bytes();
        odd[4] = 1;
        assert_eq!(Status::from_bytes(&odd), None);
        odd[0] = 3;
        assert_eq!(Status::from_bytes(&odd), None);
    }
}
