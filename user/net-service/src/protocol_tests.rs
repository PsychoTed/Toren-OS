// SPDX-License-Identifier: MIT OR Apache-2.0

use crate::protocol::*;
use core::sync::atomic::{AtomicBool, AtomicU64, Ordering};

fn state(number: u32) -> SocketState {
    SocketState {
        state: number,
        reason: number.wrapping_add(1),
        can: number.wrapping_add(2),
        waiting: number.wrapping_add(3),
        room: number.wrapping_add(4),
        came: number.wrapping_add(5),
        went: number.wrapping_add(6),
    }
}

#[test]
fn a_state_in_memory_is_the_one_that_was_written() {
    let page = [const { AtomicU64::new(0) }; STATE_WORDS];
    assert_eq!(read_state(&page), None);
    for number in [0, 7, u32::MAX] {
        write_state(&page, Some(&state(number)));
        assert_eq!(read_state(&page), Some(state(number)));
    }
    write_state(&page, None);
    assert_eq!(read_state(&page), None);
    write_state(&page, Some(&state(1)));
    // While it changes, and when the service is gone.
    let turn = page[0].fetch_add(1, Ordering::Relaxed);
    assert_eq!(read_state(&page), None);
    page[0].store(turn, Ordering::Relaxed);
    assert_eq!(read_state(&page), Some(state(1)));
    page.iter()
        .for_each(|word| word.store(0, Ordering::Relaxed));
    assert_eq!(read_state(&page), None);
}

#[test]
fn a_state_is_never_a_mixture() {
    let page = [const { AtomicU64::new(0) }; STATE_WORDS];
    let done = AtomicBool::new(false);
    std::thread::scope(|scope| {
        scope.spawn(|| {
            for number in 0..200_000 {
                write_state(&page, Some(&state(number)));
            }
            done.store(true, Ordering::Release);
        });
        let mut last = 0;
        while !done.load(Ordering::Acquire) {
            if let Some(read) = read_state(&page) {
                assert_eq!(read, state(read.state));
                assert!(read.state >= last);
                last = read.state;
            }
        }
    });
    assert_eq!(read_state(&page), Some(state(199_999)));
}
