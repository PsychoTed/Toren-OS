// SPDX-License-Identifier: MIT OR Apache-2.0

use crate::slots::{NoRoom, Slots};
use toren_gui_proto::{SizeSpec, WindowState};

/// Height of the title bar that the compositor draws (ADR-0070).
/// A multiple of 4, so it is whole pixels at every step of the display scale.
pub const TITLE: u32 = 40;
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
/// mapping window (gui-control-pixels.rs), the kernel's largest memory
/// object: a whole 4K screen fits (GUI-123).
pub const MAX_WINDOW_BYTES: u32 = 48 << 20;
/// The smallest window content: room for the title-bar controls.
const FLOOR: Point = Point(64, 16);
/// How many places there are to begin with.
pub const FIRST_ROOM: usize = 8;
/// How much further in than the first place the window with this number opens: 24 pixels more than the one before, and
/// after eight almost at the first place again, but so that none hides another.
const fn cascade(number: usize) -> u32 {
    (number % 8 * 24 + number / 8 % 3 * 8) as u32
}
const GRIP: u32 = 8;
/// How far the frame of a floating window is drawn outside it at most (`window_style`).
pub const FRAME: u32 = 6;
/// Two presses on a title bar within this time are a double click.
const DOUBLE_CLICK_NS: u64 = 500_000_000;
/// Room for one title-bar button. The round button in its middle is [`DISC`] wide.
const BUTTON: u32 = 34;
pub const DISC: u32 = 26;
/// Between the last button's room and the window's right edge.
const EDGE: u32 = 6;

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct Point(pub u32, pub u32);

/// A half of the work area, for a tiled window.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Side {
    Left,
    Right,
}

/// A buffer of this logical size fits one pixel arena.
fn fits(Point(width, height): Point) -> bool {
    let (width, height) = (crate::scale::buffer(width), crate::scale::buffer(height));
    u64::from(width) * u64::from(height) * 4 <= u64::from(MAX_WINDOW_BYTES)
}

const NO_MAXIMUM: Point = Point(u32::MAX, u32::MAX);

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
    /// The maximum of the app (or its fixed buffer) itself, `u32::MAX` for a
    /// side without one. `max` also keeps resizing within the work area, which
    /// maximize and full screen may go beyond, but not beyond this.
    pub most: Point,
}

impl Limits {
    pub const fn fixed(extent: Point) -> Self {
        Self {
            extent,
            min: extent,
            max: extent,
            most: extent,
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
    Maximize,
    Minimize,
}

#[derive(Clone, Copy)]
struct Window {
    origin: Point,
    minimized: bool,
    state: WindowState,
    /// The normal frame to return to from maximized or full screen.
    restore: Option<Frame>,
    /// A frame and state sent to the app and not yet committed by its frame.
    pending: Option<(Frame, WindowState)>,
}

/// What [`Placement::refit_maximized`] did for a maximized window after
/// the maximized area changed.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Refit {
    /// Nothing left to do: the window is not maximized or already fits.
    Done,
    /// Minimized or waiting for a frame: try again later.
    Later,
    /// Same size, new place: the window moved; repaint the old frame.
    Moved(Frame),
    /// Configure the window to this frame.
    Configure(Frame),
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Action {
    None,
    Close(usize),
    Resize(usize, Frame),
    /// The user asked for this state (title-bar button or double click).
    State(usize, WindowState),
}

/// A window's normal frame at another scale, for when that one comes back.
#[derive(Clone, Copy)]
struct Home {
    size: Point,
    frame: Frame,
    /// The frame it got since. The user has not moved the window while it still has that.
    given: Frame,
}

pub struct Placement {
    size: Point,
    /// The limits of a window whose app sent no size wish.
    default: Limits,
    limits: Slots<Limits>,
    /// What the apps wished for their windows.
    specs: Slots<Option<SizeSpec>>,
    homes: Slots<Option<Home>>,
    resizing: Option<ResizeDrag>,
    cursor: Point,
    windows: Slots<Option<Window>>,
    /// Every slot, the topmost window last.
    order: Slots<usize>,
    /// Counts the changes of `order`.
    order_changes: u64,
    /// Where the windows were at the last [`Mark`].
    marked: Slots<Option<Point>>,
    focus: Option<usize>,
    drag: Option<(usize, Point)>,
    left_down: bool,
    armed: Option<(usize, Control)>,
    now: u64,
    title_press: Option<(usize, u64)>,
    /// `desktop.autohide` is `maximized`: a maximized window fills the
    /// output instead of the area between the component rows.
    autohide: bool,
    /// `modal[child] = Some(parent)`: the child is a dialog for the parent
    /// (the powerbox's file dialog, ADR-0037). It opens over the parent,
    /// and whatever would raise or focus the parent raises the dialog
    /// above it and focuses the dialog instead, so the parent gets no
    /// input until the dialog closes.
    modal: Slots<Option<usize>>,
    /// Trusted system dialogs (ADR-0037): normal windows with only a close
    /// button and no dock entry, with or without a parent window.
    dialogs: Slots<bool>,
    /// The height of each window's title bar: 0 for an app that draws its
    /// own (ADR-0070), which has its buttons and moves the window by request.
    bars: Slots<u32>,
    /// The window that is the desktop itself (ADR-0081): always below all others, and as large as the work area.
    desk: Option<usize>,
}

/// How the windows were, to repaint what is different later ([`Placement::mark`]).
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct Mark {
    pub focus: Option<usize>,
    order: u64,
}

/// Between a window and one that opens beside it.
const BESIDE: u32 = 16;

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
            || (count as u32) * TASK + WIDTH > width
        {
            return None;
        }
        let default = Limits::fixed(extent);
        let mut layout = Self {
            size: Point(width, height),
            default,
            limits: Slots::new(),
            specs: Slots::new(),
            homes: Slots::new(),
            resizing: None,
            cursor: Point(0, 0),
            windows: Slots::new(),
            order: Slots::new(),
            order_changes: 0,
            marked: Slots::new(),
            focus: None,
            drag: None,
            left_down: false,
            armed: None,
            now: 0,
            title_press: None,
            autohide: false,
            modal: Slots::new(),
            dialogs: Slots::new(),
            bars: Slots::new(),
            desk: None,
        };
        layout.make_room(count.max(FIRST_ROOM)).ok()?;
        Some(layout)
    }

    /// Have a place for this many windows.
    pub fn make_room(&mut self, windows: usize) -> Result<(), NoRoom> {
        let default = self.default;
        self.limits.make_room_with(windows, || default)?;
        self.specs.make_room(windows)?;
        self.homes.make_room(windows)?;
        self.windows.make_room(windows)?;
        self.marked.make_room(windows)?;
        self.modal.make_room(windows)?;
        self.dialogs.make_room(windows)?;
        self.bars.make_room_with(windows, || TITLE)?;
        // Last, so that `count` is what every table has.
        let old = self.order.len();
        self.order.make_room(windows)?;
        // The new ones are empty: below all others.
        for (slot, place) in self.order.iter_mut().enumerate().skip(old) {
            *place = slot;
            self.limits[slot] = default;
        }
        let new = self.order.len() - old;
        self.order.rotate_right(new);
        self.sink_desk();
        Ok(())
    }

    /// Make the window in `slot`, which is not open yet, the desktop itself.
    pub fn set_desk(&mut self, slot: usize) {
        if slot < self.count() && self.windows[slot].is_none() {
            self.desk = Some(slot);
            self.bars[slot] = 0;
            self.limits[slot] = Limits::fixed(self.desk_frame().extent);
            self.sink_desk();
        }
    }

    pub fn is_desk(&self, slot: usize) -> bool {
        self.desk == Some(slot)
    }

    /// The window is one of those that the dock shows, and that the user goes through.
    pub fn is_listed(&self, slot: usize) -> bool {
        self.has_window(slot) && !self.dialogs[slot] && !self.is_desk(slot)
    }

    /// The area between the component rows.
    fn desk_frame(&self) -> Frame {
        Frame {
            origin: Point(0, TOP_ROW),
            extent: Point(self.size.0, self.work_bottom() - TOP_ROW),
        }
    }

    fn sink_desk(&mut self) {
        let place = |&id: &usize| self.desk == Some(id);
        if let Some(at) = self.order.iter().position(place) {
            self.order[..=at].rotate_right(1);
        }
    }

    /// A press of another button than the left on the desktop, which gives it the focus. Tells whether it had not.
    pub fn press_desk(&mut self) -> bool {
        let Some(desk) = self.hit().filter(|&slot| self.is_desk(slot)) else {
            return false;
        };
        if self.focus == Some(desk) || self.drag.is_some() || self.resizing.is_some() {
            return false;
        }
        self.raise(desk);
        true
    }

    /// How many windows there are places for.
    fn count(&self) -> usize {
        self.order.len()
    }

    /// Remember how the windows are now. There is one mark at a time.
    pub fn mark(&mut self) -> Mark {
        for slot in 0..self.count() {
            self.marked[slot] = self.origin(slot);
        }
        self.mark_front()
    }

    /// The same without where they are, when none of them will move.
    pub fn mark_front(&self) -> Mark {
        Mark {
            focus: self.focus,
            order: self.order_changes,
        }
    }

