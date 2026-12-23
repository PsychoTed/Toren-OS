// SPDX-License-Identifier: MIT OR Apache-2.0
//! Whose hardware address to ask for, and when: every machine that something waits for, once a
//! second each, and those with a connection now and then, as smoltcp forgets them. smoltcp asks too, but for one address a second in all, and always for the oldest
//! socket's first: one silent machine would keep the others from being found. It learns from the
//! answers to our questions just as well.

use alloc::vec::Vec;
use smoltcp::wire::{Ipv4Address, Ipv4Cidr};

/// While something waits for the answer.
pub const WAITING_NS: u64 = 1_000_000_000;
/// While there is a connection: well before smoltcp forgets the address, after a minute.
pub const CONNECTED_NS: u64 = 30_000_000_000;

/// The machine that a packet for `address` goes to first. 0.0.0.0: there is no way there.
pub fn next_hop(network: Ipv4Cidr, router: Ipv4Address, address: Ipv4Address) -> Ipv4Address {
    match network.contains_addr(&address) {
        true => address,
        false => router,
    }
}

/// The machines asked for lately, and when.
#[derive(Default)]
pub struct Neighbours(Vec<(Ipv4Address, u64)>);

impl Neighbours {
    /// When to ask for `hop` again, `every` after the last time: `now` or later.
    pub fn ask_at(&self, hop: Ipv4Address, every: u64, now: u64) -> u64 {
        let asked = self.0.iter().find(|(address, _)| *address == hop);
        asked.map_or(now, |&(_, at)| at.saturating_add(every).max(now))
    }

    pub fn asked(&mut self, hop: Ipv4Address, now: u64) {
        self.0
            .retain(|&(address, at)| address != hop && now < at.saturating_add(CONNECTED_NS));
        self.0.push((hop, now));
    }

    /// Another network: nothing is known about the machines there.
    pub fn forget(&mut self) {
        self.0.clear();
    }
}
