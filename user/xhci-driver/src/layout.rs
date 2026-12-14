// SPDX-License-Identifier: MIT OR Apache-2.0

pub const COMMAND_ENTRIES: u64 = 16;
pub const EVENT_ENTRIES: u64 = 16;
pub const TRANSFER_ENTRIES: u64 = 16;
pub const TRANSFER_SLOTS: u64 = TRANSFER_ENTRIES - 1;
const DMA_PAGE_QUOTA: u32 = 512;
const MAX_DMA_MAPPING_PAGES: u32 = 256;

pub fn scratchpad_count(hcsparams2: u32) -> u32 {
    (((hcsparams2 >> 21) & 0x1f) << 5) | ((hcsparams2 >> 27) & 0x1f)
}

pub fn scratchpads_fit(count: u32) -> bool {
    // Command/event structures, scratchpad address array and two EP0 pages.
    count <= DMA_PAGE_QUOTA - 4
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
    fn split_scratchpad_field_and_mapping_limit() {
        assert_eq!(scratchpad_count((3 << 21) | (7 << 27) | (1 << 26)), 103);
        assert_eq!(scratchpad_count((31 << 21) | (31 << 27)), 1023);
        assert!(scratchpads_fit(508));
        assert!(!scratchpads_fit(509));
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
