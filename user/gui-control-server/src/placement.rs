// SPDX-License-Identifier: MIT OR Apache-2.0

use toren_gui_proto::SizeSpec;

pub const TITLE: u32 = 24;
/// Rows above and below the work area kept free for the default row of
/// desktop components (ADR-0031 section 1): an 8-pixel margin, a 24-pixel
/// component and another 8-pixel margin. Windows stay between them; a
/// floating component may still sit anywhere, drawn above the windows.
pub const TOP_ROW: u32 = 40;
pub const BOTTOM_ROW: u32 = 40;
pub const TASK: u32 = 72;
pub const WIDTH: u32 = 192;
pub const HEIGHT: u32 = 80;
/// The largest window buffer, in bytes: one pixel arena of the shared
/// mapping window (gui-control-pixels.rs).
pub const MAX_WINDOW_BYTES: u32 = 16 << 20;
/// Physical pixels per logical pixel (ADR-0033 section 8). One until
/// outputs report a scale.
pub const SCALE: u32 = 1;
/// The smallest window content: room for the title-bar controls.
const FLOOR: Point = Point(64, 16);
const SLOTS: usize = 8;
const GRIP: u32 = 8;

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct Point(pub u32, pub u32);

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct Frame {
    pub origin: Point,
    pub extent: Point,
}

/// A window's content size and the range the user may resize it in, in
/// physical pixels. Equal min and max: the window cannot be resized.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct Limits {
    pub extent: Point,
    pub min: Point,
    pub max: Point,
}

impl Limits {
    pub const fn fixed(extent: Point) -> Self {
        Self {
            extent,
            min: extent,
            max: extent,
        }
    }

    #[cfg(test)]
    fn with_extent(self, extent: Point) -> Self {
        Self { extent, ..self }
    }

    fn resizable(&self) -> bool {
        self.min != self.max
    }
}

#[derive(Clone, Copy)]
struct ResizeDrag {
    slot: usize,
    cursor: Point,
    frame: Frame,
    horizontal: i32,
    vertical: i32,
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Control {
    Close,
    Minimize,
}

#[derive(Clone, Copy)]
struct Window {
    origin: Point,
    minimized: bool,
    /// A resize sent to the app and not yet committed by its frame.
    pending: Option<Frame>,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Action {
    None,
    Close(usize),
    Resize(usize, Frame),
}

pub struct Placement {
    size: Point,
    /// The limits of a window whose app sent no size wish.
    default: Limits,
    limits: [Limits; SLOTS],
    resizing: Option<ResizeDrag>,
    cursor: Point,
    windows: [Option<Window>; SLOTS],
    order: [usize; SLOTS],
    focus: Option<usize>,
    drag: Option<(usize, Point)>,
    left_down: bool,
    armed: Option<(usize, Control)>,
}

impl Placement {
    #[cfg(test)]
    pub fn new(width: u32, height: u32, count: usize) -> Option<Self> {
        Self::with_extent(width, height, count, Point(WIDTH, HEIGHT))
    }

    pub fn with_extent(width: u32, height: u32, count: usize, extent: Point) -> Option<Self> {
        if extent.0 < WIDTH
            || extent.1 < HEIGHT
            || width < extent.0
            || height
                .checked_sub(TOP_ROW + TITLE + BOTTOM_ROW)
                .is_none_or(|body| body < extent.1)
            || count > SLOTS
            || (count as u32) * TASK + WIDTH > width
        {
            return None;
        }
        let default = Limits::fixed(extent);
        Some(Self {
            size: Point(width, height),
            default,
            limits: [default; SLOTS],
            resizing: None,
            cursor: Point(0, 0),
            windows: [None; SLOTS],
            order: core::array::from_fn(|slot| slot),
            focus: None,
            drag: None,
            left_down: false,
            armed: None,
        })
    }

