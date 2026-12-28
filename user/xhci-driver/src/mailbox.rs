// SPDX-License-Identifier: MIT OR Apache-2.0
//! Between the thread that serves a USB disk and the one that owns the controller
//! (`target/endpoint0/disk.rs`). The disk's thread has at most one thing under way: a transfer that
//! it has started, or something that only the owner can do. It says what it waits for here, and the
//! owner leaves the answer. Each side then signals the other. Pure, tested on the host.

use core::sync::atomic::{AtomicU32, AtomicU64, Ordering::*};

const IDLE: u32 = 0;
const TRANSFER: u32 = 1;
const ASKED: u32 = 2;
/// The owner is doing what was asked.
const WORKING: u32 = 3;
const ANSWERED: u32 = 4;

/// The device has gone, or what was asked failed.
const LOST: u64 = u64::MAX;

pub struct Mailbox {
    state: AtomicU32,
    /// The disk's number, and for a transfer the endpoint in the low byte.
    who: AtomicU32,
    what: AtomicU64,
    answer: AtomicU64,
}

/// How a transfer ended: the controller's completion code, and the bytes left over.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Ended {
    pub code: u32,
    pub residual: u32,
}

fn key(disk: u32, endpoint: u32) -> u32 {
    (disk << 8) | endpoint
}

impl Mailbox {
    pub const fn new() -> Self {
        Self {
            state: AtomicU32::new(IDLE),
            who: AtomicU32::new(0),
            what: AtomicU64::new(0),
            answer: AtomicU64::new(0),
        }
    }

    fn post(&self, state: u32, who: u32, what: u64) {
        self.who.store(who, Relaxed);
        self.what.store(what, Relaxed);
        self.state.store(state, Release);
    }

    /// The disk's thread is about to start the transfer whose TRB is at `pointer`.
    pub fn expect(&self, disk: u32, endpoint: u32, pointer: u64) {
        self.post(TRANSFER, key(disk, endpoint), pointer);
    }

    /// The disk's thread wants `what` done for `disk`.
    pub fn ask(&self, disk: u32, what: u64) {
        self.post(ASKED, key(disk, 0), what);
    }

    /// The answer to either, once. `None`: not yet.
    pub fn take(&self) -> Option<Result<Ended, ()>> {
        if self.state.load(Acquire) != ANSWERED {
            return None;
        }
        self.state.store(IDLE, Relaxed);
        Some(match self.answer.load(Relaxed) {
            LOST => Err(()),
            answer => Ok(Ended {
                code: (answer >> 32) as u32,
                residual: answer as u32,
            }),
        })
    }

    /// The disk's thread waits no longer.
    pub fn give_up(&self) {
        self.state.store(IDLE, Release);
    }

    /// Only from `state`, which may have changed: the disk's thread can give up at any time.
    fn finish(&self, state: u32, answer: u64) -> bool {
        self.answer.store(answer, Relaxed);
        self.state
            .compare_exchange(state, ANSWERED, Release, Relaxed)
            .is_ok()
    }

    /// The owner saw a transfer end. Whether the disk's thread waits for it.
    pub fn deliver(&self, disk: u32, endpoint: u32, pointer: u64, ended: Ended) -> bool {
        self.state.load(Acquire) == TRANSFER
            && self.who.load(Relaxed) == key(disk, endpoint)
            && self.what.load(Relaxed) == pointer
            && self.finish(
                TRANSFER,
                (u64::from(ended.code) << 32) | u64::from(ended.residual),
            )
    }

    pub fn is_asked(&self) -> bool {
        self.state.load(Relaxed) == ASKED
    }

    /// What the owner is to do, and for which disk. It must [`answer`](Self::answer).
    pub fn asked(&self) -> Option<(u32, u64)> {
        self.state
            .compare_exchange(ASKED, WORKING, Acquire, Relaxed)
            .ok()?;
        Some((self.who.load(Relaxed) >> 8, self.what.load(Relaxed)))
    }

