// SPDX-License-Identifier: MIT OR Apache-2.0
//! What a program may do now (ADR-0053). Its badge says what it was started with. What the user has changed
//! since is here, so that a choice counts at once, for the sockets that are open too (`Stack::cut`).

use crate::protocol::{ERR_BUSY, ERR_MALFORMED, rights};
use alloc::rc::Rc;
use alloc::vec::Vec;
use core::cell::RefCell;

/// Programs that run with other rights than they were started with. Whoever changed them forgets them when they end.
const MOST: usize = 256;

/// The same for all that have a clone of it. The first of a pair is the badge.
#[derive(Clone, Default)]
pub struct Rights(Rc<RefCell<Vec<(u64, u64)>>>);

impl Rights {
    /// All rights of the program with this badge; one without a badge has them all.
    pub fn of(&self, badge: u64) -> u64 {
        let changed = self.0.borrow();
        let own = changed.iter().find(|(known, _)| *known == badge);
        match (badge, own) {
            (0, _) => rights::ALL,
            (_, Some((_, now))) => *now,
            (_, None) => badge & rights::ALL,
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
        let mut changed = self.0.borrow_mut();
        let place = changed.iter().position(|(known, _)| *known == badge);
        match place {
            Some(at) if now == badge & rights::ALL => {
                changed.swap_remove(at);
            }
            Some(at) => changed[at].1 = now,
            None if now == badge & rights::ALL => {}
            None if changed.len() >= MOST || changed.try_reserve(1).is_err() => {
                return Err(ERR_BUSY);
            }
            None => changed.push((badge, now)),
        }
        Ok(())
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
        assert!(own.0.borrow().is_empty());
        assert_eq!(own.set(0, 0), Err(ERR_MALFORMED));
        assert_eq!(own.set(WEB, rights::ALL + 1), Err(ERR_MALFORMED));
        assert_eq!(own.of(0), rights::ALL);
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