    /// Give windows without a size wish this extent, resizable between
    /// min and max, when the output has room for it and the grips.
    pub fn resizable_default(&mut self, extent: Point, min: Point, max: Point) {
        if min.0 <= extent.0
            && min.1 <= extent.1
            && max.0 >= extent.0
            && max.1 >= extent.1
            && self.size.0 >= extent.0 + 2 * GRIP
            && self.work_bottom() >= TOP_ROW + extent.1 + TITLE + 2 * GRIP
        {
            self.default = Limits { extent, min, max };
            for (slot, limits) in self.limits.iter_mut().enumerate() {
                if self.windows[slot].is_none() {
                    *limits = self.default;
                }
            }
        }
    }

    /// The limits for an app's size wish (ADR-0033 section 8): logical
    /// pixels times the scale, clamped to the work area, the buffer limit
    /// and the smallest size that keeps the title-bar controls.
    pub fn fit(&self, spec: SizeSpec) -> Limits {
        let physical = |width: u32, height: u32| {
            Point(width.saturating_mul(SCALE), height.saturating_mul(SCALE))
        };
        let work = self.work_bottom().saturating_sub(TOP_ROW + TITLE);
        let room_width = self.size.0.saturating_sub(2 * GRIP).max(FLOOR.0);
        let wished = physical(spec.max.width, spec.max.height);
        let max_width = match wished.0 {
            0 => room_width,
            width => width.clamp(FLOOR.0, room_width),
        };
        let room_height = work
            .saturating_sub(2 * GRIP)
            .min(MAX_WINDOW_BYTES / 4 / max_width)
            .max(FLOOR.1);
        let max_height = match wished.1 {
            0 => room_height,
            height => height.clamp(FLOOR.1, room_height),
        };
        let max = Point(max_width, max_height);
        let min = physical(spec.min.width, spec.min.height);
        let min = Point(min.0.clamp(FLOOR.0, max.0), min.1.clamp(FLOOR.1, max.1));
        let extent = physical(spec.default.width, spec.default.height);
        Limits {
            extent: Point(extent.0.clamp(min.0, max.0), extent.1.clamp(min.1, max.1)),
            min,
            max,
        }
    }

    /// Set the size of a window before it opens.
    pub fn set_limits(&mut self, slot: usize, limits: Limits) {
        if self.windows[slot].is_none() {
            self.limits[slot] = limits;
        } else {
            // An open window keeps its size; only the range changes.
            let extent = self.limits[slot].extent;
            self.limits[slot] = Limits { extent, ..limits };
        }
    }

    #[cfg(test)]
    pub fn limits(&self, slot: usize) -> Limits {
        self.limits[slot]
    }

    pub fn extent(&self, slot: usize) -> Point {
        self.limits[slot].extent
    }

    /// The largest window extent any slot can have.
    #[cfg_attr(test, allow(dead_code))]
    pub fn largest(&self) -> Point {
        self.limits.iter().fold(Point(0, 0), |Point(w, h), limits| {
            Point(w.max(limits.max.0), h.max(limits.max.1))
        })
    }

    pub fn pending_resize(&mut self, slot: usize, frame: Frame) {
        if let Some(window) = &mut self.windows[slot] {
            window.pending = Some(frame);
        }
    }

    /// A frame of `extent` arrived: apply the pending resize it answers,
    /// or adopt a size the compositor sent without a drag. Returns the old
    /// frame when the window changed and is visible.
    pub fn commit_resize(&mut self, slot: usize, extent: Point) -> Option<Frame> {
        let window = self.windows[slot].as_mut()?;
        let old = Frame {
            origin: window.origin,
            extent: self.limits[slot].extent,
        };
        let minimized = window.minimized;
        match window.pending.filter(|frame| frame.extent == extent) {
            Some(next) => {
                window.origin = next.origin;
                window.pending = None;
                self.limits[slot].extent = extent;
            }
            None if extent != old.extent => {
                self.limits[slot].extent = extent;
                let origin = self.clamp(slot, old.origin);
                if let Some(window) = &mut self.windows[slot] {
                    window.origin = origin;
                }
            }
            None => return None,
        }
        (!minimized).then_some(old)
    }

