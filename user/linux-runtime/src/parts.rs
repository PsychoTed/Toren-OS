// SPDX-License-Identifier: MIT OR Apache-2.0
//! Addresses and what the program may do there, in one word that threads can read and replace at once.

use core::ops::Range;
use linux_image::PAGE;

/// Addresses in one word: the first page, how many there are, and whether the program can write there. 0 for none.
const FIRST_BITS: u32 = 36;
const COUNT_BITS: u32 = 27;
const WRITABLE: u64 = 1 << (FIRST_BITS + COUNT_BITS);

pub fn pack(range: &Range<u64>, writable: bool) -> u64 {
    let (first, end) = (range.start.div_ceil(PAGE), range.end / PAGE);
    let count = end.saturating_sub(first).min((1 << COUNT_BITS) - 1);
    if first >> FIRST_BITS != 0 || count == 0 {
        return 0;
    }
    first | count << FIRST_BITS | if writable { WRITABLE } else { 0 }
}

pub fn unpack(part: u64) -> (Range<u64>, bool) {
    let first = part & ((1 << FIRST_BITS) - 1);
    let count = part >> FIRST_BITS & ((1 << COUNT_BITS) - 1);
    (first * PAGE..(first + count) * PAGE, part & WRITABLE != 0)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn what_goes_in_comes_out() {
        let last = 0x7FFF_FFFF_F000;
        for range in [
            PAGE..2 * PAGE,
            0x7000_0000_0000..0x7000_0080_0000,
            last - PAGE..last,
        ] {
            for writable in [false, true] {
                assert_eq!(unpack(pack(&range, writable)), (range.clone(), writable));
            }
        }
    }

    #[test]
    fn never_more_than_there_is() {
        let part = |range: Range<u64>| unpack(pack(&range, true)).0;
        // Only whole pages.
        assert_eq!(part(PAGE + 1..4 * PAGE - 1), 2 * PAGE..3 * PAGE);
        assert!(part(PAGE + 1..2 * PAGE + 1).is_empty());
        assert!(part(5 * PAGE..5 * PAGE).is_empty());
        // More than fits begins at the same place.
        let long = part(PAGE..0x7FFF_FFFF_F000);
        assert!(long.start == PAGE && long.end < 0x7FFF_FFFF_F000);
        // Nothing beyond what the first bits hold.
        assert_eq!(pack(&(1 << 60..(1 << 60) + PAGE), false), 0);
        assert!(unpack(0).0.is_empty());
    }
}
