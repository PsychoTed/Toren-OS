// SPDX-License-Identifier: MIT OR Apache-2.0
//! Which programs the user does not want to hear.

use crate::protocol::{ERR_BUSY, ERR_MALFORMED, rights};

const MOST: usize = 64;

pub struct Silent {
    /// The badges of the programs that are the other way round than at first; 0: a free place.
    changed: [u64; MOST],
    /// The apps that the kernel started up to this number did so before this service, which was started again. Nobody has told it
    /// which of them the user has silenced, so nobody hears them until somebody does. What other programs had led to the service
    /// before, and is gone with it.
    apps_before: u64,
}

impl Silent {
    pub const fn new(apps_before: u64) -> Self {
        Self {
            changed: [0; MOST],
            apps_before,
        }
    }

    fn at_first(&self, badge: u64) -> bool {
        badge & rights::PLAYER == 0 && (1..=self.apps_before).contains(&(badge >> 8))
    }

    pub fn has(&self, badge: u64) -> bool {
        badge != 0 && self.at_first(badge) != self.changed.contains(&badge)
    }

    pub fn set(&mut self, badge: u64, silent: bool) -> Result<(), u32> {
        if !rights::is_program(badge) {
            return Err(ERR_MALFORMED);
        }
        let known = self.changed.iter().position(|known| *known == badge);
        match (known, silent != self.at_first(badge)) {
            (Some(at), false) => self.changed[at] = 0,
            (None, true) => {
                let free = self.changed.iter().position(|known| *known == 0);
                self.changed[free.ok_or(ERR_BUSY)?] = badge;
            }
            _ => {}
        }
        Ok(())
    }
}
