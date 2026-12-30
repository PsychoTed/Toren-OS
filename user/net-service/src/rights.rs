// SPDX-License-Identifier: MIT OR Apache-2.0
//! What a program may do now (ADR-0053). Its badge says what it was started with. What the user has changed
//! since is here, so that a choice counts at once, for the sockets that are open too (`Stack::cut`).

use crate::protocol::{ERR_BUSY, ERR_MALFORMED, HELD_NS, rights};
use alloc::rc::Rc;
use alloc::vec::Vec;
use core::cell::RefCell;

/// Programs that run with other rights than they were started with. Whoever changed them forgets them when they end.
const MOST: usize = 256;

struct Changed {
    badge: u64,
    now: u64,
    /// When it first tried to reach the home network, about which the user is asked ([`rights::ASK`]).
    tried: Option<u64>,
    /// Whoever asks the user knows of it.
    told: bool,
}

/// The same for all that have a clone of it.
#[derive(Clone, Default)]
pub struct Rights {
    changed: Rc<RefCell<Vec<Changed>>>,
    /// The apps that the kernel started up to this number did so before this service, which was started again. Nobody has told it
    /// what the user has changed for them, so they have nothing until somebody does. What other programs had led to the
    /// service before, and is gone with it.
    before: u64,
}

impl Rights {
    pub fn new(before: u64) -> Self {
        Self {
            before,
            ..Self::default()
        }
    }

    /// What the program has if nobody has changed it.
    fn at_first(&self, badge: u64) -> u64 {
        let number = (badge & !rights::APP) >> rights::BITS;
        match badge & rights::APP != 0 && number <= self.before {
            true => 0,
            false => badge & rights::ALL,
        }
    }

    /// All rights of the program with this badge; one without a badge has them all.
    pub fn of(&self, badge: u64) -> u64 {
        let changed = self.changed.borrow();
        let own = changed.iter().find(|own| own.badge == badge);
        match (badge, own) {
            (0, _) => rights::ALL,
            (_, Some(own)) => own.now,
            (_, None) => self.at_first(badge),
        }
    }

    pub fn allows(&self, badge: u64, right: u64) -> bool {
        self.of(badge) & right == right
    }

    /// From now on the program has these. With those that it began with nothing is remembered.
    pub fn set(&self, badge: u64, now: u64) -> Result<(), u32> {
        if badge == 0 || now & !rights::ALL != 0 {
            return Err(ERR_MALFORMED);
        }
        let mut changed = self.changed.borrow_mut();
        let place = changed.iter().position(|own| own.badge == badge);
        match place {
            Some(at) if now == self.at_first(badge) => {
                changed.swap_remove(at);
            }
            Some(at) => {
                let own = &mut changed[at];
                own.now = now;
                if now & rights::ASK == 0 {
                    (own.tried, own.told) = (None, false);
                }
            }
            None if now == self.at_first(badge) => {}
            None if changed.len() >= MOST || changed.try_reserve(1).is_err() => {
                return Err(ERR_BUSY);
            }
            None => changed.push(Changed {
                badge,
                now,
                tried: None,
                told: false,
            }),
        }
        Ok(())
    }

    /// It tries to reach the home network without the right to. Until when that waits for the user's answer, if it does.
    pub fn try_home(&self, badge: u64, time: u64) -> Option<u64> {
        let mut changed = self.changed.borrow_mut();
        let mut asks = changed.iter_mut().filter(|own| own.now & rights::ASK != 0);
        let own = asks.find(|own| own.badge == badge)?;
        let until = own.tried.get_or_insert(time).saturating_add(HELD_NS);
        (time < until).then_some(until)
    }

    /// Whether it has tried that. `true` only once.
    pub fn has_tried(&self, badge: u64) -> bool {
        let mut changed = self.changed.borrow_mut();
        let mut tried = changed.iter_mut().filter(|own| own.tried.is_some());
        let own = tried.find(|own| own.badge == badge);
        own.is_some_and(|own| !core::mem::replace(&mut own.told, true))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const WEB: u64 = 7 << rights::BITS | rights::CONNECT;

    #[test]
    fn a_change_counts_until_it_is_taken_back() {
        let own = Rights::default();
        let other = own.clone();
        assert!(own.allows(WEB, rights::CONNECT) && !own.allows(WEB, rights::LOCAL));
        own.set(WEB, rights::LOCAL).unwrap();
        assert!(!other.allows(WEB, rights::CONNECT) && other.allows(WEB, rights::LOCAL));
        // Nobody else.
        assert!(own.allows(8 << rights::BITS | rights::CONNECT, rights::CONNECT));
        own.set(WEB, 0).unwrap();
        assert_eq!(own.of(WEB), 0);
        own.set(WEB, rights::CONNECT).unwrap();
        assert_eq!(own.of(WEB), rights::CONNECT);
        assert!(own.changed.borrow().is_empty());
        assert_eq!(own.set(0, 0), Err(ERR_MALFORMED));
        assert_eq!(own.set(WEB, rights::ALL + 1), Err(ERR_MALFORMED));
        assert_eq!(own.of(0), rights::ALL);
    }

    #[test]
    fn a_service_that_was_started_again_gives_older_apps_nothing_until_it_is_told() {
        let app = |n: u64| rights::APP | n << rights::BITS | rights::CONNECT;
        let own = Rights::new(2);
        assert_eq!(own.of(app(1)) | own.of(app(2)), 0);
        assert_eq!(own.of(app(3)), rights::CONNECT);
        // The service's own numbers begin again.
        assert_eq!(own.of(WEB & !rights::APP), rights::CONNECT);
        own.set(app(2), rights::CONNECT).unwrap();
        assert_eq!(own.of(app(2)), rights::CONNECT);
        own.set(app(2), 0).unwrap();
        assert_eq!(own.of(app(2)), 0);
        assert!(own.changed.borrow().is_empty());
        assert_eq!(Rights::new(0).of(app(1)), rights::CONNECT);
    }

    #[test]
    fn the_user_is_asked_once() {
        let own = Rights::default();
        assert_eq!(own.try_home(WEB, 5), None);
        own.set(WEB, rights::CONNECT | rights::ASK).unwrap();
        assert!(!own.has_tried(WEB));
        assert_eq!(own.try_home(WEB, 5), Some(5 + HELD_NS));
        assert_eq!(own.try_home(WEB, 9), Some(5 + HELD_NS));
        assert!(own.has_tried(WEB) && !own.has_tried(WEB));
        // The same rights again change nothing, and nobody waits a second time.
        own.set(WEB, rights::ASK).unwrap();
        assert!(!own.has_tried(WEB));
        assert_eq!(own.try_home(WEB, 5 + HELD_NS), None);
        own.set(WEB, 0).unwrap();
        assert_eq!(own.try_home(WEB, 9), None);
        own.set(WEB, rights::ASK).unwrap();
        assert!(!own.has_tried(WEB));
        assert_eq!(own.try_home(WEB, 9), Some(9 + HELD_NS));
        assert!(own.has_tried(WEB));
    }

    #[test]
    fn there_is_an_end_to_what_is_remembered() {
        let own = Rights::default();
        let badge = |n: usize| (n as u64 + 1) << rights::BITS | rights::CONNECT;
        for n in 0..MOST {
            own.set(badge(n), 0).unwrap();
        }
        assert_eq!(own.set(badge(MOST), 0), Err(ERR_BUSY));
        // One that is known can still lose more.
        own.set(badge(0), rights::PING).unwrap();
        own.set(badge(1), rights::CONNECT).unwrap();
        own.set(badge(MOST), 0).unwrap();
    }
}
