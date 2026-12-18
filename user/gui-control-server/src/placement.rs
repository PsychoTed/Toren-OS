// SPDX-License-Identifier: MIT OR Apache-2.0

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
const SLOTS: usize = 8;
const GRIP: u32 = 8;

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct Point(pub u32, pub u32);

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct Frame {
    pub origin: Point,
    pub extent: Point,
}

#[derive(Clone, Copy)]
struct ResizeDrag {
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
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Action {
    None,
    Close(usize),
    Resize(Frame),
}

pub struct Placement {
    size: Point,
    extent: Point,
    initial_extent: Point,
    resize_max: Option<Point>,
    resizing: Option<ResizeDrag>,
    pending: Option<Frame>,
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
        Some(Self {
            size: Point(width, height),
            extent,
            initial_extent: extent,
            resize_max: None,
            resizing: None,
            pending: None,
            cursor: Point(0, 0),
            windows: [None; SLOTS],
            order: core::array::from_fn(|slot| slot),
            focus: None,
            drag: None,
            left_down: false,
            armed: None,
        })
    }

    pub fn extent(&self) -> Point {
        self.extent
    }

    pub fn enable_resize(&mut self, max: Point) {
        if max.0 >= self.extent.0
            && max.1 >= self.extent.1
            && self.size.0 >= self.extent.0 + 2 * GRIP
            && self.work_bottom() >= TOP_ROW + self.extent.1 + TITLE + 2 * GRIP
        {
            self.resize_max = Some(max);
        }
    }

    pub fn pending_resize(&mut self, frame: Frame) {
        self.pending = Some(frame);
    }

    pub fn commit_resize(&mut self, extent: Point) -> Option<Frame> {
        let next = self.pending.filter(|frame| frame.extent == extent)?;
        let window = self.windows[0].as_mut()?;
        let old = Frame {
            origin: window.origin,
            extent: self.extent,
        };
        window.origin = next.origin;
        self.extent = next.extent;
        self.pending = None;
        (!window.minimized).then_some(old)
    }

    pub fn open(&mut self, slot: usize) {
        if self.windows[slot].is_none() {
            let offset = 16 + slot as u32 * 24;
            self.windows[slot] = Some(Window {
                origin: self.clamp(Point(offset, TOP_ROW + offset)),
                minimized: false,
            });
        }
    }

    pub fn remove(&mut self, slot: usize) {
        self.windows[slot] = None;
        if slot == 0 && self.resize_max.is_some() {
            self.extent = self.initial_extent;
            self.pending = None;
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

    fn clamp(&self, Point(x, y): Point) -> Point {
        let inset = if self.resize_max.is_some() { GRIP } else { 0 };
        Point(
            x.clamp(inset, self.size.0 - self.extent.0 - inset),
            y.clamp(
                TOP_ROW + inset,
                self.work_bottom() - self.extent.1 - TITLE - inset,
            ),
        )
    }

    pub fn motion(&mut self, axis: u16, delta: i32) {
        let Point(x, y) = self.cursor;
        self.cursor = match axis {
            0 => Point(x.saturating_add_signed(delta).min(self.size.0 - 1), y),
            1 => Point(x, y.saturating_add_signed(delta).min(self.size.1 - 1)),
            _ => return,
        };
        if let Some((slot, Point(dx, dy))) = self.drag {
            let origin = self.clamp(Point(
                self.cursor.0.saturating_sub(dx),
                self.cursor.1.saturating_sub(dy),
            ));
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
                    Action::Resize(frame)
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
            self.raise(0);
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
        } else if self.pending.is_none()
            && let Some(Point(left, top)) = self.origin(slot)
            && y < top + TITLE
        {
            self.drag = Some((slot, Point(x - left, y - top)));
        }
        Action::None
    }

    fn resize_handle(&self) -> Option<ResizeDrag> {
        self.resize_max?;
        if self.pending.is_some() {
            return None;
        }
        let origin = self.origin(0)?;
        let Point(left, top) = origin;
        let Point(width, height) = self.extent;
        let (right, bottom) = (left + width, top + TITLE + height);
        let Point(x, y) = self.cursor;
        if x < left - GRIP
            || x >= right + GRIP
            || y < top - GRIP
            || y >= bottom + GRIP
            || (x >= left && x < right && y >= top && y < bottom)
        {
            return None;
        }
        let horizontal = if x < left {
            -1
        } else if x >= right {
            1
        } else {
            0
        };
        let vertical = if y < top {
            -1
        } else if y >= bottom {
            1
        } else {
            0
        };
        Some(ResizeDrag {
            cursor: self.cursor,
            frame: Frame {
                origin,
                extent: self.extent,
            },
            horizontal,
            vertical,
        })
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
        let Point(max_width, max_height) = self.resize_max.unwrap();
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
            (0, self.size.0, WIDTH, max_width),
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
                HEIGHT + TITLE,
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
            self.origin(slot).is_some_and(|Point(left, top)| {
                x >= left && x < left + self.extent.0 && y >= top && y < top + TITLE + self.extent.1
            })
        })
    }

    fn control(&self, slot: usize) -> Option<Control> {
        let Point(x, y) = self.cursor;
        let Point(left, top) = self.origin(slot)?;
        if y >= top + TITLE || x < left + self.extent.0 - 32 {
            return None;
        }
        Some(if x >= left + self.extent.0 - 16 {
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
        desktop.enable_resize(Point(960, 640));
        desktop.open(0);
        desktop.motion(0, 657);
        desktop.motion(1, 481);
        desktop.button(true);
        desktop.motion(0, 1000);
        desktop.motion(1, 1000);
        assert_eq!(
            desktop.button(false),
            Action::Resize(Frame {
                origin: Point(16, 56),
                extent: Point(776, 464),
            })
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
                desktop.enable_resize(Point(960, 640));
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
                let Action::Resize(frame) = desktop.button(false) else {
                    panic!("no resize from edge")
                };
                assert_eq!(desktop.origin(0), Some(Point(16, 56)));
                assert_eq!(desktop.extent(), Point(640, 400));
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
                desktop.pending_resize(frame);
                assert!(desktop.commit_resize(Point(640, 400)).is_none());
                assert_eq!(
                    desktop.commit_resize(frame.extent).unwrap().origin,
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
        desktop.enable_resize(Point(960, 640));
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
        let Action::Resize(frame) = desktop.button(false) else {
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
        assert_eq!(desktop.extent(), extent);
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
}