    /// Where the window was at the last [`mark`](Self::mark), if it was to be seen.
    pub fn marked(&self, slot: usize) -> Option<Point> {
        self.marked[slot]
    }

    /// A window came to the front since `mark`.
    pub fn reordered(&self, mark: Mark) -> bool {
        self.order_changes != mark.order
    }

    /// Give windows without a size wish this extent, resizable between
    /// min and max, when the output has room for it and the grips. Such a
    /// window sets no maximum of its own, so maximize, half screen and full
    /// screen fill their whole area.
    pub fn resizable_default(&mut self, extent: Point, min: Point, max: Point) {
        if min.0 <= extent.0
            && min.1 <= extent.1
            && max.0 >= extent.0
            && max.1 >= extent.1
            && self.size.0 >= extent.0 + 2 * GRIP
            && self.work_bottom() >= TOP_ROW + extent.1 + TITLE + 2 * GRIP
        {
            self.default = Limits {
                extent,
                min,
                max,
                most: NO_MAXIMUM,
            };
            for (limits, window) in self.limits.iter_mut().zip(self.windows.iter()) {
                if window.is_none() {
                    *limits = self.default;
                }
            }
        }
    }

    /// The limits for an app's size wish (ADR-0033 section 8), clamped to
    /// the work area, the buffer limit and the smallest size that keeps
    /// the title-bar controls. The layout is in logical pixels like the
    /// wish; only the buffer limit counts physical pixels.
    pub fn fit(&self, spec: SizeSpec) -> Limits {
        self.fit_below(spec, TITLE)
    }

    /// The same below a title bar of this height.
    fn fit_below(&self, spec: SizeSpec, bar: u32) -> Limits {
        let physical = |width: u32, height: u32| Point(width, height);
        let work = self.work_bottom().saturating_sub(TOP_ROW + bar);
        let room_width = self.size.0.saturating_sub(2 * GRIP).max(FLOOR.0);
        let wished = physical(spec.max.width, spec.max.height);
        let max_width = match wished.0 {
            0 => room_width,
            width => width.clamp(FLOOR.0, room_width),
        };
        let room_height = work
            .saturating_sub(2 * GRIP)
            .min(crate::scale::logical(
                MAX_WINDOW_BYTES / 4 / crate::scale::buffer(max_width),
            ))
            .max(FLOOR.1);
        let max_height = match wished.1 {
            0 => room_height,
            height => height.clamp(FLOOR.1, room_height),
        };
        let most = |wished: u32, floor: u32| match wished {
            0 => u32::MAX,
            length => length.max(floor),
        };
        let max = Point(max_width, max_height);
        let min = physical(spec.min.width, spec.min.height);
        let min = Point(min.0.clamp(FLOOR.0, max.0), min.1.clamp(FLOOR.1, max.1));
        let extent = physical(spec.default.width, spec.default.height);
        Limits {
            extent: Point(extent.0.clamp(min.0, max.0), extent.1.clamp(min.1, max.1)),
            min,
            max,
            most: Point(most(wished.0, FLOOR.0), most(wished.1, FLOOR.1)),
        }
    }

    /// The limits of windows whose app names no size (the terminal): the ADR-0033 default size, in
    /// whole terminal cells of 8 x 16 logical pixels, up to the whole work area. The terminal
    /// sizes its buffer to the window.
    pub fn launcher_default(&mut self) {
        let limits = self.fit(SizeSpec::DEFAULT);
        let cells = |length: u32, min: u32, max: u32, cell: u32| {
            min + (length.clamp(min, max) - min) / cell * cell
        };
        #[cfg(not(feature = "test-glass"))]
        let Point(width, height) = limits.extent;
        #[cfg(feature = "test-glass")]
        let (width, height) = (3200, 1760);
        self.resizable_default(
            Point(
                cells(width, WIDTH, limits.max.0, 8),
                cells(height, HEIGHT, limits.max.1, 16),
            ),
            Point(WIDTH, HEIGHT),
            limits.max,
        );
    }

    /// The scale changed, so the output is now `width` x `height` logical pixels. Windows keep
    /// their logical size as far as there is room, and their place in proportion; maximized, tiled
    /// and full-screen ones fill their area again. A window that the user has not moved since gets
    /// its old frame back with the old scale. The pointer stays where it is on the screen.
    pub fn rescale(&mut self, width: u32, height: u32) {
        let old = core::mem::replace(&mut self.size, Point(width, height));
        let new = self.size;
        let carry = |Point(x, y): Point| {
            let axis = |at: u32, old: u32, new: u32| {
                (u64::from(at) * u64::from(new) / u64::from(old.max(1))) as u32
            };
            Point(axis(x, old.0, new.0), axis(y, old.1, new.1))
        };
        let Point(x, y) = carry(self.cursor);
        self.cursor = Point(x.min(width - 1), y.min(height - 1));
        // The scale would be wrong for anything half done.
        (self.drag, self.resizing, self.armed) = (None, None, None);
        self.title_press = None;
        self.default = Limits::fixed(Point(WIDTH, HEIGHT));
        self.launcher_default();
        for slot in 0..self.count() {
            if self.is_desk(slot) {
                let frame = self.desk_frame();
                self.limits[slot] = Limits::fixed(frame.extent);
                if let Some(window) = &mut self.windows[slot] {
                    (window.origin, window.pending) = (frame.origin, None);
                }
                continue;
            }
            let limits =
                self.specs[slot].map_or(self.default, |spec| self.fit_below(spec, self.bar(slot)));
            let Some(mut window) = self.windows[slot] else {
                self.limits[slot] = limits;
                continue;
            };
            let mut frame = Frame {
                origin: window.origin,
                extent: self.limits[slot].extent,
            };
            // What the window was asked to become holds, its size aside.
            if let Some((next, state)) = window.pending.take() {
                if window.state == WindowState::Normal && state != WindowState::Normal {
                    window.restore = Some(frame);
                } else if state == WindowState::Normal {
                    window.restore = None;
                }
                (frame, window.state) = (next, state);
            }
            let side = if frame.origin.0 == 0 {
                Side::Left
            } else {
                Side::Right
            };
            let was = window.restore.unwrap_or(frame);
            self.limits[slot] = limits;
            let home = self.homes[slot].filter(|home| home.given == was);
            let normal = match home {
                Some(home) if home.size == new => home.frame,
                _ => {
                    self.limits[slot].extent = Point(
                        was.extent.0.clamp(limits.min.0, limits.max.0),
                        was.extent.1.clamp(limits.min.1, limits.max.1),
                    );
                    Frame {
                        origin: self.clamp(slot, carry(was.origin)),
                        extent: self.limits[slot].extent,
                    }
                }
            };
            self.homes[slot] = Some(Home {
                given: normal,
                ..home.unwrap_or(Home {
                    size: old,
                    frame: was,
                    given: normal,
                })
            });
            let filled = match window.state {
                WindowState::Normal => None,
                WindowState::Maximized => Some(self.maximized_frame(slot)),
                WindowState::Fullscreen => self.full_frame(slot),
                WindowState::Tiled => self.half(slot, side),
                WindowState::Desktop => None,
            }
            .filter(|frame| fits(frame.extent));
            let frame = filled.unwrap_or(normal);
            window.restore = filled.map(|_| normal);
            if filled.is_none() {
                window.state = WindowState::Normal;
            }
            window.origin = frame.origin;
            self.limits[slot].extent = frame.extent;
            self.windows[slot] = Some(window);
        }
    }

