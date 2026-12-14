// SPDX-License-Identifier: MIT OR Apache-2.0

pub const COMMAND_ENTRIES: u64 = 16;
pub const EVENT_ENTRIES: u64 = 16;
pub const TRANSFER_ENTRIES: u64 = 16;
pub const TRANSFER_SLOTS: u64 = TRANSFER_ENTRIES - 1;
const DMA_PAGE_QUOTA: u32 = 512;
const MAX_DMA_MAPPING_PAGES: u32 = 256;

#[derive(Debug, PartialEq, Eq)]
pub enum AbortTimeout {
    Wait,
    Restart,
    Halt,
}

pub fn abort_timeout(now: u64, deadline: u64, running: bool) -> AbortTimeout {
    if now < deadline {
        AbortTimeout::Wait
    } else if running {
        AbortTimeout::Halt
    } else {
        AbortTimeout::Restart
    }
}

pub fn scratchpad_count(hcsparams2: u32) -> u32 {
    (((hcsparams2 >> 21) & 0x1f) << 5) | ((hcsparams2 >> 27) & 0x1f)
}

pub const SLOT_DMA_PAGES: u32 = 2;

pub fn slots_for_dma(scratchpads: u32, requested: u32) -> u32 {
    // One command/event page and, if needed, the scratchpad address array.
    let overhead = 1 + u32::from(scratchpads != 0);
    requested.min(
        DMA_PAGE_QUOTA
            .saturating_sub(overhead)
            .saturating_sub(scratchpads)
            / SLOT_DMA_PAGES,
    )
}

#[derive(Default)]
pub struct RecoveryBudget {
    start: u64,
    attempts: u8,
}

impl RecoveryBudget {
    pub fn allow(&mut self, now: u64) -> bool {
        const WINDOW_NS: u64 = 10_000_000_000;
        if self.attempts == 0 || now.saturating_sub(self.start) >= WINDOW_NS {
            self.start = now;
            self.attempts = 0;
        }
        if self.attempts == 3 {
            return false;
        }
        self.attempts += 1;
        true
    }
}

pub fn scratchpad_chunk(remaining: u32) -> u32 {
    debug_assert!(remaining != 0);
    1 << remaining.ilog2().min(MAX_DMA_MAPPING_PAGES.ilog2())
}

pub struct Cursor {
    pub index: u64,
    pub cycle: u32,
    pub wrapped: bool,
}

impl Cursor {
    pub const fn new() -> Self {
        Self {
            index: 0,
            cycle: 1,
            wrapped: false,
        }
    }

    pub fn advance(&mut self, entries: u64) {
        self.index += 1;
        if self.index == entries {
            self.index = 0;
            self.cycle ^= 1;
            self.wrapped = true;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn abort_watchdog_handles_stuck_running_and_missing_stop_event() {
        assert_eq!(abort_timeout(4, 5, true), AbortTimeout::Wait);
        assert_eq!(abort_timeout(4, 5, false), AbortTimeout::Wait);
        assert_eq!(abort_timeout(5, 5, true), AbortTimeout::Halt);
        assert_eq!(abort_timeout(5, 5, false), AbortTimeout::Restart);
    }

    #[test]
    fn recovery_is_limited_across_endpoints_until_the_window_expires() {
        let mut slot = RecoveryBudget::default();
        let mut other_slot = RecoveryBudget::default();
        assert!(slot.allow(1));
        assert!(slot.allow(2));
        assert!(slot.allow(3));
        assert!(!slot.allow(10_000_000_000));
        assert!(other_slot.allow(4));
        assert!(slot.allow(10_000_000_001));
    }

    #[test]
    fn split_scratchpad_field_and_mapping_limit() {
        assert_eq!(scratchpad_count((3 << 21) | (7 << 27) | (1 << 26)), 103);
        assert_eq!(scratchpad_count((31 << 21) | (31 << 27)), 1023);
        for (pads, slots) in [
            (502, 4),
            (503, 3),
            (504, 3),
            (505, 2),
            (506, 2),
            (507, 1),
            (508, 1),
            (509, 0),
            (1023, 0),
        ] {
            assert_eq!(slots_for_dma(pads, 4), slots);
        }
        assert_eq!(slots_for_dma(0, 2), 2);
        let mut pages = 510;
        for chunk in [256, 128, 64, 32, 16, 8, 4, 2] {
            assert_eq!(scratchpad_chunk(pages), chunk);
            pages -= chunk;
        }
        assert_eq!(pages, 0);
    }

    #[test]
    fn ring_limits_and_cycle_bits() {
        for entries in [COMMAND_ENTRIES - 1, EVENT_ENTRIES, TRANSFER_SLOTS] {
            let mut cursor = Cursor::new();
            for step in 0..=entries * 3 {
                assert_eq!(cursor.index, step % entries);
                assert_eq!(cursor.cycle, 1 ^ ((step / entries) % 2) as u32);
                assert_eq!(cursor.wrapped, step >= entries);
                cursor.advance(entries);
            }
        }
    }
}
