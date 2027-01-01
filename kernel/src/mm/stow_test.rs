// SPDX-License-Identifier: MIT OR Apache-2.0
//! Self-tests of stowed pages without a disk: what comes back, what is counted, and that nothing is left. Pages that go to the disk are in the
//! test case `swap` (tests/run.sh).

use super::addrspace::AddressSpace;
use super::{MapFlags, PAGE_SIZE, frame, stow};
use crate::arch::paging::Access;

const X: u64 = 0x40_0000;
const LIMIT: u64 = 1 << 20;
const PAGES: u64 = 40;

fn at(page: u64) -> u64 {
    X + page * PAGE_SIZE
}

/// What page `i` holds: words that compress to different sizes, and for every fifth page nothing that can be made smaller.
fn fill(i: u64, page: &mut [u8]) {
    let mut x = 0x9E37_79B9_7F4A_7C15 ^ i;
    for (n, word) in page.chunks_exact_mut(8).enumerate() {
        x ^= x << 13;
        x ^= x >> 7;
        x ^= x << 17;
        let random = i % 5 == 4 || n as u64 % 16 < i % 6;
        word.copy_from_slice(&if random { x } else { !i }.to_le_bytes());
    }
}

/// Stow all that can be. The first round only finds out what is in use.
fn stow_all(space: &AddressSpace, scratch: &mut stow::Scratch) -> u64 {
    let mut stowed = 0;
    for _ in 0..2 {
        let mut next = Some(0);
        while let Some(virt) = next {
            let n;
            (n, next) = space.stow_from(virt, scratch);
            stowed += n;
        }
    }
    stowed
}

pub fn test_stow() -> bool {
    let mut ok = true;
    let mut check = |what: &str, good: bool| {
        if !good {
            crate::test::line(format_args!("stow {what}"));
            ok = false;
        }
    };
    let mut scratch = stow::Scratch::new();
    let (mut wanted, mut got) = (alloc::vec![0; PAGE_SIZE as usize], alloc::vec![0; PAGE_SIZE as usize]);
    let before = stow::stats();
    let kept = crate::selftest::kept_frames();
    let (free, promised) = (frame::stats().1, frame::promised());
    {
        let Ok(space) = AddressSpace::new() else { return false };
        check("mapped", space.map_on_demand(X, PAGES + 4, true, LIMIT).is_ok());
        for i in 0..PAGES {
            fill(i, &mut wanted);
            check("written", space.copy_to_user(at(i), &wanted).is_ok());
        }
        // One of zeroes, one without access, one that was never touched and one to read.
        check("zeroes", space.copy_to_user(at(PAGES), &[0; 8]).is_ok());
        check("closed", space.copy_to_user(at(PAGES + 1), b"closed").is_ok() && space.protect(at(PAGES + 1), 1, Access::None).is_ok());
        check("to read", space.copy_to_user(at(PAGES + 3), b"to read").is_ok() && space.make_read_only(at(PAGES + 3), 1));
        let there = frame::stats().1;
        let stowed = stow_all(&space, &mut scratch);
        // Those that cannot be made smaller stay as long as there is no disk.
        let whole = PAGES / 5;
        check("how many", stowed == PAGES + 3 - whole);
        if stowed != PAGES + 3 - whole {
            crate::test::line(format_args!("stow stowed={stowed}"));
        }
        let stats = stow::stats();
        check("counted", stats.stowed - before.stowed == stowed - 1 && stats.in_memory > before.in_memory);
        // One more for the records, the first time.
        check("made free", frame::stats().1 + 1 >= there + stowed - (stats.in_memory - before.in_memory));
        check("gone", space.translate(at(0)).is_none() && space.pages() == PAGES + 4);

        // By the program and by the kernel, which each bring them back.
        check("touched", space.touch(at(1) + 5, false, false) && space.translate(at(1)).is_some_and(|(_, f)| f.write && !f.exec));
        for i in 0..PAGES {
            fill(i, &mut wanted);
            check("back", space.copy_from_user(at(i), &mut got).is_ok() && got == wanted);
        }
        check("zeroes back", space.copy_from_user(at(PAGES), &mut got).is_ok() && got.iter().all(|b| *b == 0));
        check("closed stays so", space.copy_from_user(at(PAGES + 1), &mut got).is_err() && !space.touch(at(PAGES + 1), false, false));
        check("opened", space.protect(at(PAGES + 1), 1, Access::Read).is_ok() && space.copy_from_user(at(PAGES + 1), &mut got).is_ok() && got.starts_with(b"closed"));
        check("still to read", space.copy_to_user(at(PAGES + 3), &[0]).is_err() && space.copy_from_user(at(PAGES + 3), &mut got).is_ok() && got.starts_with(b"to read"));
        check("all back", stow::stats().stowed == before.stowed && stow::stats().in_memory == before.in_memory);

        // A copy of the program, when its memory is stowed. Then neither can be until one of the two has pages of its own.
        stow_all(&space, &mut scratch);
        match space.copy(LIMIT) {
            Ok(copy) => {
                check("shared pages stay", stow_all(&space, &mut scratch) == 0 && stow_all(&copy, &mut scratch) == 0);
                fill(7, &mut wanted);
                check("copied", copy.copy_from_user(at(7), &mut got).is_ok() && got == wanted);
                check("the copy's own", copy.copy_to_user(at(7), b"own").is_ok() && stow_all(&copy, &mut scratch) == 1);
                check("the original", space.copy_from_user(at(7), &mut got).is_ok() && got == wanted);
                check("own back", copy.copy_from_user(at(7), &mut got).is_ok() && got.starts_with(b"own"));
            }
            Err(_) => check("copy", false),
        }
        // Nobody shares them any more.
        check("again", stow_all(&space, &mut scratch) > PAGES / 2);
        check("lent", space.lend(at(PAGES + 3), 1, LIMIT).is_ok());
        check("some unmapped", space.unmap_range(at(0), 3) == 3);
        check("mapped again", space.map_new(at(0), 1, MapFlags::RW, LIMIT).is_ok());
    }
    let after = stow::stats();
    check("nothing is left", after.stowed == before.stowed && after.in_memory == before.in_memory);
    stow::forget_records();
    check("promises", frame::promised() == promised);
    check("frames", frame::stats().1 + crate::selftest::kept_frames() >= free + kept);
    ok
}