    /// Record what an app wishes for its window.
    pub fn wish(&mut self, slot: usize, spec: SizeSpec) {
        if self.is_desk(slot) {
            return;
        }
        self.specs[slot] = Some(spec);
        // A window on the screen keeps the title bar it opened with.
        if self.windows[slot].is_none() {
            self.bars[slot] = if spec.own_title { 0 } else { TITLE };
        }
        self.set_limits(slot, self.fit_below(spec, self.bar(slot)));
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

    pub fn pending_resize(&mut self, slot: usize, frame: Frame, state: WindowState) {
        if let Some(window) = &mut self.windows[slot] {
            window.pending = Some((frame, state));
        }
    }

    /// A frame of `extent` arrived: apply the pending resize or state it
    /// answers, or adopt a size the compositor sent without a drag. Returns
    /// the old frame when the window changed and is visible.
    pub fn commit_resize(&mut self, slot: usize, extent: Point) -> Option<Frame> {
        let window = self.windows[slot].as_mut()?;
        let old = Frame {
            origin: window.origin,
            extent: self.limits[slot].extent,
        };
        let minimized = window.minimized;
        match window.pending.filter(|(frame, _)| frame.extent == extent) {
            Some((next, state)) => {
                if window.state == WindowState::Normal && state != WindowState::Normal {
                    window.restore = Some(old);
                } else if state == WindowState::Normal {
                    window.restore = None;
                }
                window.origin = next.origin;
                window.state = state;
                window.pending = None;
                self.limits[slot].extent = extent;
            }
            None if extent != old.extent => {
                self.limits[slot].extent = extent;
                if window.state == WindowState::Normal {
                    let origin = self.clamp(slot, old.origin);
                    if let Some(window) = &mut self.windows[slot] {
                        window.origin = origin;
                    }
                }
            }
            None => return None,
        }
        (!minimized).then_some(old)
    }

    pub fn state(&self, slot: usize) -> WindowState {
        self.windows[slot].map_or(WindowState::Normal, |window| window.state)
    }

    /// The frame for `state` (ADR-0033 section 8): the work area when
    /// maximized, the whole output in full screen, the saved frame when
    /// normal again. None if the window cannot change now: it is missing,
    /// minimized, waiting for a frame, already in that state, has a fixed
    /// size, or the buffer would be too large.
    pub fn state_frame(&self, slot: usize, state: WindowState) -> Option<Frame> {
        let window = self.changeable(slot)?;
        if window.state == state {
            return None;
        }
        let frame = match state {
            WindowState::Normal => window.restore?,
            WindowState::Maximized => self.maximized_frame(slot),
            WindowState::Fullscreen => self.full_frame(slot)?,
            // A tiled window has a side: see half_frame.
            WindowState::Tiled | WindowState::Desktop => return None,
        };
        fits(frame.extent).then_some(frame)
    }

    /// The whole output, unless the app's maximum is smaller.
    fn full_frame(&self, slot: usize) -> Option<Frame> {
        let limits = self.limits[slot];
        let small = limits.most.0 < self.size.0 || limits.most.1 < self.size.1;
        (!small).then_some(Frame {
            origin: Point(0, 0),
            extent: self.size,
        })
    }

    /// The window if its state may change now: open, not minimized, not
    /// waiting for a frame, resizable, and not a modal dialog (a dialog
    /// stays a normal window over its parent).
    fn changeable(&self, slot: usize) -> Option<Window> {
        self.windows[slot].filter(|window| {
            !window.minimized
                && window.pending.is_none()
                && self.limits[slot].resizable()
                && !self.dialogs[slot]
        })
    }

    /// The half of the work area a tiled window fills: the left one when
    /// it starts at the left edge.
    pub fn side(&self, slot: usize) -> Option<Side> {
        let window = self.windows[slot]?;
        (window.state == WindowState::Tiled).then_some(if window.origin.0 == 0 {
            Side::Left
        } else {
            Side::Right
        })
    }

    /// Super+Left or Super+Right (ADR-0033 section 8): the frame and state
    /// for that half of the work area. A window tiled on the other half
    /// goes back to its normal frame, as on other systems. An app with a
    /// maximum gets at most that, against the side's edge; one whose
    /// minimum does not fit in half stays as it is.
    pub fn half_frame(&self, slot: usize, side: Side) -> Option<(Frame, WindowState)> {
        let window = self.changeable(slot)?;
        if window.state == WindowState::Tiled {
            return match self.side(slot) {
                Some(tiled) if tiled != side => Some((window.restore?, WindowState::Normal)),
                _ => None,
            };
        }
        Some((self.half(slot, side)?, WindowState::Tiled))
    }

    /// That half, as far as the app's limits allow it.
    fn half(&self, slot: usize, side: Side) -> Option<Frame> {
        let limits = self.limits[slot];
        let extent = Point(
            (self.size.0 / 2).min(limits.most.0),
            (self.work_bottom() - TOP_ROW - self.bar(slot)).min(limits.most.1),
        );
        if extent.0 < limits.min.0 || extent.1 < limits.min.1 || !fits(extent) {
            return None;
        }
        let x = match side {
            Side::Left => 0,
            Side::Right => self.size.0 - extent.0,
        };
        Some(Frame {
            origin: Point(x, TOP_ROW),
            extent,
        })
    }

    /// The state the focused window's maximize button or Super+Up/Down
    /// asks for.
    pub fn toggled(&self, slot: usize) -> WindowState {
        match self.state(slot) {
            WindowState::Normal => WindowState::Maximized,
            _ => WindowState::Normal,
        }
    }

    /// The title bar's height outside full screen. The system's dialogs
    /// always have the system's bar.
    fn bar(&self, slot: usize) -> u32 {
        if self.dialogs[slot] {
            TITLE
        } else {
            self.bars[slot]
        }
    }

    /// The title bar's height: none in full screen, and none above an app
    /// that draws its own.
    pub fn title_height(&self, slot: usize) -> u32 {
        if self.state(slot) == WindowState::Fullscreen {
            0
        } else {
            self.bar(slot)
        }
    }

    /// The window's whole frame on screen, title bar included.
    pub fn outer(&self, slot: usize) -> Option<(u32, u32, u32, u32)> {
        let Point(x, y) = self.origin(slot)?;
        let Point(width, height) = self.limits[slot].extent;
        Some((x, y, width, self.title_height(slot) + height))
    }

    /// The window on top is in full screen: it covers the desktop
    /// components too.
    pub fn fullscreen_top(&self) -> Option<usize> {
        self.order
            .iter()
            .rev()
            .copied()
            .find(|&slot| self.origin(slot).is_some())
            .filter(|&slot| self.state(slot) == WindowState::Fullscreen)
    }

    /// Whether the window can be maximized: only resizable windows that
    /// are not modal dialogs.
    pub fn maximizable(&self, slot: usize) -> bool {
        self.limits[slot].resizable() && !self.dialogs[slot]
    }

    /// The title-bar buttons from the right: close, then maximize (if
    /// [`maximizable`](Self::maximizable)), then minimize. A modal
    /// dialog only closes: it goes away with its parent, not to the dock. A
    /// narrow window has only as many as fit, from the right.
    pub fn buttons(&self, slot: usize) -> u32 {
        let wanted = if self.dialogs[slot] {
            1
        } else {
            2 + u32::from(self.maximizable(slot))
        };
        wanted.min(self.extent(slot).0.saturating_sub(EDGE) / BUTTON)
    }

    /// Where the title may be, from the window's left edge: a start and a
    /// width. The buttons can take the whole minimum width (GUI-158).
    pub fn title_room(&self, slot: usize) -> (u32, u32) {
        let buttons = EDGE + self.buttons(slot) * BUTTON;
        let margin = 14;
        (
            margin,
            self.extent(slot).0.saturating_sub(buttons + margin + 8),
        )
    }

    /// The round button number `index` from the right, on the screen.
    pub fn button_rect(&self, slot: usize, index: u32) -> Option<crate::rect::Rect> {
        let Point(x, y) = self.origin(slot).filter(|_| index < self.buttons(slot))?;
        let right = (x + self.extent(slot).0).checked_sub(EDGE + index * BUTTON)?;
        Some(crate::rect::Rect(
            right - (BUTTON + DISC) / 2,
            y + (TITLE - DISC) / 2,
            DISC,
            DISC,
        ))
    }

    /// Which button's room is `from_right` pixels from the window's right edge.
    fn button_at(from_right: u32) -> u32 {
        // The corner belongs to the close button, so a quick throw of the pointer hits it.
        from_right.saturating_sub(EDGE) / BUTTON
    }

    /// The position of the minimize button from the right (0 is close).
    pub fn minimize_index(&self, slot: usize) -> u32 {
        1 + u32::from(self.maximizable(slot))
    }

    /// The window the dock shows as focused: a dialog's parent.
    pub fn dock_focus(&self) -> Option<usize> {
        self.focus.map(|slot| self.modal[slot].unwrap_or(slot))
    }

    /// The time of the next pointer button, for double clicks.
    pub fn set_now(&mut self, now: u64) {
        self.now = now;
    }

    pub fn open(&mut self, slot: usize) {
        if self.is_desk(slot) {
            let origin = self.desk_frame().origin;
            self.windows[slot].get_or_insert(Window {
                origin,
                minimized: false,
                state: WindowState::Desktop,
                restore: None,
                pending: None,
            });
        } else if self.windows[slot].is_none() {
            // As if the desktop itself were not among them.
            let before = usize::from(self.desk.is_some_and(|desk| desk < slot));
            let offset = 16 + cascade(slot - before);
            // A dialog opens centred over its parent's content.
            let over = self.modal[slot].and_then(|parent| {
                let Point(x, y) = self.origin(parent)?;
                let Point(width, height) = self.extent(parent);
                let Point(own_width, own_height) = self.extent(slot);
                let bar = self.title_height(parent);
                Some(Point(
                    x + width.saturating_sub(own_width) / 2,
                    y + bar + height.saturating_sub(own_height + TITLE) / 2,
                ))
            });
            self.windows[slot] = Some(Window {
                origin: self.clamp(slot, over.unwrap_or(Point(offset, TOP_ROW + offset))),
                minimized: false,
                state: WindowState::Normal,
                restore: None,
                pending: None,
            });
            if self.modal[slot].is_some() {
                self.raise(slot);
            }
        }
    }

    /// Open the window of a Linux program (ADR-0055), beside the focused window as far as there is room. It is above
    /// the others, so that whoever started it sees it, but the keys stay where they are, and the system's dialogs and
    /// a full screen stay above it. `number` is how many are open already. Not `beside` but over the focused window if
    /// that is a Linux program's too.
    pub fn open_unfocused(&mut self, slot: usize, number: usize, beside: bool) {
        if self.windows[slot].is_some() {
            return;
        }
        self.open(slot);
        if self.is_desk(slot) {
            return;
        }
        let beside_it = self.focus.filter(|&focus| !self.is_desk(focus));
        let place = beside_it.and_then(|focus| {
            let Point(x, y) = self.origin(focus)?;
            let right = if beside {
                self.extent(focus).0 + BESIDE
            } else {
                0
            };
            Some(Point(x + right, y))
        });
        if let Some(Point(x, y)) = place {
            let step = cascade(number);
            let origin = self.clamp(slot, Point(x + step, y + step));
            if let Some(window) = &mut self.windows[slot] {
                window.origin = origin;
            }
        }
        let stays_above = |&id: &usize| {
            self.windows[id].is_some_and(|window| {
                !window.minimized && (self.dialogs[id] || window.state == WindowState::Fullscreen)
            })
        };
        let from = self.order.iter().position(|&id| id == slot).unwrap_or(0);
        let to = self
            .order
            .iter()
            .position(stays_above)
            .unwrap_or(self.order.len());
        if from < to {
            self.order[from..to].rotate_left(1);
            self.order_changes += 1;
        }
    }

    /// Make `child` a dialog, modal for `parent` when that is a window,
    /// before it opens; `None` ends that. A dialog cannot have a dialog of
    /// its own.
    pub fn set_modal(&mut self, child: usize, parent: Option<usize>) {
        match parent {
            _ if child >= self.count() => {}
            // A parent that is not a window here (a client without one).
            Some(p) if p >= self.count() => {
                self.dialogs[child] = true;
                self.modal[child] = None;
            }
            Some(p) if p == child || self.modal[p].is_some() || self.dialogs[p] => {}
            _ => {
                self.dialogs[child] = parent.is_some();
                self.modal[child] = parent;
            }
        }
    }

    /// The dialog open for `parent`, if any.
    pub fn dialog_of(&self, parent: usize) -> Option<usize> {
        let mut children = 0..self.count();
        children.find(|&child| self.modal[child] == Some(parent) && self.windows[child].is_some())
    }

    pub fn remove(&mut self, slot: usize) {
        self.desk.take_if(|desk| *desk == slot);
        self.windows[slot] = None;
        self.dialogs[slot] = false;
        // A closed dialog gives the focus back to its parent.
        if let Some(parent) = self.modal[slot].take()
            && self.focus == Some(slot)
            && self.windows[parent].is_some_and(|w| !w.minimized)
        {
            self.raise(parent);
        }
        for child in self.modal.iter_mut() {
            if *child == Some(slot) {
                *child = None;
            }
        }
        self.limits[slot] = self.default;
        self.bars[slot] = TITLE;
        (self.specs[slot], self.homes[slot]) = (None, None);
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
        let count = self.count();
        if let Some(slot) = (start..start + count)
            .map(|slot| slot % count)
            .find(|&slot| self.windows[slot].is_some() && !self.is_desk(slot))
        {
            self.focus_window(slot);
        }
    }

    /// The maximized frame: the area between the component rows, or the
    /// whole output with auto-hide (issue #491). An app with a maximum gets
    /// at most that, in the corner.
    fn maximized_frame(&self, slot: usize) -> Frame {
        let limits = self.limits[slot];
        let (top, bottom) = if self.autohide {
            (0, self.size.1)
        } else {
            (TOP_ROW, self.work_bottom())
        };
        Frame {
            origin: Point(0, top),
            extent: Point(
                self.size.0.min(limits.most.0),
                (bottom - top - self.bar(slot)).min(limits.most.1),
            ),
        }
    }

    /// Turn auto-hide on or off. Returns true when it changed; maximized
    /// windows then need [`Placement::refit_maximized`].
    pub fn set_autohide(&mut self, on: bool) -> bool {
        core::mem::replace(&mut self.autohide, on) != on
    }

    /// Bring a maximized window to the current maximized frame, once.
    pub fn refit_maximized(&mut self, slot: usize) -> Refit {
        let Some(window) = self.windows[slot] else {
            return Refit::Done;
        };
        if window.state != WindowState::Maximized {
            return Refit::Done;
        }
        if window.minimized || window.pending.is_some() {
            return Refit::Later;
        }
        let frame = self.maximized_frame(slot);
        let old = Frame {
            origin: window.origin,
            extent: self.limits[slot].extent,
        };
        if frame == old {
            Refit::Done
        } else if frame.extent == old.extent {
            if let Some(window) = &mut self.windows[slot] {
                window.origin = frame.origin;
            }
            Refit::Moved(old)
        } else if fits(frame.extent) {
            Refit::Configure(frame)
        } else {
            Refit::Done
        }
    }

    /// The top visible window, when it is maximized.
    pub fn maximized_top(&self) -> bool {
        self.order
            .iter()
            .rev()
            .copied()
            .find(|&slot| self.origin(slot).is_some())
            .is_some_and(|slot| self.state(slot) == WindowState::Maximized)
    }

    pub fn focus(&self) -> Option<usize> {
        self.focus
    }
    pub fn order(&self) -> &[usize] {
        &self.order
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
            i32::try_from(i64::from(y) - i64::from(top) - i64::from(self.title_height(slot)))
                .ok()?,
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
            .saturating_sub(height + self.bar(slot) + inset)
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

    /// Minimize the window that has the focus. One with an open dialog stays
    /// up: the dialog would float over nothing.
    pub fn minimize(&mut self, slot: usize) {
        if self.focus != Some(slot) || self.is_desk(slot) || self.dialog_of(slot).is_some() {
            return;
        }
        if let Some(window) = &mut self.windows[slot]
            && window.state != WindowState::Fullscreen
        {
            window.minimized = true;
            self.focus = None;
        }
    }

    /// Let the window follow the pointer, after a press inside it, until the
    /// button is released. Tells whether it does.
    pub fn grab(&mut self, slot: usize) -> bool {
        let movable = self.left_down
            && self.focus == Some(slot)
            && self.drag.is_none()
            && self.resizing.is_none()
            && self.windows[slot].is_some_and(|window| {
                window.pending.is_none() && window.state == WindowState::Normal
            });
        let Some(Point(left, top)) = self.origin(slot).filter(|_| movable) else {
            return false;
        };
        let Point(x, y) = self.cursor;
        self.drag = Some((slot, Point(x.saturating_sub(left), y.saturating_sub(top))));
        true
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
                Control::Maximize => Action::State(slot, self.toggled(slot)),
                Control::Minimize => {
                    self.minimize(slot);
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
        let Some((slot, inside)) = self.topmost() else {
            self.focus = None;
            return Action::None;
        };
        self.raise(slot);
        if !inside {
            return Action::None;
        }
        if let Some(control) = self.control(slot) {
            self.armed = Some((slot, control));
        } else if let Some(Point(left, top)) = self.origin(slot)
            && y < top + self.title_height(slot)
        {
            let double = self.title_press.take().is_some_and(|(pressed, at)| {
                pressed == slot && self.now.saturating_sub(at) < DOUBLE_CLICK_NS
            });
            if double && self.maximizable(slot) {
                return Action::State(slot, self.toggled(slot));
            }
            self.title_press = Some((slot, self.now));
            if self.windows[slot].is_some_and(|window| {
                window.pending.is_none() && window.state == WindowState::Normal
            }) {
                self.drag = Some((slot, Point(x - left, y - top)));
            }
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
            let (right, bottom) = (left + width, top + self.bar(slot) + height);
            if x >= left && x < right && y >= top && y < bottom {
                return None;
            }
            if !self.limits[slot].resizable() && self.in_frame(slot) {
                return None;
            }
            if !self.limits[slot].resizable()
                || self.windows[slot].is_some_and(|window| {
                    window.pending.is_some() || window.state != WindowState::Normal
                })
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
        let bar = self.bar(drag.slot);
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
            height + bar,
            delta(self.cursor.1, drag.cursor.1),
            drag.vertical,
            (
                TOP_ROW,
                self.work_bottom(),
                min_height + bar,
                max_height + bar,
            ),
            16,
        );
        Frame {
            origin: Point(left, top),
            extent: Point(width, outer_height - bar),
        }
    }

    pub fn resize_cursor(&self) -> Option<(i32, i32)> {
        let drag = self.resizing.or_else(|| self.resize_handle())?;
        Some((drag.horizontal, drag.vertical))
    }

    /// The window under the cursor.
    fn hit(&self) -> Option<usize> {
        self.topmost()
            .and_then(|(slot, inside)| inside.then_some(slot))
    }

    /// The topmost window that is drawn under the cursor, and whether that is the window itself: its frame belongs to
    /// it too, and not to what lies below (GUI-146).
    fn topmost(&self) -> Option<(usize, bool)> {
        let mut slots = self.order.iter().rev().copied();
        slots.find_map(|slot| {
            if self.within(slot, 0) {
                return Some((slot, true));
            }
            self.in_frame(slot).then_some((slot, false))
        })
    }

    /// Whether the cursor is on the frame around a window that floats, or in the window.
    fn in_frame(&self, slot: usize) -> bool {
        self.state(slot) == WindowState::Normal && self.within(slot, FRAME)
    }

    /// Whether the cursor is at most `margin` outside the window.
    fn within(&self, slot: usize, margin: u32) -> bool {
        let Point(x, y) = self.cursor;
        self.outer(slot).is_some_and(|(left, top, width, height)| {
            x + margin >= left
                && x < left + width + margin
                && y + margin >= top
                && y < top + height + margin
        })
    }

    /// Use the same stacking and hit test as button presses.
    pub fn title_hover(&self) -> Option<(usize, u32, crate::rect::Rect)> {
        if self.drag.is_some() || self.resizing.is_some() || self.resize_handle().is_some() {
            return None;
        }
        let slot = self.hit()?;
        let control = self.control(slot)?;
        if self.left_down && self.armed != Some((slot, control)) {
            return None;
        }
        let right = self.origin(slot)?.0 + self.extent(slot).0;
        let index = Self::button_at(right - self.cursor.0 - 1);
        Some((slot, index, self.button_rect(slot, index)?))
    }

    fn control(&self, slot: usize) -> Option<Control> {
        let Point(x, y) = self.cursor;
        let Point(left, top) = self.origin(slot)?;
        let width = self.limits[slot].extent.0;
        let buttons = self.buttons(slot);
        if y >= top + self.title_height(slot) || x < left {
            return None;
        }
        let index = Self::button_at((left + width).checked_sub(x + 1)?);
        if index >= buttons {
            return None;
        }
        Some(match index {
            0 => Control::Close,
            i if i == self.minimize_index(slot) => Control::Minimize,
            _ => Control::Maximize,
        })
    }

    fn raise(&mut self, slot: usize) {
        self.bring_up(slot);
        // A parent comes up with its dialog on top, and the dialog keeps
        // the focus.
        let target = self.dialog_of(slot).unwrap_or(slot);
        if target != slot {
            if let Some(window) = &mut self.windows[target] {
                window.minimized = false;
            }
            self.bring_up(target);
        }
        self.focus = Some(target);
    }

    fn bring_up(&mut self, slot: usize) {
        if self.is_desk(slot) {
            return;
        }
        if let Some(index) = self.order.iter().position(|&id| id == slot)
            && index + 1 != self.order.len()
        {
            self.order[index..].rotate_left(1);
            self.order_changes += 1;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::rect::Rect;

    const SLOTS: usize = FIRST_ROOM;

    #[test]
    fn more_windows_get_places_below_those_that_are_open() {
        let mut desktop = Placement::new(1280, 800, 1).unwrap();
        desktop.open(3);
        desktop.focus_window(3);
        let mark = desktop.mark();
        desktop.make_room(100).unwrap();
        assert!(!desktop.reordered(mark));
        assert_eq!((desktop.order().len(), desktop.order()[99]), (100, 3));
        for slot in 8..100 {
            desktop.open(slot);
            desktop.focus_window(slot);
        }
        assert!(desktop.reordered(mark));
        assert_eq!((mark.focus, desktop.focus()), (Some(3), Some(99)));
        assert_eq!(desktop.marked(3), desktop.origin(3));
        assert_eq!(desktop.marked(4), None);
        // They open where the ones before did, not all in the last corner.
        let Point(x, y) = desktop.origin(3).unwrap();
        assert_eq!(desktop.origin(8 + 3), Some(Point(x + 8, y + 8)));
        assert_eq!(desktop.origin(24 + 3), Some(Point(x, y)));
        assert_eq!(desktop.extent(99), desktop.extent(3));
        // A dialog over the last of them, and Alt+Tab through all.
        desktop.make_room(101).unwrap();
        desktop.set_modal(100, Some(99));
        desktop.open(100);
        assert_eq!(desktop.focus(), Some(100));
        desktop.remove(100);
        let mut seen = std::collections::BTreeSet::new();
        for _ in 0..93 {
            desktop.switch_window();
            seen.insert(desktop.focus());
        }
        assert_eq!(seen.len(), 93);
    }

    #[test]
    fn the_desktop_itself_stays_below_all_windows_and_as_large_as_their_room() {
        let mut desktop = Placement::new(1280, 800, 1).unwrap();
        desktop.open(3);
        desktop.focus_window(3);
        desktop.set_desk(5);
        desktop.open_unfocused(5, 0, false);
        assert_eq!((desktop.order()[0], desktop.focus()), (5, Some(3)));
        assert!(desktop.is_desk(5) && !desktop.is_listed(5) && desktop.is_listed(3));
        let before = desktop.extent(5);
        // The focus brings it no higher, and nothing else takes it away.
        desktop.focus_window(5);
        assert_eq!((desktop.order()[0], desktop.focus()), (5, Some(5)));
        desktop.minimize(5);
        assert!(!desktop.minimized(5));
        assert!(
            !desktop.maximizable(5) && desktop.state_frame(5, WindowState::Maximized).is_none()
        );
        assert_eq!(desktop.extent(5), before);
        desktop.open(4);
        desktop.make_room(20).unwrap();
        // They open where they would without it.
        desktop.open(6);
        desktop.open(1);
        let Point(x, y) = desktop.origin(4).unwrap();
        assert_eq!(desktop.origin(6), Some(Point(x + 24, y + 24)));
        assert_eq!(desktop.origin(1), Some(Point(40, 80)));
        desktop.remove(6);
        desktop.remove(1);
        assert_eq!(desktop.order()[0], 5);
        // The right button beside the windows gives it the focus, once, and over a window does not.
        desktop.focus_window(4);
        desktop.cursor = Point(1270, 700);
        assert!(desktop.press_desk() && !desktop.press_desk());
        assert_eq!((desktop.order()[0], desktop.focus()), (5, Some(5)));
        desktop.focus_window(4);
        let Point(x, y) = desktop.origin(4).unwrap();
        desktop.cursor = Point(x + 50, y + 60);
        assert!(!desktop.press_desk());
        // Alt+Tab goes past it, and closing the windows leaves it.
        for _ in 0..4 {
            desktop.switch_window();
            assert_ne!(desktop.focus(), Some(5));
        }
        desktop.remove(3);
        desktop.remove(4);
        assert_ne!(desktop.focus(), Some(5));
        desktop.remove(5);
        assert!(!desktop.is_desk(5));
    }

    #[test]
    fn a_linux_window_opens_beside_and_above_without_the_focus() {
        let mut desktop = Placement::new(1280, 800, 3).unwrap();
        desktop.open(0);
        desktop.focus_window(0);
        let Point(x, y) = desktop.origin(0).unwrap();
        let Point(width, _) = desktop.extent(0);
        desktop.open_unfocused(7, 0, true);
        assert_eq!(desktop.origin(7), Some(Point(x + width + BESIDE, y)));
        assert_eq!(desktop.focus(), Some(0));
        assert_eq!(desktop.order()[SLOTS - 1], 7);
        desktop.open_unfocused(6, 1, true);
        assert_eq!(
            desktop.origin(6),
            Some(Point(x + width + BESIDE + 24, y + 24))
        );
        assert_eq!(desktop.order()[SLOTS - 2..], [7, 6]);
        // Over the first one when that has the focus.
        desktop.focus_window(7);
        desktop.open_unfocused(4, 2, false);
        assert_eq!(
            desktop.origin(4),
            Some(Point(x + width + BESIDE + 48, y + 48))
        );
        desktop.remove(4);
        // A second time changes nothing.
        desktop.focus_window(0);
        desktop.open_unfocused(7, 0, true);
        assert_eq!(desktop.order()[SLOTS - 1], 0);

        desktop.set_modal(1, Some(0));
        desktop.open(1);
        desktop.open_unfocused(5, 2, true);
        assert_eq!(desktop.focus(), Some(1));
        assert_eq!(desktop.order()[SLOTS - 3..], [0, 5, 1]);
    }

    #[test]
    fn a_modal_dialog_opens_over_its_parent_and_keeps_the_focus() {
        let mut desktop = Placement::new(1280, 800, 3).unwrap();
        desktop.open(0);
        desktop.open(1);
        desktop.focus_window(0);
        desktop.set_modal(2, Some(0));
        // A dialog cannot be a parent, nor its own.
        desktop.set_modal(1, Some(2));
        desktop.set_modal(0, Some(0));
        assert_eq!(desktop.dialog_of(2), None);
        desktop.open(2);
        assert_eq!(desktop.focus(), Some(2));
        assert_eq!(desktop.dialog_of(0), Some(2));
        let (Point(px, py), Point(dx, dy)) =
            (desktop.origin(0).unwrap(), desktop.origin(2).unwrap());
        assert!(dx >= px && dy >= py, "dialog over its parent");
        // Focusing the other window works; going back to the parent
        // raises the dialog above it and focuses the dialog.
        desktop.focus_window(1);
        assert_eq!(desktop.focus(), Some(1));
        desktop.focus_window(0);
        assert_eq!(desktop.focus(), Some(2));
        let order = desktop.order().to_vec();
        assert_eq!(&order[SLOTS - 2..], &[0, 2]);
        desktop.switch_window();
        assert_ne!(desktop.focus(), Some(0));
        // The dialog closes: the parent gets the focus back.
        // Only a close button, no state changes, and the parent keeps the
        // dock focus and cannot minimize under its dialog.
        assert_eq!(desktop.buttons(2), 1);
        assert!(desktop.dialogs[2] && !desktop.dialogs[0] && !desktop.dialogs[1]);
        assert!(!desktop.maximizable(2));
        assert_eq!(desktop.state_frame(2, WindowState::Maximized), None);
        assert_eq!(desktop.state_frame(2, WindowState::Fullscreen), None);
        assert_eq!(desktop.half_frame(2, Side::Left), None);
        assert_eq!(desktop.dock_focus(), Some(0));
        desktop.focus_window(0);
        desktop.remove(2);
        assert_eq!(desktop.focus(), Some(0));
        assert_eq!(desktop.dialog_of(0), None);
        assert!(!desktop.dialogs[2]);
        // A dialog for a client without a window is still a dialog.
        desktop.set_modal(3, Some(99));
        assert!(desktop.dialogs[3]);
        assert_eq!(desktop.buttons(3), 1);
        desktop.focus_window(0);
        assert_eq!(desktop.focus(), Some(0));
    }

    #[test]
    fn three_controls_leave_no_label_at_minimum_width() {
        let mut layout = Placement::new(800, 600, 1).unwrap();
        layout.set_limits(
            0,
            Limits {
                max: Point(320, 200),
                ..Limits::fixed(FLOOR)
            },
        );
        layout.open(0);
        // Three are wanted: only the close button has room, and the title none.
        assert_eq!(layout.buttons(0), 1);
        assert!(layout.button_rect(0, 0).is_some());
        assert_eq!(layout.button_rect(0, 1), None);
        assert!(layout.title_room(0).1 < 8);
        let Point(x, y) = layout.origin(0).unwrap();
        layout.cursor = Point(x + 4, y + 8);
        assert!(layout.control(0).is_none());
    }

    #[test]
    fn title_hover_tracks_each_button_and_clears_on_exit() {
        let mut layout = Placement::new(800, 600, 1).unwrap();
        layout.open(0);
        let Point(x, y) = layout.origin(0).unwrap();
        layout.cursor = Point(x + WIDTH - 1, y + 8);
        assert_eq!(layout.title_hover().unwrap().1, 0);
        // The close button reaches the corner; the disc in it does not.
        let Rect(left, _, size, _) = layout.title_hover().unwrap().2;
        assert_eq!((left + size, size), (x + WIDTH - 10, DISC));
        layout.motion(0, -(EDGE as i32 + BUTTON as i32));
        assert_eq!(layout.title_hover().unwrap().1, 1);
        layout.motion(0, -(BUTTON as i32));
        assert!(layout.title_hover().is_none());
        layout.motion(0, 2 * BUTTON as i32);
        layout.motion(1, TITLE as i32);
        assert!(layout.title_hover().is_none());
    }

    #[test]
    fn a_dialog_has_only_a_close_button() {
        let mut desktop = Placement::new(800, 600, 3).unwrap();
        desktop.open(0);
        assert_eq!(desktop.buttons(0), 2);
        assert_eq!(desktop.minimize_index(0), 1);
        desktop.open(1);
        desktop.set_modal(1, Some(0));
        assert_eq!(desktop.buttons(1), 1);
        desktop.remove(1);
        assert_eq!(desktop.buttons(0), 2);
    }

    #[test]
    fn only_the_focused_content_is_under_the_pointer_and_never_mid_drag() {
        let mut desktop = Placement::new(800, 600, 2).unwrap();
        desktop.open(0);
        // Over the title bar of window 0 at (16, 56): not content.
        desktop.motion(0, 40);
        desktop.motion(1, 60);
        assert_eq!(desktop.relative(0), Some((24, 4 - TITLE as i32)));
        desktop.button(true);
        assert_eq!(desktop.focus(), Some(0));
        // Dragging the title bar: nothing is under the pointer.
        assert_eq!(desktop.content_under(), None);
        desktop.button(false);
        desktop.motion(1, TITLE as i32 + 6);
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
    fn a_press_on_a_frame_goes_to_its_window_and_not_to_the_one_below() {
        let mut desktop = Placement::new(800, 600, 2).unwrap();
        desktop.open(0);
        desktop.open(1);
        assert!(!desktop.limits[1].resizable());
        let Point(left, top) = desktop.origin(1).unwrap();
        for (outside, hit) in [(1, None), (FRAME, None), (FRAME + 1, Some(0))] {
            desktop.raise(0);
            desktop.raise(1);
            desktop.cursor = Point(left - outside, top + TITLE);
            assert_eq!(desktop.hit(), hit, "{outside}");
            assert_eq!(desktop.content_under(), None);
            assert_eq!(desktop.button(true), Action::None);
            assert_eq!(desktop.focus(), Some(usize::from(hit.is_none())));
            assert!(desktop.drag.is_none() || hit.is_some());
            desktop.button(false);
        }
        // Above it, where a press inside would be on the title bar.
        desktop.raise(1);
        desktop.cursor = Point(left + 20, top - 1);
        desktop.button(true);
        assert!(desktop.drag.is_none() && desktop.focus() == Some(1));
    }

    #[test]
    fn outward_resize_stops_before_screen_edge_and_panel() {
        let mut desktop = Placement::with_extent(800, 600, 2, Point(640, 400)).unwrap();
        desktop.resizable_default(Point(640, 400), Point(WIDTH, HEIGHT), Point(960, 640));
        desktop.open(0);
        desktop.motion(0, 657);
        desktop.motion(1, 56 + TITLE as i32 + 401);
        desktop.button(true);
        desktop.motion(0, 1000);
        desktop.motion(1, 1000);
        // Whole rows of text.
        let room = 600 - BOTTOM_ROW - GRIP - TITLE - 56 - HEIGHT;
        assert_eq!(
            desktop.button(false),
            Action::Resize(
                0,
                Frame {
                    origin: Point(16, 56),
                    extent: Point(776, HEIGHT + room / 16 * 16),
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
                desktop.pending_resize(0, frame, WindowState::Normal);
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
        desktop.motion(1, 48);
        desktop.button(false);
        assert_eq!(desktop.origin(0), Some(Point(16, 104)));
        desktop.motion(1, -18);
        assert_eq!(desktop.resize_cursor(), Some((0, -1)));
        desktop.button(true);
        desktop.motion(1, -1000);
        let Action::Resize(0, frame) = desktop.button(false) else {
            panic!("no resize from the top edge")
        };
        assert!(frame.origin.1 >= TOP_ROW + GRIP, "{frame:?}");
        assert_eq!(frame.origin, Point(16, 56));
        assert_eq!(frame.origin.1 + frame.extent.1 + TITLE, 104 + 400 + TITLE);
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
        assert_eq!(
            desktop.origin(0),
            Some(Point(160, 600 - BOTTOM_ROW - 400 - TITLE))
        );
        assert!(Placement::with_extent(639, 600, 2, extent).is_none());
    }

    #[test]
    fn an_app_moves_its_window_only_while_the_button_is_down() {
        let mut desktop = Placement::new(640, 480, 2).unwrap();
        desktop.open(0);
        let Point(left, top) = desktop.origin(0).unwrap();
        desktop.motion(0, left as i32 + 30);
        desktop.motion(1, (top + TITLE) as i32 + 10);
        assert!(!desktop.grab(0));
        desktop.button(true);
        assert!(!desktop.grab(1));
        assert!(desktop.grab(0));
        // One at a time.
        assert!(!desktop.grab(0));
        desktop.motion(0, 12);
        desktop.motion(1, 7);
        assert_eq!(desktop.origin(0), Some(Point(left + 12, top + 7)));
        desktop.button(false);
        desktop.motion(0, 5);
        assert_eq!(desktop.origin(0), Some(Point(left + 12, top + 7)));
        assert!(!desktop.grab(0));
        // Another window has the focus after this.
        desktop.open(1);
        desktop.focus_window(1);
        desktop.minimize(0);
        assert!(!desktop.minimized(0));
        desktop.minimize(1);
        assert!(desktop.minimized(1));
        assert_eq!(desktop.focus(), None);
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
        desktop.motion(0, 192 - 4 - (EDGE + BUTTON) as i32 - 8);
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
        // at (178, 72), on the minimize button of the window at (34, 68).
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
            own_title: false,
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
        desktop.pending_resize(1, frame, WindowState::Normal);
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

    /// One app window without a maximum, open at (16, 56) on 1024 x 768.
    fn one_window() -> Placement {
        let mut desktop = Placement::with_extent(1024, 768, 2, Point(640, 400)).unwrap();
        desktop.set_limits(0, desktop.fit(spec((640, 400), (192, 80), (0, 0))));
        desktop.open(0);
        desktop.focus_window(0);
        desktop
    }

    #[test]
    fn autohide_maximizes_over_the_whole_output_and_refits_once() {
        let mut desktop = one_window();
        assert!(!desktop.maximized_top());
        assert!(!desktop.set_autohide(false));
        assert!(desktop.set_autohide(true));
        let max = desktop.state_frame(0, WindowState::Maximized).unwrap();
        assert_eq!(
            max,
            Frame {
                origin: Point(0, 0),
                extent: Point(1024, 768 - TITLE),
            }
        );
        // A normal window needs no refit.
        assert_eq!(desktop.refit_maximized(0), Refit::Done);
        desktop.pending_resize(0, max, WindowState::Maximized);
        assert_eq!(desktop.refit_maximized(0), Refit::Done, "not maximized yet");
        desktop.commit_resize(0, max.extent);
        assert!(desktop.maximized_top());
        assert_eq!(desktop.refit_maximized(0), Refit::Done);
        // Turned off: back between the component rows, after one configure.
        assert!(desktop.set_autohide(false));
        let rows = Frame {
            origin: Point(0, TOP_ROW),
            extent: Point(1024, 768 - TOP_ROW - BOTTOM_ROW - TITLE),
        };
        assert_eq!(desktop.refit_maximized(0), Refit::Configure(rows));
        desktop.pending_resize(0, rows, WindowState::Maximized);
        assert_eq!(desktop.refit_maximized(0), Refit::Later);
        desktop.commit_resize(0, rows.extent);
        assert_eq!(desktop.state(0), WindowState::Maximized);
        assert_eq!(desktop.origin(0), Some(rows.origin));
        assert_eq!(desktop.refit_maximized(0), Refit::Done);
        // Restoring still returns to the frame from before maximizing.
        assert_eq!(
            desktop.state_frame(0, WindowState::Normal),
            Some(Frame {
                origin: Point(16, 56),
                extent: Point(640, 400),
            })
        );
        // A minimized maximized window waits until it is shown again.
        desktop.set_autohide(true);
        desktop.toggle_window(0);
        assert!(!desktop.maximized_top());
        assert_eq!(desktop.refit_maximized(0), Refit::Later);
        desktop.toggle_window(0);
        assert_eq!(desktop.refit_maximized(0), Refit::Configure(max));
    }

    #[test]
    fn a_short_maximized_app_only_moves_when_autohide_changes() {
        let mut desktop = one_window();
        desktop.limits[0].max = Point(800, 300);
        desktop.limits[0].most = Point(800, 300);
        let max = desktop.state_frame(0, WindowState::Maximized).unwrap();
        assert_eq!(max.extent, Point(800, 300));
        desktop.pending_resize(0, max, WindowState::Maximized);
        desktop.commit_resize(0, max.extent);
        desktop.set_autohide(true);
        assert_eq!(desktop.refit_maximized(0), Refit::Moved(max));
        assert_eq!(desktop.origin(0), Some(Point(0, 0)));
        assert_eq!(desktop.refit_maximized(0), Refit::Done);
    }

    #[test]
    fn maximize_fills_the_work_area_and_restores_the_old_frame() {
        let mut desktop = one_window();
        let normal = Frame {
            origin: Point(16, 56),
            extent: Point(640, 400),
        };
        assert_eq!(desktop.state_frame(0, WindowState::Normal), None);
        let max = desktop.state_frame(0, WindowState::Maximized).unwrap();
        assert_eq!(max.origin, Point(0, TOP_ROW));
        assert_eq!(max.extent, Point(1024, 768 - TOP_ROW - BOTTOM_ROW - TITLE));
        desktop.pending_resize(0, max, WindowState::Maximized);
        // Nothing changes until the app's frame in the new size arrives.
        assert_eq!(desktop.state(0), WindowState::Normal);
        assert_eq!(desktop.state_frame(0, WindowState::Fullscreen), None);
        assert_eq!(desktop.commit_resize(0, max.extent), Some(normal));
        assert_eq!(desktop.state(0), WindowState::Maximized);
        assert_eq!(desktop.origin(0), Some(max.origin));
        assert_eq!(desktop.resize_cursor(), None, "no grips when maximized");
        let back = desktop.state_frame(0, WindowState::Normal).unwrap();
        assert_eq!(back, normal);
        desktop.pending_resize(0, back, WindowState::Normal);
        desktop.commit_resize(0, back.extent);
        assert_eq!(desktop.state(0), WindowState::Normal);
        assert_eq!(desktop.origin(0), Some(normal.origin));
        assert_eq!(desktop.extent(0), normal.extent);
    }

    #[test]
    fn full_screen_has_no_title_bar_and_covers_the_components() {
        let mut desktop = one_window();
        let full = desktop.state_frame(0, WindowState::Fullscreen).unwrap();
        assert_eq!(
            full,
            Frame {
                origin: Point(0, 0),
                extent: Point(1024, 768)
            }
        );
        assert_eq!(desktop.fullscreen_top(), None);
        desktop.pending_resize(0, full, WindowState::Fullscreen);
        desktop.commit_resize(0, full.extent);
        assert_eq!(desktop.fullscreen_top(), Some(0));
        assert_eq!(desktop.title_height(0), 0);
        assert_eq!(desktop.outer(0), Some((0, 0, 1024, 768)));
        // The content starts at the top edge, and the title bar cannot be dragged.
        desktop.motion(0, 100);
        desktop.motion(1, 5);
        assert_eq!(desktop.relative(0), Some((100, 5)));
        assert_eq!(desktop.content_under(), Some(0));
        // Minimized, it covers nothing.
        desktop.toggle_window(0);
        assert_eq!(desktop.fullscreen_top(), None);
        // An app with a maximum: maximize stops at it and full screen is
        // refused.
        let mut bounded = Placement::with_extent(1024, 768, 2, Point(640, 400)).unwrap();
        bounded.set_limits(0, bounded.fit(spec((640, 400), (192, 80), (960, 620))));
        bounded.open(0);
        assert_eq!(
            bounded
                .state_frame(0, WindowState::Maximized)
                .map(|f| f.extent),
            Some(Point(960, 620))
        );
        assert_eq!(bounded.state_frame(0, WindowState::Fullscreen), None);
        // A maximum that the screen has no room for is none: Firefox names one.
        for (max, width) in [((16_000, 16_000), 1024), ((0, 9000), 1024), ((700, 0), 700)] {
            let mut large = Placement::with_extent(1024, 768, 2, Point(640, 400)).unwrap();
            large.set_limits(0, large.fit(spec((640, 400), (192, 80), max)));
            large.open(0);
            let maximized = large.state_frame(0, WindowState::Maximized).unwrap();
            assert_eq!(maximized.extent.0, width);
            let half = large.half(0, Side::Left).unwrap();
            assert_eq!(half.extent.0, 512);
            let full = large.state_frame(0, WindowState::Fullscreen);
            let whole = (width == 1024).then_some(Point(1024, 768));
            assert_eq!(full.map(|f| f.extent), whole);
        }
        // A window without a size wish (the terminal) has no maximum of
        // its own: it fills the screen.
        let mut terminal = Placement::with_extent(1024, 768, 2, Point(640, 400)).unwrap();
        terminal.resizable_default(Point(640, 400), Point(WIDTH, HEIGHT), Point(1008, 664));
        terminal.open(0);
        assert_eq!(
            terminal.state_frame(0, WindowState::Fullscreen),
            Some(Frame {
                origin: Point(0, 0),
                extent: Point(1024, 768)
            })
        );
        // A 4K output fits one buffer: full screen and maximize work
        // (GUI-123).
        for (width, height) in [(3840, 2160), (4096, 2160)] {
            let mut uhd = Placement::with_extent(width, height, 2, Point(640, 400)).unwrap();
            uhd.set_limits(0, uhd.fit(SizeSpec::DEFAULT));
            uhd.open(0);
            assert_eq!(
                uhd.state_frame(0, WindowState::Fullscreen),
                Some(Frame {
                    origin: Point(0, 0),
                    extent: Point(width, height)
                })
            );
            let maximized = uhd.state_frame(0, WindowState::Maximized).unwrap();
            assert_eq!(maximized.extent.0, width);
        }
        // An output too large for one buffer cannot go full screen.
        let mut huge = Placement::with_extent(5120, 2880, 2, Point(640, 400)).unwrap();
        huge.set_limits(0, huge.fit(SizeSpec::DEFAULT));
        huge.open(0);
        assert_eq!(huge.state_frame(0, WindowState::Fullscreen), None);
    }

    fn frame(desktop: &Placement, slot: usize) -> Frame {
        Frame {
            origin: desktop.origin(slot).unwrap(),
            extent: desktop.extent(slot),
        }
    }

    /// Put a window there, as a user who moves it.
    fn put(desktop: &mut Placement, slot: usize, origin: Point) {
        desktop.windows[slot].as_mut().unwrap().origin = origin;
    }

    /// A 1920 x 1080 screen at 100 %.
    fn full_hd() -> Placement {
        let mut desktop = Placement::with_extent(1920, 1080, 2, Point(WIDTH, HEIGHT)).unwrap();
        desktop.launcher_default();
        desktop.wish(0, spec((600, 620), (560, 610), (0, 0)));
        for slot in 0..3 {
            desktop.open(slot);
        }
        desktop
    }

    #[test]
    fn another_scale_keeps_windows_on_the_screen_and_the_first_one_brings_them_back() {
        let mut desktop = full_hd();
        put(&mut desktop, 0, Point(1200, 300));
        put(&mut desktop, 1, Point(100, 600));
        desktop.cursor = Point(960, 540);
        let before = [0, 1, 2].map(|slot| frame(&desktop, slot));
        // 200 %, by way of 150 %.
        for (width, height) in [(1280, 720), (960, 540)] {
            desktop.rescale(width, height);
            assert_eq!(desktop.cursor(), Point(width / 2, height / 2));
            for slot in 0..3 {
                let Frame { origin, extent } = frame(&desktop, slot);
                assert!(origin.0 + extent.0 <= width, "{slot}");
                assert!(origin.1 + TITLE + extent.1 <= desktop.work_bottom());
                let limits = desktop.limits(slot);
                assert!(extent.0 >= limits.min.0 && extent.1 >= limits.min.1);
            }
        }
        // As large as there is room for, and the terminal in its own size.
        assert_eq!(desktop.extent(0), Point(600, 444 - TITLE));
        assert_eq!(desktop.extent(1), before[1].extent);
        // The user moves one of them.
        put(&mut desktop, 1, Point(300, 48));
        desktop.rescale(1920, 1080);
        assert_eq!(frame(&desktop, 0), before[0]);
        assert_eq!(frame(&desktop, 1).origin, Point(600, 96));
        assert_eq!(frame(&desktop, 2), before[2]);
        assert_eq!(desktop.cursor(), Point(960, 540));
    }

    #[test]
    fn a_window_that_fills_an_area_fills_it_at_another_scale_too() {
        let mut desktop = full_hd();
        let normal = [0, 1, 2].map(|slot| frame(&desktop, slot));
        let maximized = desktop.state_frame(0, WindowState::Maximized).unwrap();
        desktop.pending_resize(0, maximized, WindowState::Maximized);
        desktop.commit_resize(0, maximized.extent);
        let (right, tiled) = desktop.half_frame(1, Side::Right).unwrap();
        desktop.pending_resize(1, right, tiled);
        desktop.commit_resize(1, right.extent);
        // The app has not answered this one yet.
        let full = desktop.state_frame(2, WindowState::Fullscreen).unwrap();
        desktop.pending_resize(2, full, WindowState::Fullscreen);

        desktop.rescale(960, 540);
        let work = 540 - TOP_ROW - BOTTOM_ROW - TITLE;
        for (slot, state, origin, extent) in [
            (
                0,
                WindowState::Maximized,
                Point(0, TOP_ROW),
                Point(960, work),
            ),
            (1, WindowState::Tiled, Point(480, TOP_ROW), Point(480, work)),
            (2, WindowState::Fullscreen, Point(0, 0), Point(960, 540)),
        ] {
            assert_eq!(desktop.state(slot), state);
            assert_eq!(frame(&desktop, slot), Frame { origin, extent });
        }
        assert_eq!(desktop.side(1), Some(Side::Right));

        desktop.rescale(1920, 1080);
        assert_eq!(frame(&desktop, 0), maximized);
        for (slot, normal) in normal.into_iter().enumerate() {
            let back = desktop.state_frame(slot, WindowState::Normal);
            assert_eq!(back, Some(normal), "{slot}");
        }
    }

    #[test]
    fn a_window_too_wide_for_half_the_screen_leaves_its_half() {
        let mut desktop = full_hd();
        let normal = frame(&desktop, 0);
        let (left, tiled) = desktop.half_frame(0, Side::Left).unwrap();
        desktop.pending_resize(0, left, tiled);
        desktop.commit_resize(0, left.extent);
        desktop.rescale(960, 540);
        assert_eq!(desktop.state(0), WindowState::Normal);
        assert!(desktop.extent(0).0 >= 560);
        desktop.rescale(1920, 1080);
        assert_eq!(frame(&desktop, 0), normal);
    }

    #[test]
    fn super_left_and_right_tile_halves_and_the_other_side_restores() {
        let mut desktop = one_window();
        let normal = Frame {
            origin: Point(16, 56),
            extent: Point(640, 400),
        };
        let work = 768 - TOP_ROW - BOTTOM_ROW - TITLE;
        let (left, state) = desktop.half_frame(0, Side::Left).unwrap();
        assert_eq!(state, WindowState::Tiled);
        assert_eq!(
            left,
            Frame {
                origin: Point(0, TOP_ROW),
                extent: Point(512, work)
            }
        );
        desktop.pending_resize(0, left, state);
        assert_eq!(desktop.commit_resize(0, left.extent), Some(normal));
        assert_eq!(desktop.side(0), Some(Side::Left));
        assert_eq!(desktop.half_frame(0, Side::Left), None, "already there");
        assert_eq!(desktop.resize_cursor(), None, "no grips when tiled");
        // The other side restores the normal frame first.
        let (back, state) = desktop.half_frame(0, Side::Right).unwrap();
        assert_eq!((back, state), (normal, WindowState::Normal));
        // Maximize and full screen from a half still return to normal.
        let max = desktop.state_frame(0, WindowState::Maximized).unwrap();
        desktop.pending_resize(0, max, WindowState::Maximized);
        desktop.commit_resize(0, max.extent);
        assert_eq!(desktop.side(0), None);
        let (right, _) = desktop.half_frame(0, Side::Right).unwrap();
        assert_eq!(right.origin, Point(512, TOP_ROW));
        desktop.pending_resize(0, right, WindowState::Tiled);
        desktop.commit_resize(0, right.extent);
        assert_eq!(desktop.side(0), Some(Side::Right));
        assert_eq!(desktop.state_frame(0, WindowState::Normal), Some(normal));
        // An app with a maximum sits against the side's edge, and one
        // whose minimum is wider than half the screen does not tile.
        let mut bounded = Placement::with_extent(1024, 768, 2, Point(640, 400)).unwrap();
        bounded.set_limits(0, bounded.fit(spec((320, 440), (240, 320), (320, 440))));
        bounded.open(0);
        assert_eq!(
            bounded.half_frame(0, Side::Right).map(|(f, _)| f),
            Some(Frame {
                origin: Point(1024 - 320, TOP_ROW),
                extent: Point(320, 440)
            })
        );
        bounded.set_limits(1, bounded.fit(spec((640, 400), (600, 80), (0, 0))));
        bounded.open(1);
        assert_eq!(bounded.half_frame(1, Side::Left), None);
        // A fixed-size window never tiles.
        let mut fixed = Placement::new(1024, 768, 2).unwrap();
        fixed.open(0);
        assert_eq!(fixed.half_frame(0, Side::Left), None);
    }

    #[test]
    fn the_maximize_button_and_a_double_click_toggle_maximize() {
        let mut desktop = one_window();
        // Buttons from the right: close, maximize, minimize ([`BUTTON`] each).
        desktop.motion(0, 16 + 640 - (EDGE + BUTTON) as i32 - 8);
        desktop.motion(1, 60);
        desktop.button(true);
        assert_eq!(
            desktop.button(false),
            Action::State(0, WindowState::Maximized)
        );
        // A double click on the title text.
        desktop.motion(0, -500);
        desktop.set_now(1_000_000_000);
        assert_eq!(desktop.button(true), Action::None);
        desktop.button(false);
        desktop.set_now(1_300_000_000);
        assert_eq!(
            desktop.button(true),
            Action::State(0, WindowState::Maximized)
        );
        desktop.button(false);
        // Too slow: two single clicks.
        desktop.set_now(3_000_000_000);
        assert_eq!(desktop.button(true), Action::None);
        desktop.button(false);
        desktop.set_now(3_600_000_000);
        assert_eq!(desktop.button(true), Action::None);
        desktop.button(false);
        // A fixed-size window has no maximize button.
        let mut fixed = Placement::new(800, 600, 2).unwrap();
        fixed.open(0);
        assert!(!fixed.maximizable(0));
        assert_eq!(fixed.state_frame(0, WindowState::Maximized), None);
    }

    #[test]
    fn an_app_that_draws_its_own_title_bar_gets_none_and_uses_the_room() {
        let mut desktop = Placement::new(1024, 768, 3).unwrap();
        let wish = SizeSpec {
            own_title: true,
            ..SizeSpec::DEFAULT
        };
        desktop.wish(0, wish);
        desktop.open(0);
        assert_eq!(desktop.title_height(0), 0);
        let Point(x, y) = desktop.origin(0).unwrap();
        assert_eq!(desktop.outer(0), Some((x, y, 600, 400)));
        // The top row is the app's: no button of the system's, and no drag by itself.
        desktop.cursor = Point(x + 595, y + 5);
        assert_eq!(desktop.relative(0), Some((595, 5)));
        assert!(desktop.title_hover().is_none());
        desktop.button(true);
        assert_eq!(desktop.content_under(), Some(0));
        desktop.motion(0, 30);
        assert_eq!(desktop.origin(0), Some(Point(x, y)));
        // It asks to be moved, and the window follows the pointer.
        assert!(desktop.grab(0));
        desktop.motion(0, 10);
        assert_eq!(desktop.origin(0), Some(Point(x + 10, y)));
        desktop.button(false);
        // Its own row is part of the maximized window, and of a half.
        let full = desktop.state_frame(0, WindowState::Maximized).unwrap();
        assert_eq!(full.origin.1 + full.extent.1, desktop.work_bottom());
        let (half, _) = desktop.half_frame(0, Side::Left).unwrap();
        assert_eq!(half.origin.1 + half.extent.1, desktop.work_bottom());
        // The grip is at the window's real edge.
        desktop.cursor = Point(x + 100, y + 400 + 2);
        assert_eq!(desktop.resize_cursor(), Some((0, 1)));

        // An open window keeps its bar, and the next in the place starts anew.
        desktop.wish(0, SizeSpec::DEFAULT);
        assert_eq!(desktop.title_height(0), 0);
        desktop.remove(0);
        desktop.open(0);
        assert_eq!(desktop.title_height(0), TITLE);
    }

    #[test]
    fn a_system_dialog_always_has_the_systems_title_bar() {
        let mut desktop = Placement::new(1024, 768, 3).unwrap();
        desktop.open(0);
        let wish = SizeSpec {
            own_title: true,
            ..SizeSpec::DEFAULT
        };
        desktop.set_modal(1, Some(0));
        desktop.wish(1, wish);
        desktop.open(1);
        assert_eq!(desktop.title_height(1), TITLE);
    }
}