    pub fn answer(&self, done: bool) -> bool {
        self.finish(WORKING, if done { 0 } else { LOST })
    }

    /// The disk has gone. Whether the disk's thread was waiting for it.
    pub fn lose(&self, disk: u32) -> bool {
        let state = self.state.load(Acquire);
        matches!(state, TRANSFER | ASKED)
            && self.who.load(Relaxed) >> 8 == disk
            && self.finish(state, LOST)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const GOOD: Ended = Ended {
        code: 1,
        residual: 5,
    };

    #[test]
    fn only_the_awaited_transfer_is_delivered() {
        let mailbox = Mailbox::new();
        assert!(!mailbox.deliver(3, 4, 0x1000, GOOD));
        mailbox.expect(3, 4, 0x1000);
        assert!(!mailbox.deliver(2, 4, 0x1000, GOOD));
        assert!(!mailbox.deliver(3, 5, 0x1000, GOOD));
        assert!(!mailbox.deliver(3, 4, 0x1010, GOOD));
        assert_eq!(mailbox.take(), None);
        assert!(mailbox.deliver(3, 4, 0x1000, GOOD));
        assert!(!mailbox.deliver(3, 4, 0x1000, GOOD));
        assert_eq!(mailbox.take(), Some(Ok(GOOD)));
        assert_eq!(mailbox.take(), None);
    }

    #[test]
    fn a_request_is_answered_once() {
        let mailbox = Mailbox::new();
        assert_eq!(mailbox.asked(), None);
        mailbox.ask(7, 99);
        assert!(mailbox.is_asked());
        assert_eq!(mailbox.asked(), Some((7, 99)));
        assert_eq!(mailbox.asked(), None);
        assert!(!mailbox.is_asked());
        assert!(mailbox.answer(true));
        assert!(matches!(mailbox.take(), Some(Ok(_))));
        mailbox.ask(7, 99);
        assert!(mailbox.asked().is_some());
        assert!(mailbox.answer(false));
        assert_eq!(mailbox.take(), Some(Err(())));
    }

    #[test]
    fn a_device_that_goes_ends_the_wait() {
        let mailbox = Mailbox::new();
        assert!(!mailbox.lose(3));
        mailbox.expect(3, 4, 0x1000);
        assert!(!mailbox.lose(4));
        assert!(mailbox.lose(3));
        assert_eq!(mailbox.take(), Some(Err(())));
        mailbox.ask(3, 1);
        assert!(mailbox.lose(3));
        assert_eq!(mailbox.asked(), None);
        assert_eq!(mailbox.take(), Some(Err(())));
    }

    #[test]
    fn an_answer_after_giving_up_reaches_nobody() {
        let mailbox = Mailbox::new();
        mailbox.expect(3, 4, 0x1000);
        mailbox.give_up();
        assert!(!mailbox.deliver(3, 4, 0x1000, GOOD));
        mailbox.ask(3, 1);
        assert!(mailbox.asked().is_some());
        mailbox.give_up();
        assert!(!mailbox.answer(true));
        assert_eq!(mailbox.take(), None);
    }

    #[test]
    fn two_threads() {
        let mailbox = &Mailbox::new();
        std::thread::scope(|scope| {
            scope.spawn(move || {
                let mut next = 0;
                while next < 20_000 {
                    let ended = Ended {
                        code: 1,
                        residual: next,
                    };
                    if mailbox.deliver(1, 2, next.into(), ended) {
                        next += 1;
                    }
                }
            });
            for pointer in 0..20_000 {
                mailbox.expect(1, 2, pointer);
                let ended = loop {
                    if let Some(ended) = mailbox.take() {
                        break ended.unwrap();
                    }
                    std::hint::spin_loop();
                };
                assert_eq!(u64::from(ended.residual), pointer);
            }
        });
    }
}