    pub fn open(&mut self, slot: usize) {
        if self.windows[slot].is_none() {
            let offset = 16 + slot as u32 * 24;
            self.windows[slot] = Some(Window {
                origin: self.clamp(slot, Point(offset, TOP_ROW + offset)),
                minimized: false,
                pending: None,
            });
        }
    }

    pub fn remove(&mut self, slot: usize) {
        self.windows[slot] = None;
        self.limits[slot] = self.default;
        if self.resizing.is_some_and(|drag| drag.slot == slot) {
            self.resizing = None;
        }
        if self.armed.is_some_and(|(armed, _)| armed == slot) {
            self.armed = None;
        }
        if self.focus == Some(slot) {
            self.focus = None;
        }
        if self.drag.is_some_and(|(dragged, _)| dragged == slot) {
            self.drag = None;
        }
    }
    /// A dock click on a window's entry: restore and raise it, or minimize
    /// it when it is already the focused, visible window.
    pub fn toggle_window(&mut self, slot: usize) {
        match self.windows[slot] {
            Some(Window {
                minimized: false, ..
            }) if self.focus == Some(slot) => {
                if let Some(window) = &mut self.windows[slot] {
                    window.minimized = true;
                }
                self.focus = None;
            }
            Some(_) => self.focus_window(slot),
            None => {}
        }
    }

    pub fn minimized(&self, slot: usize) -> bool {
        self.windows[slot].is_some_and(|window| window.minimized)
    }

    pub fn focus_window(&mut self, slot: usize) {
        if let Some(window) = &mut self.windows[slot] {
            window.minimized = false;
            self.raise(slot);
        }
    }

    pub fn switch_window(&mut self) {
        let start = self.focus.map_or(0, |slot| slot + 1);
        if let Some(slot) = (start..start + SLOTS)
            .map(|slot| slot % SLOTS)
            .find(|&slot| self.windows[slot].is_some())
        {
            self.focus_window(slot);
        }
    }

    pub fn focus(&self) -> Option<usize> {
        self.focus
    }
    pub fn order(&self) -> [usize; SLOTS] {
        self.order
    }
    pub fn cursor(&self) -> Point {
        self.cursor
    }
    /// The first row below the work area.
    pub fn work_bottom(&self) -> u32 {
        self.size.1 - BOTTOM_ROW
    }

    pub fn origin(&self, slot: usize) -> Option<Point> {
        self.windows[slot]
            .filter(|window| !window.minimized)
            .map(|window| window.origin)
    }

    /// The cursor relative to a window's content (below its title bar).
    pub fn relative(&self, slot: usize) -> Option<(i32, i32)> {
        let Point(left, top) = self.origin(slot)?;
        let Point(x, y) = self.cursor;
        Some((
            i32::try_from(i64::from(x) - i64::from(left)).ok()?,
            i32::try_from(i64::from(y) - i64::from(top) - i64::from(TITLE)).ok()?,
        ))
    }

    /// The focused window whose content is under the cursor, unless the
    /// compositor is moving or resizing a window.
    pub fn content_under(&self) -> Option<usize> {
        if self.drag.is_some() || self.resizing.is_some() {
            return None;
        }
        let slot = self.hit().filter(|&slot| Some(slot) == self.focus)?;
        let (_, y) = self.relative(slot)?;
        (y >= 0).then_some(slot)
    }

    pub fn has_window(&self, slot: usize) -> bool {
        self.windows[slot].is_some()
    }

    fn clamp(&self, slot: usize, Point(x, y): Point) -> Point {
        let limits = self.limits[slot];
        let inset = if limits.resizable() { GRIP } else { 0 };
        let Point(width, height) = limits.extent;
        // A window too large for the room left by the grips keeps its
        // grip margin on the top-left side.
        let right = self.size.0.saturating_sub(width + inset).max(inset);
        let bottom = self
            .work_bottom()
            .saturating_sub(height + TITLE + inset)
            .max(TOP_ROW + inset);
        Point(x.clamp(inset, right), y.clamp(TOP_ROW + inset, bottom))
    }

