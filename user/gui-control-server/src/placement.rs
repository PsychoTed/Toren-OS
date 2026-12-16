// SPDX-License-Identifier: MIT OR Apache-2.0

pub const TITLE: u32 = 16;
pub const PANEL: u32 = 24;
pub const TASK: u32 = 72;
pub const WIDTH: u32 = 192;
pub const HEIGHT: u32 = 80;
const SLOTS: usize = 8;

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct Point(pub u32, pub u32);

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
}

pub struct Placement {
    size: Point,
    extent: Point,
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
                .checked_sub(TITLE + PANEL)
                .is_none_or(|body| body < extent.1)
            || count > SLOTS
            || (count as u32) * TASK + WIDTH > width
        {
            return None;
        }
        Some(Self {
            size: Point(width, height),
            extent,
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

    pub fn open(&mut self, slot: usize) {
        if self.windows[slot].is_none() {
            let offset = 16 + slot as u32 * 24;
            self.windows[slot] = Some(Window {
                origin: self.clamp(Point(offset, offset)),
                minimized: false,
            });
        }
    }

    pub fn remove(&mut self, slot: usize) {
        self.windows[slot] = None;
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

    pub fn focus(&self) -> Option<usize> {
        self.focus
    }
    pub fn order(&self) -> [usize; SLOTS] {
        self.order
    }
    pub fn cursor(&self) -> Point {
        self.cursor
    }
    pub fn panel_y(&self) -> u32 {
        self.size.1 - PANEL
    }

    pub fn origin(&self, slot: usize) -> Option<Point> {
        self.windows[slot]
            .filter(|window| !window.minimized)
            .map(|window| window.origin)
    }

    pub fn has_window(&self, slot: usize) -> bool {
        self.windows[slot].is_some()
    }

    fn clamp(&self, Point(x, y): Point) -> Point {
        Point(
            x.min(self.size.0 - self.extent.0),
            y.min(self.panel_y() - self.extent.1 - TITLE),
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
        if y >= self.panel_y() {
            let slot = (x / TASK) as usize;
            if let Some(window) = self.windows.get_mut(slot).and_then(Option::as_mut) {
                window.minimized = false;
                self.raise(slot);
            }
            return Action::None;
        }
        let Some(slot) = self.hit() else {
            self.focus = None;
            return Action::None;
        };
        self.raise(slot);
        if let Some(control) = self.control(slot) {
            self.armed = Some((slot, control));
        } else if let Some(Point(left, top)) = self.origin(slot)
            && y < top + TITLE
        {
            self.drag = Some((slot, Point(x - left, y - top)));
        }
        Action::None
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
    fn drag_clamps_using_the_negotiated_window_extent() {
        let extent = Point(640, 400);
        let mut desktop = Placement::with_extent(800, 600, 2, extent).unwrap();
        assert_eq!(desktop.extent(), extent);
        desktop.open(0);
        desktop.motion(0, 24);
        desktop.motion(1, 24);
        desktop.button(true);
        desktop.motion(0, 799);
        desktop.motion(1, 599);
        desktop.button(false);
        assert_eq!(desktop.origin(0), Some(Point(160, 160)));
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
        desktop.motion(1, 20);
        desktop.button(true);
        desktop.motion(0, 18);
        desktop.motion(1, 12);
        desktop.button(false);
        assert_eq!(desktop.origin(0), Some(Point(34, 28)));
        assert_eq!(desktop.focus(), Some(0));
        assert_eq!(desktop.order().last(), Some(&0));

        desktop.motion(0, 160);
        desktop.button(true);
        assert!(desktop.origin(0).is_some());
        desktop.button(false);
        assert_eq!(desktop.origin(0), None);
        assert!(desktop.has_window(0));
        assert_eq!(desktop.focus(), None);

        desktop.motion(0, -190);
        desktop.motion(1, i32::MAX);
        desktop.button(true);
        desktop.button(false);
        assert_eq!(desktop.origin(0), Some(Point(34, 28)));
        assert_eq!(desktop.focus(), Some(0));

        desktop.motion(0, 212);
        desktop.motion(1, -445);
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
