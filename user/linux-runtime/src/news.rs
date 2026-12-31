// SPDX-License-Identifier: MIT OR Apache-2.0
//! Which of a program's network sockets there may be something new for.
//!
//! The network service raises bits in the process's notification. With one bit for all of them, a packet for one socket
//! would mean a question about each that a thread waits for, and a browser waits for twenty at once.

/// The bits that are for sockets. The lower half is for everything else.
pub const SOCKETS: u64 = !0 << FIRST & !(1 << 63);
const FIRST: u32 = 32;
const BITS: usize = 31;

/// The bit of a socket. Several have the same when there are more sockets than bits.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct Bit(u8);

impl Bit {
    /// The one that the fewest have, of those that `used` lists.
    pub fn least_used(used: impl Iterator<Item = Bit>) -> Bit {
        let mut counts = [0_usize; BITS];
        for Bit(bit) in used {
            counts[usize::from(bit)] += 1;
        }
        let bits = (0..).zip(counts);
        Bit(bits
            .min_by_key(|(_, count)| *count)
            .map_or(0, |(bit, _)| bit))
    }

    pub fn mask(self) -> u64 {
        1 << (FIRST + u32::from(self.0))
    }
}

/// How often each bit was raised. While it is the same, so are the sockets that have it: a change raises it again.
#[derive(Debug, Default)]
pub struct News([u64; BITS]);

impl News {
    /// `bits` were raised for this process.
    pub fn note(&mut self, bits: u64) {
        let mut left = bits & SOCKETS;
        while left != 0 {
            self.0[(left.trailing_zeros() - FIRST) as usize] += 1;
            left &= left - 1;
        }
    }

    pub fn of(&self, bit: Bit) -> u64 {
        self.0[usize::from(bit.0)]
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_bit_of_its_own_for_as_many_as_there_are() {
        let mut used = Vec::new();
        for _ in 0..BITS {
            used.push(Bit::least_used(used.iter().copied()));
        }
        let all = used.iter().fold(0, |all, bit| {
            assert_eq!(all & bit.mask(), 0);
            all | bit.mask()
        });
        assert_eq!(all, SOCKETS);
        // The next one shares, and a bit that is free again goes first.
        assert_eq!(Bit::least_used(used.iter().copied()), Bit(0));
        let gone = used.remove(7);
        assert_eq!(Bit::least_used(used.into_iter()), gone);
    }

    #[test]
    fn news_is_for_those_with_the_bit() {
        let mut news = News::default();
        let [first, last] = [Bit(0), Bit(30)];
        news.note(first.mask() | 0xffff_ffff | 1 << 63);
        assert_eq!((news.of(first), news.of(last)), (1, 0));
        news.note(SOCKETS);
        assert_eq!((news.of(first), news.of(last)), (2, 1));
        news.note(0);
        assert_eq!((news.of(first), news.of(last)), (2, 1));
    }
}