    pub fn motion(&mut self, axis: u16, delta: i32) {
        let Point(x, y) = self.cursor;
        self.cursor = match axis {
            0 => Point(x.saturating_add_signed(delta).min(self.size.0 - 1), y),
            1 => Point(x, y.saturating_add_signed(delta).min(self.size.1 - 1)),
            _ => return,
        };
        if let Some((slot, Point(dx, dy))) = self.drag {
            let origin = self.clamp(
                slot,
                Point(
                    self.cursor.0.saturating_sub(dx),
                    self.cursor.1.saturating_sub(dy),
                ),
            );
            if let Some(window) = &mut self.windows[slot] {
                window.origin = origin;
            }
        }
    }

    pub fn button(&mut self, pressed: bool) -> Action {
        if self.left_down == pressed {
            return Action::None;
        }
        self.left_down = pressed;
        if !pressed {
            self.drag = None;
            if let Some(drag) = self.resizing.take() {
                let frame = self.resize_frame(drag);
                return if frame.extent == drag.frame.extent {
                    Action::None
                } else {
                    Action::Resize(drag.slot, frame)
                };
            }
            let Some((slot, control)) = self.armed.take() else {
                return Action::None;
            };
            if self.hit() != Some(slot) || self.control(slot) != Some(control) {
                return Action::None;
            }
            return match control {
                Control::Close => Action::Close(slot),
                Control::Minimize => {
                    if let Some(window) = &mut self.windows[slot] {
                        window.minimized = true;
                    }
                    self.focus = None;
                    Action::None
                }
            };
        }
        let Point(x, y) = self.cursor;
        if let Some(drag) = self.resize_handle() {
            self.raise(drag.slot);
            self.resizing = Some(drag);
            return Action::None;
        }
        let Some(slot) = self.hit() else {
            self.focus = None;
            return Action::None;
        };
        self.raise(slot);
        if let Some(control) = self.control(slot) {
            self.armed = Some((slot, control));
        } else if self.windows[slot].is_some_and(|window| window.pending.is_none())
            && let Some(Point(left, top)) = self.origin(slot)
            && y < top + TITLE
        {
            self.drag = Some((slot, Point(x - left, y - top)));
        }
        Action::None
    }

    /// The grip under the cursor: within GRIP pixels outside the frame of
    /// a resizable window, unless a window above covers that spot.
    fn resize_handle(&self) -> Option<ResizeDrag> {
        let Point(x, y) = self.cursor;
        for slot in self.order.iter().rev().copied() {
            let Some(origin) = self.origin(slot) else {
                continue;
            };
            let Point(left, top) = origin;
            let Point(width, height) = self.limits[slot].extent;
            let (right, bottom) = (left + width, top + TITLE + height);
            if x >= left && x < right && y >= top && y < bottom {
                return None;
            }
            if !self.limits[slot].resizable()
                || self.windows[slot].is_some_and(|window| window.pending.is_some())
                || x + GRIP < left
                || x >= right + GRIP
                || y + GRIP < top
                || y >= bottom + GRIP
            {
                continue;
            }
            let side = |at: u32, low: u32, high: u32| {
                if at < low {
                    -1
                } else if at >= high {
                    1
                } else {
                    0
                }
            };
            return Some(ResizeDrag {
                slot,
                cursor: self.cursor,
                frame: Frame {
                    origin,
                    extent: Point(width, height),
                },
                horizontal: side(x, left, right),
                vertical: side(y, top, bottom),
            });
        }
        None
    }

