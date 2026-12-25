// SPDX-License-Identifier: MIT OR Apache-2.0

pub const COMMAND_ENTRIES: u64 = 16;
/// Room for every transfer that can be under way, commands and port changes.
pub const EVENT_ENTRIES: u64 = 128;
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

/// How many slots to enable when the network adapter and the driver VM want `extra` pages: slots give way to them
/// down to `FEWEST_SLOTS`.
pub fn slots_beside(scratchpads: u32, requested: u32, extra: u32) -> u32 {
    const FEWEST_SLOTS: u32 = 4;
    let beside = slots_for_dma(scratchpads.saturating_add(extra), requested);
    if beside >= FEWEST_SLOTS {
        beside
    } else {
        slots_for_dma(scratchpads, requested.min(FEWEST_SLOTS))
    }
}

/// Whether the DMA quota has room for `extra` pages beside the slots.
pub fn dma_room(scratchpads: u32, slots: u32, extra: u32) -> bool {
    let used = 1 + u32::from(scratchpads != 0) + scratchpads + slots * SLOT_DMA_PAGES;
    used + extra <= DMA_PAGE_QUOTA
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
        assert!(dma_room(0, 4, 8) && dma_room(494, 4, 8) && !dma_room(495, 4, 8));
        assert_eq!(slots_beside(0, 16, 40), 16);
        assert_eq!(slots_beside(0, 2, 40), 2);
        for pads in 0..=1023 {
            // Never fewer than the four that there is always room for, and the extra pages fit wherever they fit beside four.
            let slots = slots_beside(pads, 16, 40);
            assert!(slots >= slots_for_dma(pads, 4));
            assert_eq!(dma_room(pads, slots, 40), dma_room(pads, 4, 40));
        }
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

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum RecoveryStep {
    Start {
        code: u32,
    },
    Prepared {
        clear_halt: bool,
    },
    WaitStop {
        clear_halt: bool,
    },
    WaitClear {
        setup: u64,
        status: u64,
        hold_for_probe: bool,
    },
    WaitDequeue,
    WaitDrop {
        entries: u32,
    },
}

#[derive(Debug, PartialEq, Eq)]
pub enum CommandProgress {
    Continue(RecoveryStep),
    Rearm,
    Drop { entries: u32 },
}

impl RecoveryStep {
    pub fn active_deadline(self, deadline: Option<u64>) -> Option<u64> {
        match self {
            Self::Start { .. } | Self::Prepared { .. } => None,
            _ => deadline,
        }
    }

    pub fn on_command(self) -> Option<CommandProgress> {
        match self {
            Self::WaitStop { clear_halt } => {
                Some(CommandProgress::Continue(Self::Prepared { clear_halt }))
            }
            Self::WaitDequeue => Some(CommandProgress::Rearm),
            Self::WaitDrop { entries } => Some(CommandProgress::Drop { entries }),
            _ => None,
        }
    }

    pub fn on_control(self, pointer: u64, code: u32, residual: u32) -> Option<Self> {
        let Self::WaitClear {
            setup,
            status,
            hold_for_probe,
        } = self
        else {
            return None;
        };
        if hold_for_probe && (pointer == setup || pointer == status) {
            return Some(self);
        }
        (pointer == status && code == 1 && residual == 0)
            .then_some(Self::Prepared { clear_halt: false })
    }
}

/// A Stopped (26) or Stopped - Length Invalid (27) transfer event that answers our own Stop
/// Endpoint. `pending` is the TRB that was armed when the Stop was issued; `ring` is the
/// endpoint's transfer ring. If the Stop hits an idle endpoint, or races with a TD that just
/// completed, the controller reports another TRB of the same ring (DOS-158), so any pointer on
/// that ring is accepted while a Stop is outstanding. A pointer outside the ring is not ours.
pub fn stopped_transfer(
    pending: Option<u64>,
    ring: core::ops::Range<u64>,
    pointer: u64,
    code: u32,
) -> bool {
    matches!(code, 26 | 27) && pending.is_some() && ring.contains(&pointer)
}

#[cfg(test)]
mod recovery_tests {
    use super::*;

    #[test]
    fn queued_recovery_has_no_hardware_deadline() {
        let queued = RecoveryStep::Start { code: 6 };
        assert_eq!(queued.active_deadline(Some(150)), None);
        assert_eq!(
            RecoveryStep::Prepared { clear_halt: false }.active_deadline(Some(150)),
            None
        );
        assert_eq!(
            RecoveryStep::WaitStop { clear_halt: true }.active_deadline(Some(150)),
            Some(150)
        );
        assert_eq!(
            RecoveryStep::WaitDequeue.active_deadline(Some(300)),
            Some(300)
        );
    }

    #[test]
    fn recovery_completions_clear_halt_then_rearm_or_drop() {
        assert_eq!(
            RecoveryStep::WaitStop { clear_halt: true }.on_command(),
            Some(CommandProgress::Continue(RecoveryStep::Prepared {
                clear_halt: true
            }))
        );
        let clear = RecoveryStep::WaitClear {
            setup: 0x100,
            status: 0x110,
            hold_for_probe: false,
        };
        assert_eq!(clear.on_control(0x100, 1, 0), None);
        assert_eq!(clear.on_control(0x110, 6, 0), None);
        assert_eq!(
            clear.on_control(0x110, 1, 0),
            Some(RecoveryStep::Prepared { clear_halt: false })
        );
        assert_eq!(
            RecoveryStep::WaitDequeue.on_command(),
            Some(CommandProgress::Rearm)
        );
        assert_eq!(
            RecoveryStep::WaitDrop { entries: 3 }.on_command(),
            Some(CommandProgress::Drop { entries: 3 })
        );
        assert_eq!(clear.on_command(), None);
    }

    #[test]
    fn stop_accepts_only_stop_codes_on_this_ring_while_a_stop_is_outstanding() {
        let ring = 0x100..0x100 + TRANSFER_ENTRIES * 16;
        for code in [26, 27] {
            assert!(stopped_transfer(Some(0x100), ring.clone(), 0x100, code));
        }
        assert!(!stopped_transfer(Some(0x100), ring.clone(), 0x100, 1));
        assert!(!stopped_transfer(Some(0x100), ring.clone(), 0x100, 13));
        assert!(!stopped_transfer(None, ring.clone(), 0x100, 26));
        assert!(!stopped_transfer(Some(0x100), ring.clone(), 0xf0, 26));
        assert!(!stopped_transfer(Some(0x100), ring.clone(), ring.end, 27));
    }

    #[test]
    fn stop_on_idle_endpoint_reports_next_trb_and_is_tolerated() {
        // DOS-158: Stop Endpoint on an idle ring, or just after the armed TD completed, reports
        // Stopped - Length Invalid at the next TRB (or the link TRB), not the armed one.
        let ring = 0x100..0x100 + TRANSFER_ENTRIES * 16;
        assert!(stopped_transfer(Some(0x100), ring.clone(), 0x110, 27));
        assert!(stopped_transfer(Some(0x100), ring.clone(), 0x110, 26));
        let link = ring.start + TRANSFER_SLOTS * 16;
        assert!(stopped_transfer(Some(0x100), ring, link, 27));
    }
}
