// SPDX-License-Identifier: MIT OR Apache-2.0
//! How a driver waits for a device that sends no interrupt: it looks again and again, but sleeps
//! between the looks. Shared source for the disk drivers.
//!
//! The sleep is an eighth of the time that has passed, so what a wait gets longer by is at most
//! an eighth of it, whatever the device: a fast disk is not slowed down by a sleep that suits a
//! slow one, and a slow one does not keep a processor busy.

/// A wait this short is over before a sleep would be worth its two thread switches.
const AT_ONCE_NS: u64 = 50_000;
const SHORTEST_NS: u64 = 10_000;
/// A device that is ready after seconds (a disk that spins up) is noticed within this.
const LONGEST_NS: u64 = 2_000_000;

/// How long to sleep after `waited` nanoseconds, or `None` to look again at once.
pub fn sleep_after(waited: u64) -> Option<u64> {
    (waited >= AT_ONCE_NS).then(|| (waited / 8).clamp(SHORTEST_NS, LONGEST_NS))
}

#[cfg(target_os = "none")]
mod target {
    use libtoren::{Deadline, Notification, OwnedHandle, clock_get, yield_now};

    /// One wait, from its first look to its last.
    pub struct Pace {
        began: u64,
        /// Nothing signals it: a wait for it ends at the deadline.
        nobody: Option<OwnedHandle>,
    }

    impl Pace {
        pub fn new() -> Self {
            Pace {
                began: clock_get().unwrap_or(0),
                nobody: None,
            }
        }

        /// Between two looks at the device.
        pub fn pause(&mut self) {
            let now = clock_get().unwrap_or(0);
            if let Some(sleep) = super::sleep_after(now.saturating_sub(self.began)) {
                if self.nobody.is_none() {
                    self.nobody = Notification::create().ok();
                }
                if let Some(nobody) = &self.nobody {
                    let _ = Notification(nobody.handle()).wait(Deadline::At(now + sleep));
                    return;
                }
            }
            let _ = yield_now();
        }
    }
}

#[cfg(target_os = "none")]
pub use target::Pace;

#[cfg(test)]
mod tests {
    use super::*;

    /// The looks of a wait for a device that is ready after `ready`, and when it is noticed.
    fn wait(ready: u64) -> (u64, u64) {
        const LOOK_NS: u64 = 1_000;
        let (mut now, mut looks) = (0, 0);
        loop {
            looks += 1;
            if now >= ready {
                return (looks, now);
            }
            now += LOOK_NS + sleep_after(now).unwrap_or(0);
        }
    }

    #[test]
    fn a_wait_grows_by_at_most_an_eighth() {
        for ready in (0..200_000)
            .step_by(777)
            .chain([1_000_000, 8_000_000, 20_000_000])
        {
            let (_, noticed) = wait(ready);
            assert!(noticed - ready <= ready / 8 + 11_000, "{ready}: {noticed}");
        }
    }

    #[test]
    fn a_slow_device_is_looked_at_seldom() {
        // A hard disk that seeks, and a disk that spins up.
        assert!(wait(10_000_000).0 < 110);
        assert!(wait(5_000_000_000).0 < 2_700);
        assert!(wait(5_000_000_000).1 <= 5_000_000_000 + LONGEST_NS + 1_000);
    }
}