    fn resize_frame(&self, drag: ResizeDrag) -> Frame {
        fn axis(
            start: u32,
            length: u32,
            delta: i32,
            edge: i32,
            limits: (u32, u32, u32, u32),
            cell: u32,
        ) -> (u32, u32) {
            if edge == 0 {
                return (start, length);
            }
            let (low, limit, minimum, maximum) = limits;
            let available = if edge < 0 {
                start + length - GRIP - low
            } else {
                limit - GRIP - start
            };
            // The title bar is decoration, so quantize from the minimum
            // usable content size, not from an outer size of zero.
            let snap = |length: u32| minimum + length.saturating_sub(minimum) / cell * cell;
            let max = snap(available.min(maximum));
            let size = snap(length.saturating_add_signed(delta.saturating_mul(edge))).min(max);
            (
                if edge < 0 {
                    start + length - size
                } else {
                    start
                },
                size,
            )
        }
        let Limits {
            min: Point(min_width, min_height),
            max: Point(max_width, max_height),
            ..
        } = self.limits[drag.slot];
        let delta = |now: u32, before: u32| (now as i32).saturating_sub(before as i32);
        let Frame {
            origin: Point(x, y),
            extent: Point(width, height),
        } = drag.frame;
        let (left, width) = axis(
            x,
            width,
            delta(self.cursor.0, drag.cursor.0),
            drag.horizontal,
            (0, self.size.0, min_width, max_width),
            8,
        );
        let (top, outer_height) = axis(
            y,
            height + TITLE,
            delta(self.cursor.1, drag.cursor.1),
            drag.vertical,
            (
                TOP_ROW,
                self.work_bottom(),
                min_height + TITLE,
                max_height + TITLE,
            ),
            16,
        );
        Frame {
            origin: Point(left, top),
            extent: Point(width, outer_height - TITLE),
        }
    }

    pub fn resize_cursor(&self) -> Option<(i32, i32)> {
        let drag = self.resizing.or_else(|| self.resize_handle())?;
        Some((drag.horizontal, drag.vertical))
    }

    fn hit(&self) -> Option<usize> {
        let Point(x, y) = self.cursor;
        self.order.iter().rev().copied().find(|&slot| {
            let Point(width, height) = self.limits[slot].extent;
            self.origin(slot).is_some_and(|Point(left, top)| {
                x >= left && x < left + width && y >= top && y < top + TITLE + height
            })
        })
    }

    fn control(&self, slot: usize) -> Option<Control> {
        let Point(x, y) = self.cursor;
        let Point(left, top) = self.origin(slot)?;
        let width = self.limits[slot].extent.0;
        if y >= top + TITLE || x < left + width - 32 {
            return None;
        }
        Some(if x >= left + width - 16 {
            Control::Close
        } else {
            Control::Minimize
        })
    }

