// SPDX-License-Identifier: MIT OR Apache-2.0

//! Docked and floating desktop components (ADR-0028 section 6).
//!
//! Pure geometry: the compositor owns the live layout and asks the settings
//! writer to save a component's placement once, when a move ends.

use crate::{placement::Point, rect::Rect};
use toren_settings::{FRACTION, Placement};

/// Rows the secure attention marker owns at the top of every output.
pub const TRUST_MARGIN: u32 = 8;
/// Pointer travel before a press on a clickable component becomes a move.
const DRAG_THRESHOLD: u32 = 4;

/// The geometry one layout is resolved against.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Output {
    pub width: u32,
    pub height: u32,
    /// First row below the top bar; components dock into the bar above it.
    pub top: u32,
    pub panel_y: u32,
}

impl Output {
    /// The topmost row a floating component may use: below the top bar
    /// and never inside the trusted margin.
    pub fn floor(&self) -> u32 {
        self.top.max(TRUST_MARGIN)
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Release {
    /// The press did not start on this component.
    Ignored,
    /// A press and release without a move; clickable components act on it.
    Click,
    /// The component moved and needs one save.
    Moved(Placement),
    /// The component was dragged but ended where it started.
    Unchanged,
}

pub struct Component {
    pub placement: Placement,
    size: Point,
    clickable: bool,
    grab: Option<Grab>,
}

#[derive(Clone, Copy)]
struct Grab {
    offset: Point,
    start: Point,
    before: Placement,
    moving: bool,
}

impl Component {
    pub const fn new(size: Point, clickable: bool) -> Self {
        Self {
            placement: Placement::Docked,
            size,
            clickable,
            grab: None,
        }
    }

    /// Resolve the placement on `output`. Floating components are clamped
    /// fully on screen, below the top bar (and so below the trusted margin)
    /// and above the bottom panel. An output too small for that falls back
    /// to the dock, which keeps the Apps button reachable.
    pub fn rect(&self, output: Output, dock: Rect) -> Rect {
        let Point(width, height) = self.size;
        let (Placement::Free { x, y }, Some(max_x), Some(max_y)) = (
            self.placement,
            output.width.checked_sub(width),
            output
                .panel_y
                .checked_sub(height)
                .filter(|max| *max >= output.floor()),
        ) else {
            return dock;
        };
        let centre = |fraction: u16, extent: u32| {
            ((u64::from(fraction.min(FRACTION)) * u64::from(extent) + u64::from(FRACTION / 2))
                / u64::from(FRACTION)) as u32
        };
        let left = centre(x, output.width).saturating_sub(width / 2).min(max_x);
        let top = centre(y, output.height)
            .saturating_sub(height / 2)
            .clamp(output.floor(), max_y);
        Rect(left, top, width, height)
    }

    pub fn moving(&self) -> bool {
        self.grab.is_some_and(|grab| grab.moving)
    }

    pub fn press(&mut self, cursor: Point, rect: Rect) -> bool {
        if rect.intersect(Rect(cursor.0, cursor.1, 1, 1)).is_none() {
            return false;
        }
        self.grab = Some(Grab {
            offset: Point(cursor.0 - rect.0, cursor.1 - rect.1),
            start: cursor,
            before: self.placement,
            moving: !self.clickable,
        });
        true
    }

    /// Follow the pointer. Dropping onto the top bar docks the component.
    pub fn motion(&mut self, cursor: Point, output: Output, dock: Rect) {
        let Some(grab) = self.grab.as_mut() else {
            return;
        };
        if !grab.moving {
            let distance = cursor
                .0
                .abs_diff(grab.start.0)
                .max(cursor.1.abs_diff(grab.start.1));
            if distance < DRAG_THRESHOLD {
                return;
            }
            grab.moving = true;
        }
        if cursor.1 < output.top {
            self.placement = Placement::Docked;
            return;
        }
        let Point(width, height) = self.size;
        let left = cursor.0.saturating_sub(grab.offset.0);
        let top = cursor.1.saturating_sub(grab.offset.1);
        self.placement = free(left + width / 2, top + height / 2, output);
        // Store what is drawn, so the saved value restores the same pixels.
        let Rect(left, top, ..) = self.rect(output, dock);
        self.placement = free(left + width / 2, top + height / 2, output);
    }

    pub fn release(&mut self) -> Release {
        match self.grab.take() {
            None => Release::Ignored,
            Some(grab) if !grab.moving => Release::Click,
            Some(grab) if grab.before == self.placement => Release::Unchanged,
            Some(_) => Release::Moved(self.placement),
        }
    }
}

fn free(x: u32, y: u32, output: Output) -> Placement {
    let fraction = |value: u32, extent: u32| {
        let scaled = (u64::from(value) * u64::from(FRACTION) + u64::from(extent / 2))
            / u64::from(extent.max(1));
        scaled.min(u64::from(FRACTION)) as u16
    };
    Placement::Free {
        x: fraction(x, output.width),
        y: fraction(y, output.height),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const OUTPUT: Output = Output {
        width: 640,
        height: 480,
        top: 24,
        panel_y: 456,
    };
    const DOCK: Rect = Rect(448, 4, 192, 16);

    #[test]
    fn restored_positions_are_clamped_on_screen_and_below_the_top_bar() {
        let mut clock = Component::new(Point(192, 16), false);
        for (placement, expected) in [
            (Placement::Docked, DOCK),
            (Placement::Free { x: 0, y: 0 }, Rect(0, 24, 192, 16)),
            (
                Placement::Free {
                    x: FRACTION,
                    y: FRACTION,
                },
                Rect(448, 440, 192, 16),
            ),
            (
                Placement::Free { x: 5000, y: 5000 },
                Rect(224, 232, 192, 16),
            ),
            // Forged values past the output still land fully on screen.
            (
                Placement::Free {
                    x: u16::MAX,
                    y: u16::MAX,
                },
                Rect(448, 440, 192, 16),
            ),
        ] {
            clock.placement = placement;
            assert_eq!(clock.rect(OUTPUT, DOCK), expected, "{placement:?}");
        }
    }

    #[test]
    fn a_layout_that_cannot_fit_falls_back_to_the_dock() {
        let mut button = Component::new(Point(71, 24), true);
        button.placement = Placement::Free { x: 5000, y: 5000 };
        let tiny = Output {
            width: 64,
            height: 56,
            top: 24,
            panel_y: 32,
        };
        assert_eq!(button.rect(tiny, DOCK), DOCK);
        let short = Output {
            width: 640,
            height: 54,
            top: 24,
            panel_y: 30,
        };
        assert_eq!(button.rect(short, DOCK), DOCK);
    }

    #[test]
    fn every_dropped_pixel_position_restores_exactly() {
        for (width, height) in [(640, 480), (1280, 800), (1920, 1080), (2736, 1824)] {
            let output = Output {
                width,
                height,
                top: 24,
                panel_y: height - 24,
            };
            let mut button = Component::new(Point(71, 24), true);
            for left in 0..=width - 71 {
                let top = 24 + left % (output.panel_y - 24 - 24 + 1);
                button.placement = free(left + 35, top + 12, output);
                assert_eq!(
                    button.rect(output, DOCK),
                    Rect(left, top, 71, 24),
                    "{width}x{height} at {left},{top}"
                );
            }
        }
    }

    #[test]
    fn a_layout_scales_with_the_output_instead_of_keeping_pixels() {
        let mut clock = Component::new(Point(192, 16), false);
        clock.placement = Placement::Free { x: 7500, y: 2500 };
        let large = Output {
            width: 1280,
            height: 960,
            top: 24,
            panel_y: 936,
        };
        assert_eq!(clock.rect(OUTPUT, DOCK), Rect(384, 112, 192, 16));
        assert_eq!(clock.rect(large, DOCK), Rect(864, 232, 192, 16));
    }

    #[test]
    fn a_click_is_not_a_move_until_the_threshold() {
        let mut button = Component::new(Point(71, 24), true);
        let dock = Rect(0, 0, 71, 24);
        assert!(!button.press(Point(200, 200), dock));
        assert_eq!(button.release(), Release::Ignored);

        assert!(button.press(Point(8, 4), dock));
        button.motion(Point(11, 7), OUTPUT, dock);
        assert!(!button.moving());
        assert_eq!(button.placement, Placement::Docked);
        assert_eq!(button.release(), Release::Click);

        assert!(button.press(Point(8, 4), dock));
        button.motion(Point(8, 300), OUTPUT, dock);
        assert!(button.moving());
        let Release::Moved(placement) = button.release() else {
            panic!("a drag off the panel must move the button");
        };
        button.placement = placement;
        assert_eq!(button.rect(OUTPUT, dock), Rect(0, 296, 71, 24));

        // Dragging back onto the top bar docks it again.
        let rect = button.rect(OUTPUT, dock);
        assert!(button.press(Point(rect.0 + 1, rect.1 + 1), rect));
        button.motion(Point(10, 10), OUTPUT, dock);
        assert_eq!(button.release(), Release::Moved(Placement::Docked));
        assert_eq!(button.rect(OUTPUT, dock), dock);
    }

    #[test]
    fn dropping_on_the_bottom_panel_floats_above_it() {
        let mut clock = Component::new(Point(192, 16), false);
        assert!(clock.press(Point(500, 10), DOCK));
        clock.motion(Point(500, 470), OUTPUT, DOCK);
        assert!(matches!(
            clock.release(),
            Release::Moved(Placement::Free { .. })
        ));
        assert_eq!(clock.rect(OUTPUT, DOCK), Rect(448, 440, 192, 16));
    }

    #[test]
    fn a_drag_that_ends_where_it_started_needs_no_save() {
        let mut clock = Component::new(Point(192, 16), false);
        assert!(clock.press(Point(500, 10), DOCK));
        assert!(clock.moving());
        clock.motion(Point(500, 300), OUTPUT, DOCK);
        clock.motion(Point(500, 5), OUTPUT, DOCK);
        assert_eq!(clock.release(), Release::Unchanged);
    }

    #[test]
    fn dragging_to_the_corner_is_clamped_while_moving() {
        let mut clock = Component::new(Point(192, 16), false);
        assert!(clock.press(Point(460, 10), DOCK));
        clock.motion(Point(0, 30), OUTPUT, DOCK);
        assert_eq!(clock.rect(OUTPUT, DOCK), Rect(0, 24, 192, 16));
        clock.motion(Point(639, 455), OUTPUT, DOCK);
        assert_eq!(clock.rect(OUTPUT, DOCK), Rect(448, 440, 192, 16));
    }
}
