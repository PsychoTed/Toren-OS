// SPDX-License-Identifier: MIT OR Apache-2.0

#![cfg_attr(test, allow(dead_code))]

//! The output scale (`display.scale`, ADR-0033 section 8).
//!
//! The compositor lays out its desktop, title bars, menus and windows in
//! logical pixels. [`crate::display::Display`] multiplies by the scale when
//! it draws, and apps get physical buffer sizes plus the scale in every
//! `Configure`. One output, so one process-wide value. The event loop
//! changes it between two frames, and a window that has not answered yet is
//! drawn stretched meanwhile.

use core::sync::atomic::{AtomicU16, Ordering};
use toren_settings::Resolution;

static PERCENT: AtomicU16 = AtomicU16::new(100);
/// `display.resolution` in use, in percent.
static RESOLUTION: AtomicU16 = AtomicU16::new(100);

/// What a window's size and pixels were chosen for. A change of either gives it another size, or
/// other pixels at the same size.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Setup {
    pub percent: u16,
    pub resolution: u16,
}

impl Setup {
    pub fn current() -> Self {
        Self {
            percent: percent(),
            resolution: RESOLUTION.load(Ordering::Relaxed),
        }
    }
}

/// The desktop is drawn in this much of the screen's resolution.
pub fn set_resolution(part: Resolution) {
    RESOLUTION.store(part.of(100) as u16, Ordering::Relaxed);
}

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

pub fn from_buffer_at(physical: u32, percent: u16) -> u32 {
    (u64::from(physical) * 100).div_ceil(u64::from(percent.max(1))) as u32
}

/// The smallest logical rectangle that covers these buffer pixels.
pub fn covering(part: toren_gui_proto::Damage) -> crate::rect::Rect {
    covering_at(part, percent())
}

fn covering_at(part: toren_gui_proto::Damage, percent: u16) -> crate::rect::Rect {
    let (left, top) = (logical_at(part.x, percent), logical_at(part.y, percent));
    let right = from_buffer_at(part.x.saturating_add(part.width), percent);
    let bottom = from_buffer_at(part.y.saturating_add(part.height), percent);
    crate::rect::Rect(left, top, right - left, bottom - top)
}

/// A window-relative logical pointer position in buffer pixels.
pub fn pointer(logical: i32) -> i32 {
    (i64::from(logical) * i64::from(percent()) / 100) as i32
}

/// The smallest desktop, in logical pixels: the question about a trial, the menu and a window have
/// room there.
const LEAST: (u32, u32) = (480, 320);

/// `percent`, or the largest step below it that leaves a screen of `width` x `height` pixels room
/// for a desktop.
pub fn usable(percent: u16, width: u32, height: u32) -> u16 {
    let fits = |&step: &u16| {
        step <= percent && logical_at(width, step) >= LEAST.0 && logical_at(height, step) >= LEAST.1
    };
    let mut steps = toren_settings::Scale::STEPS.into_iter().rev();
    steps.find(fits).unwrap_or(100)
}

/// `part` of a screen of `width` x `height` pixels, or the next step above it that leaves room for a
/// desktop at 100 %.
pub fn roomy(part: Resolution, width: u32, height: u32) -> Resolution {
    let (least_width, least_height) = LEAST;
    let mut steps = Resolution::STEPS.into_iter().rev();
    let fits = steps.find_map(|step| {
        let step = Resolution::percent(step)?;
        let room = step.of(width) >= least_width && step.of(height) >= least_height;
        (room && step.of(width) >= part.of(width)).then_some(step)
    });
    fits.unwrap_or(Resolution::FULL)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_scale_never_leaves_the_desktop_without_room() {
        for (percent, width, height, used) in [
            (200, 3840, 2160, 200),
            (200, 1280, 800, 200),
            (200, 1024, 768, 200),
            (200, 800, 600, 150),
            (175, 800, 600, 150),
            (125, 800, 600, 125),
            (200, 640, 480, 125),
            (100, 320, 200, 100),
        ] {
            assert_eq!(usable(percent, width, height), used, "{width}x{height}");
        }
    }

    #[test]
    fn a_resolution_never_leaves_the_desktop_without_room() {
        for (percent, width, height, used) in [
            (50, 3840, 2160, 50),
            (67, 3840, 2160, 67),
            (50, 1280, 800, 50),
            (50, 1024, 768, 50),
            (50, 800, 600, 67),
            (50, 640, 480, 100),
            (50, 480, 320, 100),
            (50, 320, 200, 100),
        ] {
            let part = Resolution::percent(percent).unwrap();
            assert_eq!(
                Some(roomy(part, width, height)),
                Resolution::percent(used),
                "{width}x{height}"
            );
        }
    }

    #[test]
    fn a_covering_rectangle_leaves_no_buffer_pixel_out() {
        for percent in (100..=400).step_by(25) {
            // The window's own origin rounds too, at any logical position.
            for origin in 0..8 {
                for start in 0..60 {
                    for length in 1..20 {
                        let part = toren_gui_proto::Damage {
                            x: start,
                            y: 0,
                            width: length,
                            height: 1,
                        };
                        let crate::rect::Rect(x, _, width, _) = covering_at(part, percent);
                        // Where the compositor draws the buffer pixels, and
                        // what it repaints.
                        let base = physical_at(origin, percent);
                        let from = physical_at(origin + x, percent);
                        let to = physical_at(origin + x + width, percent);
                        assert!(
                            from <= base + start && base + start + length <= to,
                            "{start}+{length} at {origin}, {percent} %"
                        );
                    }
                }
            }
        }
    }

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