    fn raise(&mut self, slot: usize) {
        if let Some(index) = self.order.iter().position(|&id| id == slot) {
            self.order[index..].rotate_left(1);
        }
        self.focus = Some(slot);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_the_focused_content_is_under_the_pointer_and_never_mid_drag() {
        let mut desktop = Placement::new(800, 600, 2).unwrap();
        desktop.open(0);
        // Over the title bar of window 0 at (16, 56): not content.
        desktop.motion(0, 40);
        desktop.motion(1, 60);
        assert_eq!(desktop.relative(0), Some((24, -20)));
        desktop.button(true);
        assert_eq!(desktop.focus(), Some(0));
        // Dragging the title bar: nothing is under the pointer.
        assert_eq!(desktop.content_under(), None);
        desktop.button(false);
        desktop.motion(1, 30);
        assert_eq!(desktop.content_under(), Some(0));
        assert_eq!(desktop.relative(0), Some((24, 10)));
        desktop.open(1);
        desktop.motion(0, 200);
        desktop.motion(1, 200);
        // A click on the bare desktop drops focus: no window hears the pointer.
        desktop.button(true);
        desktop.button(false);
        assert_eq!(desktop.focus(), None);
        assert_eq!(desktop.content_under(), None);
    }

    #[test]
    fn switching_cycles_open_windows_and_restores_minimized_windows() {
        let mut desktop = Placement::new(800, 600, 3).unwrap();
        desktop.open(0);
        desktop.open(2);
        desktop.windows[2].as_mut().unwrap().minimized = true;
        desktop.switch_window();
        assert_eq!(desktop.focus(), Some(0));
        desktop.switch_window();
        assert_eq!(desktop.focus(), Some(2));
        assert!(desktop.origin(2).is_some());
        assert_eq!(desktop.order().last(), Some(&2));
        desktop.switch_window();
        assert_eq!(desktop.focus(), Some(0));
    }

    #[test]
    fn outward_resize_stops_before_screen_edge_and_panel() {
        let mut desktop = Placement::with_extent(800, 600, 2, Point(640, 400)).unwrap();
        desktop.resizable_default(Point(640, 400), Point(WIDTH, HEIGHT), Point(960, 640));
        desktop.open(0);
        desktop.motion(0, 657);
        desktop.motion(1, 481);
        desktop.button(true);
        desktop.motion(0, 1000);
        desktop.motion(1, 1000);
        assert_eq!(
            desktop.button(false),
            Action::Resize(
                0,
                Frame {
                    origin: Point(16, 56),
                    extent: Point(776, 464),
                }
            )
        );
    }

    #[test]
    fn all_eight_grips_anchor_the_opposite_edge_until_commit() {
        for horizontal in -1..=1 {
            for vertical in -1..=1 {
                if horizontal == 0 && vertical == 0 {
                    continue;
                }
                let mut desktop = Placement::with_extent(800, 600, 2, Point(640, 400)).unwrap();
                desktop.resizable_default(Point(640, 400), Point(WIDTH, HEIGHT), Point(960, 640));
                desktop.open(0);
                let grip = |axis, start, end| match axis {
                    -1 => start - 6,
                    1 => end + 5,
                    _ => (start + end) / 2,
                };
                desktop.motion(0, grip(horizontal, 16, 656));
                desktop.motion(1, grip(vertical, 56, 56 + TITLE as i32 + 400));
                assert_eq!(desktop.resize_cursor(), Some((horizontal, vertical)));
                desktop.button(true);
                desktop.motion(0, -horizontal * 32);
                desktop.motion(1, -vertical * 32);
                let Action::Resize(0, frame) = desktop.button(false) else {
                    panic!("no resize from edge")
                };
                assert_eq!(desktop.origin(0), Some(Point(16, 56)));
                assert_eq!(desktop.extent(0), Point(640, 400));
                let shift = |edge| if edge < 0 { 32 } else { 0 };
                let shrink = |edge| if edge != 0 { 32 } else { 0 };
                assert_eq!(
                    frame.origin,
                    Point(16 + shift(horizontal), 56 + shift(vertical))
                );
                assert_eq!(
                    frame.extent,
                    Point(640 - shrink(horizontal), 400 - shrink(vertical))
                );
                desktop.pending_resize(0, frame);
                assert!(desktop.commit_resize(0, Point(640, 400)).is_none());
                assert_eq!(
                    desktop.commit_resize(0, frame.extent).unwrap().origin,
                    Point(16, 56)
                );
                assert_eq!(desktop.origin(0), Some(frame.origin));
            }
        }
    }

    #[test]
    fn windows_open_and_move_only_below_the_top_bar() {
        let mut desktop = Placement::new(640, 480, 2).unwrap();
        desktop.open(0);
        assert_eq!(desktop.origin(0), Some(Point(16, TOP_ROW + 16)));
        // Drag the title bar towards the top edge: it stops under the bar.
        desktop.motion(0, 20);
        desktop.motion(1, TOP_ROW as i32 + 20);
        desktop.button(true);
        desktop.motion(1, -1000);
        desktop.button(false);
        assert_eq!(desktop.origin(0), Some(Point(16, TOP_ROW)));
        // An output with no room under the bar for the window is refused.
        assert!(Placement::new(640, TOP_ROW + TITLE + BOTTOM_ROW + HEIGHT - 1, 1).is_none());
        assert!(Placement::new(640, TOP_ROW + TITLE + BOTTOM_ROW + HEIGHT, 1).is_some());
    }

    #[test]
    fn resizing_the_top_edge_stops_below_the_top_bar() {
        let mut desktop = Placement::with_extent(800, 600, 2, Point(640, 400)).unwrap();
        desktop.resizable_default(Point(640, 400), Point(WIDTH, HEIGHT), Point(960, 640));
        desktop.open(0);
        // Move the window down first so the top edge has room to grow.
        desktop.motion(0, 300);
        desktop.motion(1, 66);
        desktop.button(true);
        desktop.motion(1, 64);
        desktop.button(false);
        assert_eq!(desktop.origin(0), Some(Point(16, 120)));
        desktop.motion(1, -18);
        assert_eq!(desktop.resize_cursor(), Some((0, -1)));
        desktop.button(true);
        desktop.motion(1, -1000);
        let Action::Resize(0, frame) = desktop.button(false) else {
            panic!("no resize from the top edge")
        };
        assert!(frame.origin.1 >= TOP_ROW + GRIP, "{frame:?}");
        assert_eq!(frame.origin, Point(16, 56));
        assert_eq!(frame.origin.1 + frame.extent.1 + TITLE, 120 + 400 + TITLE);
    }

    #[test]
    fn drag_clamps_using_the_negotiated_window_extent() {
        let extent = Point(640, 400);
        let mut desktop = Placement::with_extent(800, 600, 2, extent).unwrap();
        assert_eq!(desktop.extent(0), extent);
        desktop.open(0);
        desktop.motion(0, 24);
        desktop.motion(1, 64);
        desktop.button(true);
        desktop.motion(0, 799);
        desktop.motion(1, 599);
        desktop.button(false);
        assert_eq!(desktop.origin(0), Some(Point(160, 136)));
        assert!(Placement::with_extent(639, 600, 2, extent).is_none());
    }

    #[test]
    fn drag_minimize_restore_and_close_require_user_actions() {
        let mut desktop = Placement::new(640, 480, 2).unwrap();
        assert_eq!(desktop.cursor(), Point(0, 0));
        desktop.open(0);
        desktop.open(1);
        assert_eq!(desktop.focus(), None);
        desktop.motion(0, 20);
        desktop.motion(1, 60);
        desktop.button(true);
        desktop.motion(0, 18);
        desktop.motion(1, 12);
        desktop.button(false);
        assert_eq!(desktop.origin(0), Some(Point(34, 68)));
        assert_eq!(desktop.focus(), Some(0));
        assert_eq!(desktop.order().last(), Some(&0));

        // Minimize with the title-bar button.
        desktop.motion(0, 160);
        desktop.button(true);
        assert!(desktop.origin(0).is_some());
        desktop.button(false);
        assert_eq!(desktop.origin(0), None);
        assert!(desktop.minimized(0));
        assert!(desktop.has_window(0));
        assert_eq!(desktop.focus(), None);

        // A dock click restores and focuses it; a second one minimizes it.
        desktop.toggle_window(0);
        assert_eq!(desktop.origin(0), Some(Point(34, 68)));
        assert_eq!(desktop.focus(), Some(0));
        desktop.toggle_window(0);
        assert!(desktop.minimized(0));
        desktop.toggle_window(0);
        assert_eq!(desktop.focus(), Some(0));
        // An unfocused visible window is raised, not minimized.
        desktop.focus_window(1);
        desktop.toggle_window(0);
        assert_eq!(desktop.focus(), Some(0));
        assert!(!desktop.minimized(0));

        // Close needs press and release on the same button. The cursor is
        // at (198, 72), on the minimize button of the window at (34, 68).
        desktop.motion(0, 22);
        assert_eq!(desktop.button(true), Action::None);
        desktop.motion(0, -20);
        assert_eq!(desktop.button(false), Action::None);
        desktop.motion(0, 20);
        assert_eq!(desktop.button(true), Action::None);
        assert_eq!(desktop.button(false), Action::Close(0));
        assert!(desktop.has_window(0));
        desktop.remove(0);
        assert_eq!(desktop.focus(), None);
    }

    fn spec(default: (u32, u32), min: (u32, u32), max: (u32, u32)) -> SizeSpec {
        use toren_gui_proto::LogicalSize;
        let size = |(width, height)| LogicalSize { width, height };
        SizeSpec {
            default: size(default),
            min: size(min),
            max: size(max),
            uses_escape: false,
        }
    }

    #[test]
    fn size_wishes_are_clamped_to_their_range_and_the_work_area() {
        let desktop = Placement::new(800, 600, 2).unwrap();
        // The calculator: its own size, resizable from its minimum to the work area.
        let calculator = desktop.fit(spec((320, 440), (240, 320), (0, 0)));
        assert_eq!(calculator.extent, Point(320, 440));
        assert_eq!(calculator.min, Point(240, 320));
        let work = 600 - TOP_ROW - BOTTOM_ROW - TITLE - 2 * GRIP;
        assert_eq!(calculator.max, Point(800 - 2 * GRIP, work));
        // Larger than the output: the work area.
        let huge = desktop.fit(spec((4000, 4000), (1, 1), (0, 0)));
        assert_eq!(huge.extent, huge.max);
        // Below the floor that keeps the title-bar controls.
        let tiny = desktop.fit(spec((1, 1), (1, 1), (2, 2)));
        assert_eq!(tiny, Limits::fixed(FLOOR));
        // The default is kept inside min and max.
        let fixed = desktop.fit(spec((300, 300), (100, 100), (200, 250)));
        assert_eq!(fixed.extent, Point(200, 250));
        // A buffer never outgrows one pixel arena.
        let wide = Placement::with_extent(8000, 4000, 2, Point(WIDTH, HEIGHT)).unwrap();
        let Limits { max, .. } = wide.fit(SizeSpec::DEFAULT);
        assert!(max.0 * max.1 * 4 <= MAX_WINDOW_BYTES);
    }

    #[test]
    fn every_window_has_its_own_size_and_resizes_on_its_own() {
        let mut desktop = Placement::with_extent(1024, 768, 2, Point(640, 400)).unwrap();
        desktop.resizable_default(Point(640, 400), Point(WIDTH, HEIGHT), Point(960, 640));
        let calculator = desktop.fit(spec((320, 440), (240, 320), (0, 0)));
        desktop.set_limits(1, calculator);
        desktop.open(0);
        desktop.open(1);
        assert_eq!(desktop.extent(0), Point(640, 400));
        assert_eq!(desktop.extent(1), Point(320, 440));
        // Window 1 at (40, 80) is on top; grab its right edge.
        let Point(left, top) = desktop.origin(1).unwrap();
        assert_eq!((left, top), (40, 80));
        desktop.motion(0, (left + 320 + 4) as i32);
        desktop.motion(1, (top + TITLE + 100) as i32);
        assert_eq!(desktop.resize_cursor(), Some((1, 0)));
        desktop.button(true);
        assert_eq!(desktop.focus(), Some(1));
        desktop.motion(0, -200);
        let Action::Resize(1, frame) = desktop.button(false) else {
            panic!("window 1 did not resize")
        };
        // Stopped at its minimum width, quantized from it.
        assert_eq!(frame.extent, Point(240, 440));
        desktop.pending_resize(1, frame);
        desktop.commit_resize(1, frame.extent).unwrap();
        assert_eq!(desktop.extent(1), Point(240, 440));
        assert_eq!(desktop.extent(0), Point(640, 400));
        // Closing gives the slot back its default size.
        desktop.remove(1);
        assert_eq!(
            desktop.limits(1),
            desktop.limits(0).with_extent(Point(640, 400))
        );
    }

    #[test]
    fn a_grip_under_another_window_belongs_to_the_window_on_top() {
        let mut desktop = Placement::with_extent(1024, 768, 2, Point(640, 400)).unwrap();
        desktop.resizable_default(Point(640, 400), Point(WIDTH, HEIGHT), Point(960, 640));
        desktop.open(0);
        desktop.open(1);
        // (660, 200) is right of window 0's edge and inside window 1.
        desktop.motion(0, 660);
        desktop.motion(1, 200);
        desktop.focus_window(1);
        assert_eq!(desktop.resize_cursor(), None);
        desktop.focus_window(0);
        assert_eq!(desktop.resize_cursor(), Some((1, 0)));
    }
}
