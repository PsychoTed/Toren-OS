// SPDX-License-Identifier: MIT OR Apache-2.0

#![cfg_attr(test, allow(dead_code))]

//! The output scale (`display.scale`, ADR-0033 section 8).
//!
//! The compositor lays out its desktop, title bars, menus and windows in
//! logical pixels. [`crate::display::Display`] multiplies by the scale when
//! it draws, and apps get physical buffer sizes plus the scale in every
//! `Configure`. One output, so one process-wide value, set before the
//! first layout.

use core::sync::atomic::{AtomicU16, Ordering};

static PERCENT: AtomicU16 = AtomicU16::new(100);

/// The scale in percent (100 = one physical pixel per logical pixel).
pub fn percent() -> u16 {
    PERCENT.load(Ordering::Relaxed)
}

/// Set the scale; values outside 100-400 are ignored.
pub fn set(percent: u16) {
    if toren_gui_proto::valid_scale(percent) {
        PERCENT.store(percent, Ordering::Relaxed);
    }
}

/// A logical coordinate or edge in physical pixels (rounded down, so the
/// edges of adjacent rectangles meet without gaps).
pub fn physical(logical: u32) -> u32 {
    physical_at(logical, percent())
}

fn physical_at(logical: u32, percent: u16) -> u32 {
    (u64::from(logical) * u64::from(percent) / 100).min(u64::from(u32::MAX)) as u32
}

/// A physical length in whole logical pixels (rounded down).
pub fn logical(physical: u32) -> u32 {
    logical_at(physical, percent())
}

fn logical_at(physical: u32, percent: u16) -> u32 {
    (u64::from(physical) * 100 / u64::from(percent.max(1))) as u32
}

/// The physical buffer for a window `logical` pixels wide or high.
pub fn buffer(logical: u32) -> u32 {
    physical(logical).max(1)
}

/// The logical length of a window whose buffer is `physical` pixels: the
/// inverse of [`buffer`] (rounded up, so `from_buffer(buffer(n)) == n`).
pub fn from_buffer(physical: u32) -> u32 {
    from_buffer_at(physical, percent())
}

fn from_buffer_at(physical: u32, percent: u16) -> u32 {
    (u64::from(physical) * 100).div_ceil(u64::from(percent.max(1))) as u32
}

/// A window-relative logical pointer position in buffer pixels.
pub fn pointer(logical: i32) -> i32 {
    (i64::from(logical) * i64::from(percent()) / 100) as i32
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn edges_round_down_and_lengths_round_trip_at_whole_scales() {
        assert_eq!(physical_at(16, 150), 24);
        assert_eq!(physical_at(5, 150), 7);
        assert_eq!(logical_at(1920, 150), 1280);
        assert_eq!(logical_at(1920, 125), 1536);
        assert_eq!(physical_at(1536, 125), 1920);
        assert_eq!(physical_at(77, 100), 77);
        // Adjacent rectangles share their physical edge.
        let (a, b) = (physical_at(10, 175), physical_at(10 + 7, 175));
        assert_eq!((a, b), (17, 29));
        for percent in [100, 125, 150, 175, 200] {
            for length in 1..2000 {
                let buffer = physical_at(length, percent);
                assert_eq!(
                    from_buffer_at(buffer, percent),
                    length,
                    "{length} at {percent}"
                );
            }
        }
    }
}
