// SPDX-License-Identifier: MIT OR Apache-2.0
//! The app-drawn area and its regions; the documentation is on [`Canvas`].

use super::layout::Rect;
use super::text::Text;
use super::theme::{Palette, Role};
use super::view::{Align, SemanticRole};
use super::{Button, Pointer};
use alloc::boxed::Box;
use alloc::sync::Arc;
use alloc::vec::Vec;
use core::fmt;

/// How a canvas's units map to the room it gets.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
#[non_exhaustive]
pub enum Fit {
    /// The same scale on both axes, as large as fits, centred: a square
    /// board stays square. The space around it shows the window
    /// background. The default.
    #[default]
    Contain,
    /// Each axis scaled on its own to fill the whole room (a chart whose
    /// shape may change with the window).
    Stretch,
}

/// The colour of a shape: a theme role, or an explicit colour.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Paint {
    color: Color,
    alpha: u8,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Color {
    Role(Role),
    Rgb([u8; 3]),
}

impl Paint {
    /// A colour role of the user's theme (follows theme changes).
    pub const fn role(role: Role) -> Self {
        Self {
            color: Color::Role(role),
            alpha: 255,
        }
    }

    /// An explicit colour, for content that is data. Prefer a role: an
    /// explicit colour does not follow the theme and may be unreadable on
    /// some backgrounds.
    pub const fn rgb(rgb: [u8; 3]) -> Self {
        Self {
            color: Color::Rgb(rgb),
            alpha: 255,
        }
    }

    /// The same paint with an opacity (0 transparent, 255 opaque).
    pub const fn alpha(mut self, alpha: u8) -> Self {
        self.alpha = alpha;
        self
    }

    /// RGBA, not premultiplied.
    pub(crate) fn resolve(self, palette: &Palette) -> [u8; 4] {
        let [r, g, b] = match self.color {
            Color::Role(role) => palette.color(role),
            Color::Rgb(rgb) => rgb,
        };
        [r, g, b, self.alpha]
    }
}

impl From<Role> for Paint {
    fn from(role: Role) -> Self {
        Self::role(role)
    }
}

/// A picture for [`Canvas::image`]: RGBA pixels shared between views
/// (cloning it is cheap, so build it once and keep it in the app state).
#[derive(Clone)]
pub struct Image(pub(crate) Arc<ImageData>);

pub(crate) struct ImageData {
    pub width: u32,
    pub height: u32,
    /// Premultiplied RGBA, row by row.
    pub pixels: Vec<u8>,
}

impl Image {
    /// An image from straight (not premultiplied) RGBA bytes, row by row.
    /// `None` if `rgba` is not `width * height * 4` bytes or a side is 0.
    pub fn from_rgba(width: u32, height: u32, mut rgba: Vec<u8>) -> Option<Self> {
        let length = (width as usize)
            .checked_mul(height as usize)?
            .checked_mul(4)?;
        if width == 0 || height == 0 || rgba.len() != length {
            return None;
        }
        for pixel in rgba.as_chunks_mut::<4>().0 {
            let a = u16::from(pixel[3]);
            for channel in &mut pixel[..3] {
                *channel = ((u16::from(*channel) * a + 127) / 255) as u8;
            }
        }
        Some(Self(Arc::new(ImageData {
            width,
            height,
            pixels: rgba,
        })))
    }

    pub fn width(&self) -> u32 {
        self.0.width
    }

    pub fn height(&self) -> u32 {
        self.0.height
    }
}

impl fmt::Debug for Image {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "Image({}x{})", self.0.width, self.0.height)
    }
}

/// A path for [`Canvas::fill_path`] and [`Canvas::stroke_path`], in canvas
/// units: `path().move_to(0.0, 0.0).line_to(1.0, 0.5).close()`.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Path(pub(crate) Vec<Segment>);

#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) enum Segment {
    Move(f32, f32),
    Line(f32, f32),
    Quad(f32, f32, f32, f32),
    Cubic(f32, f32, f32, f32, f32, f32),
    Close,
}

/// An empty path.
pub fn path() -> Path {
    Path::default()
}

impl Path {
    pub fn move_to(mut self, x: f32, y: f32) -> Self {
        self.0.push(Segment::Move(x, y));
        self
    }

    pub fn line_to(mut self, x: f32, y: f32) -> Self {
        self.0.push(Segment::Line(x, y));
        self
    }

    /// A quadratic curve through control point (x1, y1) to (x, y).
    pub fn quad_to(mut self, x1: f32, y1: f32, x: f32, y: f32) -> Self {
        self.0.push(Segment::Quad(x1, y1, x, y));
        self
    }

    /// A cubic curve through control points (x1, y1) and (x2, y2) to (x, y).
    pub fn cubic_to(mut self, x1: f32, y1: f32, x2: f32, y2: f32, x: f32, y: f32) -> Self {
        self.0.push(Segment::Cubic(x1, y1, x2, y2, x, y));
        self
    }

    /// A straight line back to the start of the current figure.
    pub fn close(mut self) -> Self {
        self.0.push(Segment::Close);
        self
    }
}

/// How [`Canvas::text`] draws its text.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct TextStyle {
    /// Font size in canvas units (the line is 1.3 times as high).
    pub size: f32,
    pub paint: Paint,
    pub align: Align,
}

impl TextStyle {
    /// Centred text of `size` canvas units.
    pub fn new(size: f32, paint: impl Into<Paint>) -> Self {
        Self {
            size,
            paint: paint.into(),
            align: Align::Center,
        }
    }

    pub fn align(mut self, align: Align) -> Self {
        self.align = align;
        self
    }
}

/// A rectangle in canvas units.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub(crate) struct Area {
    pub x: f32,
    pub y: f32,
    pub width: f32,
    pub height: f32,
}

impl Area {
    fn new(x: f32, y: f32, width: f32, height: f32) -> Self {
        Self {
            x,
            y,
            width: width.max(0.0),
            height: height.max(0.0),
        }
    }

    pub fn contains(&self, x: f32, y: f32) -> bool {
        x >= self.x && y >= self.y && x < self.x + self.width && y < self.y + self.height
    }

    pub fn center(&self) -> (f32, f32) {
        (self.x + self.width / 2.0, self.y + self.height / 2.0)
    }
}

#[derive(Clone, Debug)]
pub(crate) enum Shape {
    FillRect(Area, Paint),
    StrokeRect(Area, f32, Paint),
    RoundedRect(Area, f32, Paint),
    Line(f32, f32, f32, f32, f32, Paint),
    Circle(f32, f32, f32, Paint),
    StrokeCircle(f32, f32, f32, f32, Paint),
    FillPath(Path, Paint),
    StrokePath(Path, f32, Paint),
    Text(Area, Text, TextStyle),
    Image(Area, Image),
}

/// A part of a drawing that the user can read or act on: it is in the semantic tree and the keyboard can reach
/// it (see [`Canvas`]). Build one with [`region`].
#[derive(Debug)]
pub struct Region<M> {
    pub(crate) id: u32,
    pub(crate) area: Area,
    pub(crate) name: Text,
    pub(crate) role: SemanticRole,
    pub(crate) selected: bool,
    pub(crate) disabled: bool,
    pub(crate) on_press: Option<M>,
    pub(crate) on_activate: Option<M>,
    pub(crate) on_secondary: Option<M>,
}

/// A region with an id unique within its canvas (for example the cell
/// index), a rectangle in canvas units and the name a screen reader reads.
/// Its role is [`SemanticRole::Cell`] unless set.
pub fn region<M>(id: u32, x: f32, y: f32, width: f32, height: f32, name: Text) -> Region<M> {
    Region {
        id,
        area: Area::new(x, y, width, height),
        name,
        role: SemanticRole::Cell,
        selected: false,
        disabled: false,
        on_press: None,
        on_activate: None,
        on_secondary: None,
    }
}

impl<M> Region<M> {
    /// What the region is: a `Cell` of a board (the default), a `Button`
    /// drawn by the app, an `Image`, a `Label`.
    pub fn role(mut self, role: SemanticRole) -> Self {
        self.role = role;
        self
    }

    /// The region is the current choice (a selected card, the cursor of
    /// a game that keeps its own); reported in the semantic tree.
    pub fn selected(mut self, selected: bool) -> Self {
        self.selected = selected;
        self
    }

    /// The region cannot be used right now; it can still be focused and
    /// read, but sends no messages.
    pub fn disabled(mut self, disabled: bool) -> Self {
        self.disabled = disabled;
        self
    }

    /// Sent by a primary click (press and release on this region, not
    /// dragged), or Enter or Space while it has focus. Without it, Enter
    /// and Space go to [`App::key`](super::App::key).
    pub fn on_press(mut self, message: M) -> Self {
        self.on_press = Some(message);
        self
    }

    /// Sent by a double click, after the messages of its clicks, and by Enter while the region has focus:
    /// for something that a click only selects, such as a file.
    pub fn on_activate(mut self, message: M) -> Self {
        self.on_activate = Some(message);
        self
    }

    /// Sent by a secondary click, or the Menu key or Shift+F10 while it has
    /// focus: the place for a region's actions (see "Contextual actions" on
    /// [`Canvas`]).
    pub fn on_secondary_press(mut self, message: M) -> Self {
        self.on_secondary = Some(message);
        self
    }

    pub(crate) fn message(&self, button: Button) -> Option<&M> {
        if self.disabled {
            return None;
        }
        match button {
            Button::Primary => self.on_press.as_ref(),
            Button::Secondary => self.on_secondary.as_ref(),
            Button::Middle => None,
        }
    }
}

/// A pointer event over a canvas, in canvas units. During a drag (a button
/// held since a press on the canvas) `x` and `y` may lie outside the
/// canvas, even be negative.
#[derive(Clone, Copy, Debug, PartialEq)]
#[non_exhaustive]
pub struct CanvasPointer {
    pub x: f32,
    pub y: f32,
    /// What happened: motion, a press or release of a button, or the
    /// pointer leaving the canvas.
    pub event: Pointer,
    /// The topmost region under the pointer, if any (during a drag: the
    /// drop target).
    pub region: Option<u32>,
    /// The region under the press that started the current capture (the
    /// drag source), from that press until its release or
    /// [`Pointer::Cancel`]; `None` outside a capture or when the press
    /// was not on a region.
    pub origin: Option<u32>,
    /// The pointer has moved more than [`DRAG_DISTANCE`](super::DRAG_DISTANCE) logical pixels
    /// from the press during this capture. It stays true until the
    /// release: on a `Release` it means a drop, and no region click
    /// follows.
    pub dragged: bool,
}

type PointerHandler<M> = Box<dyn Fn(CanvasPointer) -> Option<M>>;
type FocusHandler<M> = Box<dyn Fn(u32) -> M>;

/// A canvas: an area the app draws itself (a game board, a chart), with
/// regions that keep it readable by keyboard and screen reader.
///
/// An app describes the drawing in **canvas units**, a coordinate space of
/// its own choosing (`canvas(9.0, 9.0)` for a 9 × 9 board: one unit per
/// cell). The toolkit scales that space to whatever room the layout gives
/// the canvas ([`Fit`]), so the board grows and shrinks with the window and
/// the output scale without the app computing pixels. Pointer events come
/// back in the same units.
///
/// Like the rest of the view, a canvas is rebuilt from the app's state on
/// every `view`: it is a list of shapes, not a retained surface.
///
/// # Real-time drawing and its cost
///
/// Each frame rebuilds the view; the toolkit compares it with the last one
/// and repaints only the rectangle around what changed. So a board that
/// stands still costs little however large the window is, and two small
/// changes far apart cost as much as all that lies between them. Ion Weave
/// (one canvas, a few dozen shapes and texts, 480 × 440) takes about 2.4 ms
/// for `tick` plus a paint of the whole window in a host release build,
/// 15 % of a 60 Hz frame (16.7 ms). Keep a frame well under that: fewer
/// texts beat fewer rectangles, since shaping text is the expensive part.
/// QEMU without KVM is 20-30 times slower (about 60 ms to paint the same
/// frame), so a 60 Hz timer there yields a few frames per second; that
/// measures the emulator, not the app. `apps/README.md` ("Measure a
/// frame") shows how to see where a frame's time goes.
///
/// # Regions: the semantic tree of a drawing
///
/// Pixels mean nothing to a screen reader or a keyboard. Every part of a
/// drawing that a user can read or act on is therefore declared as a
/// [`Region`]: a rectangle in canvas units with a role, a translated name
/// and a state. Regions are what makes a canvas accessible:
///
/// - each region is a node of the semantic tree (role, name, selected,
///   disabled, bounds), after the canvas's own node;
/// - when the canvas has keyboard focus, the arrow keys move between
///   regions (to the nearest region in that direction), Enter and Space
///   send the focused region's [`on_press`](Region::on_press), the Menu key
///   and Shift+F10 its [`on_secondary_press`](Region::on_secondary_press);
/// - a pointer click on a region sends the same messages as on a button;
/// - the toolkit draws the focus ring around the focused region in the
///   theme's accent colour, so focus is always visible.
///
/// Every region can take focus, even one without messages, so that a
/// screen reader user can walk a board and hear each cell. Its name should
/// say what a sighted user sees, including the state: "Row 3, column 5,
/// flagged", not the glyph that is drawn there. Build it with
/// [`Text::id`] and arguments, so that it is translated:
///
/// ```
/// use toren_gui::app::{Element, MsgId, Role, SemanticRole, Text, canvas, region};
///
/// // en.ftl: cell = Row { $row }, column { $col }, { $state ->
/// //     [flagged] flagged
/// //    *[covered] covered
/// // }
/// const CELL: MsgId = MsgId("cell");
///
/// #[derive(Clone)]
/// enum Msg { Open(u32), Flag(u32) }
///
/// fn board(flagged: &[bool; 9]) -> Element<'_, Msg> {
///     let mut board = canvas(3.0, 3.0).background(Role::Surface);
///     for (i, flag) in flagged.iter().enumerate() {
///         let (x, y) = ((i % 3) as f32, (i / 3) as f32);
///         let i = i as u32;
///         board = board
///             .fill_rect(x + 0.05, y + 0.05, 0.9, 0.9, Role::SurfaceRaised)
///             .region(
///                 region(i, x, y, 1.0, 1.0, Text::id(CELL)
///                     .with("row", i64::from(i / 3 + 1))
///                     .with("col", i64::from(i % 3 + 1))
///                     .with("state", if *flag { "flagged" } else { "covered" }.to_string()))
///                 .on_press(Msg::Open(i))
///                 .on_secondary_press(Msg::Flag(i)),
///             );
///         if *flag {
///             board = board.circle(x + 0.5, y + 0.5, 0.25, Role::Warning);
///         }
///     }
///     Element::from(board).id("board")
/// }
/// ```
///
/// # Colours
///
/// Shapes are painted with a [`Paint`]: a theme [`Role`] (the normal case,
/// so a board follows the user's theme like every widget), a role with an
/// opacity, or, only inside a canvas, an explicit colour for content that
/// is data (a photo's pixels, a chart series the user picked).
///
/// # Pointer: clicks, drags and capture
///
/// Besides region clicks, [`Canvas::on_pointer`] receives every pointer
/// event over the canvas in canvas units ([`CanvasPointer`]), before any
/// region message. The rules:
///
/// - **Capture.** A primary or secondary press on the canvas focuses it
///   (and the region under the pointer, sending [`on_focus`](Self::on_focus))
///   and captures the pointer: motion and the release go to this canvas
///   until the button is released, even outside it or the window, with
///   coordinates that may be negative. Other presses during a capture are
///   ignored. [`CanvasPointer::origin`] is the region under the press (the
///   drag source) for the whole capture; [`CanvasPointer::region`] is the
///   region under the pointer now (the drop target).
/// - **Click or drag.** Once the pointer has moved more than
///   [`DRAG_DISTANCE`](super::DRAG_DISTANCE) logical pixels (4) from the
///   press on either axis, [`CanvasPointer::dragged`] is true until the
///   release. A release with `dragged` false on the region it was pressed
///   on is a **click**: after `on_pointer`, the toolkit sends the region's
///   [`on_press`](Region::on_press) (primary) or
///   [`on_secondary_press`](Region::on_secondary_press) (secondary). A
///   dragged release never clicks, even back on its own region, so "drag
///   it back where it was" does nothing.
/// - **Cancel.** A capture ends without a release on Esc (the key goes no
///   further), when the pointer leaves the window, or when the input is
///   reset: `on_pointer` gets [`Pointer::Cancel`](super::Pointer::Cancel)
///   at the last position and no click follows. Undo the drag there.
///   `Pointer::Leave` is only for hovering, never during a capture.
/// - **No click count.** There is no double click on a canvas; give the
///   action a key and a button, or a secondary click, instead.
/// - **Keyboard.** Enter and Space send the focused region's `on_press`,
///   the Menu key and Shift+F10 its `on_secondary_press`. A region without
///   `on_press` lets Enter and Space through to [`App::key`](super::App::key):
///   that is how a click and Enter can do different things.
///
/// Every pointer action must have a keyboard way too. The usual pattern
/// gives a click and Enter the same `on_press` and a drag a keyboard
/// equivalent (pick up with Enter, move with the arrows, drop with Enter).
/// This test shows both, plus a click that differs from Enter:
///
/// ```
/// use toren_gui::Size;
/// use toren_gui::app::{
///     App, Button, CanvasPointer, Element, Environment, Key, KeyEvent, Layout, MsgId, Named,
///     Palette, Pointer, Role, Task, Text, Ui, canvas, region, scancode,
/// };
///
/// const PILE: MsgId = MsgId("pile");
/// const EN: &str = "pile = Pile { $n }, { $count } cards\n";
///
/// /// Three piles; pile 2 is home.
/// struct Piles { count: [u32; 3], cursor: u32, held: Option<u32>, dragging: Option<u32> }
///
/// #[derive(Clone, Debug)]
/// enum Msg { Pointer(CanvasPointer), Cursor(u32), Enter, Escape }
///
/// impl Piles {
///     fn shift(&mut self, from: u32, to: u32) {
///         if from != to && self.count[from as usize] > 0 {
///             self.count[from as usize] -= 1;
///             self.count[to as usize] += 1;
///         }
///     }
/// }
///
/// impl App for Piles {
///     type Message = Msg;
///     fn title(&self) -> Text { Text::id(PILE).with("n", 0).with("count", 0) }
///
///     fn update(&mut self, message: Msg) -> Task {
///         match message {
///             Msg::Pointer(e) => match e.event {
///                 // The drag source; a game draws the card under the pointer
///                 // from here on.
///                 Pointer::Press(Button::Primary) => self.dragging = e.origin,
///                 Pointer::Release(Button::Primary) => {
///                     self.dragging = None;
///                     match (e.origin, e.region, e.dragged) {
///                         // A drop on another pile.
///                         (Some(from), Some(to), true) => self.shift(from, to),
///                         // A click (pressed and released here, not
///                         // dragged): send the top card home.
///                         (Some(from), Some(to), false) if from == to => self.shift(from, 2),
///                         _ => {}
///                     }
///                 }
///                 // Esc, or the pointer left the window: put it back.
///                 Pointer::Cancel => self.dragging = None,
///                 _ => {}
///             },
///             Msg::Cursor(pile) => self.cursor = pile,
///             // The keyboard's drag: Enter picks up, arrows move, Enter drops.
///             Msg::Enter => match self.held.take() {
///                 None => self.held = Some(self.cursor),
///                 Some(from) => self.shift(from, self.cursor),
///             },
///             Msg::Escape => self.held = None,
///         }
///         Task::None
///     }
///
///     fn view(&self) -> Element<'_, Msg> {
///         let mut board = canvas(3.0, 1.0)
///             .on_pointer(|e| Some(Msg::Pointer(e)))
///             .on_focus(Msg::Cursor);
///         for pile in 0..3u32 {
///             let x = pile as f32;
///             board = board
///                 .rounded_rect(x + 0.1, 0.1, 0.8, 0.8, 0.1, Role::SurfaceRaised)
///                 // No on_press: a click is handled in on_pointer, and
///                 // Enter reaches App::key.
///                 .region(
///                     region(pile, x, 0.0, 1.0, 1.0, Text::id(PILE)
///                         .with("n", i64::from(pile + 1))
///                         .with("count", i64::from(self.count[pile as usize])))
///                     .selected(self.held == Some(pile)),
///                 );
///         }
///         Element::from(board).id("board")
///     }
///
///     fn key(&self, event: &KeyEvent) -> Option<Msg> {
///         match event.key {
///             Key::Named(Named::Enter) => Some(Msg::Enter),
///             Key::Named(Named::Escape) => Some(Msg::Escape),
///             _ => None,
///         }
///     }
/// }
///
/// let environment = Environment {
///     language: "en", translations: &[("en", EN)], keyboard: Layout::Us,
///     palette: Palette::NIGHT, fonts: Vec::new(),
/// };
/// let piles = Piles { count: [3, 0, 0], cursor: 0, held: None, dragging: None };
/// let mut ui = Ui::new(piles, environment, Size { width: 300, height: 100 }).unwrap();
/// // The middle of pile n, in buffer pixels (semantics: window, canvas, piles).
/// let at = |ui: &Ui<Piles>, n: usize| {
///     let (x, y) = ui.semantics()[2 + n].bounds.center();
///     ui.to_buffer(x, y)
/// };
///
/// // A drag from pile 0 to pile 1.
/// let ((x0, y0), (x1, y1)) = (at(&ui, 0), at(&ui, 1));
/// ui.pointer(x0, y0, Pointer::Press(Button::Primary));
/// assert_eq!(ui.app().dragging, Some(0));
/// ui.pointer(x1, y1, Pointer::Motion);
/// ui.pointer(x1, y1, Pointer::Release(Button::Primary));
/// assert_eq!(ui.app().count, [2, 1, 0]);
///
/// // A click on pile 0 sends its top card home. A wobble within
/// // DRAG_DISTANCE is still a click.
/// ui.pointer(x0, y0, Pointer::Press(Button::Primary));
/// ui.pointer(x0 + 3, y0 + 2, Pointer::Release(Button::Primary));
/// assert_eq!(ui.app().count, [1, 1, 1]);
///
/// // A cancelled drag: Esc during the drag, then the release moves nothing.
/// ui.pointer(x1, y1, Pointer::Press(Button::Primary));
/// ui.pointer(x0, y0, Pointer::Motion);
/// ui.key(scancode::ESCAPE, true);
/// ui.key(scancode::ESCAPE, false);
/// assert_eq!(ui.app().dragging, None);
/// ui.pointer(x0, y0, Pointer::Release(Button::Primary));
/// assert_eq!(ui.app().count, [1, 1, 1]);
///
/// // The same move by keyboard: focus is on pile 1 (the last press), Enter
/// // picks up, Left moves, Enter drops on pile 0.
/// for code in [scancode::ENTER, scancode::ARROW_LEFT, scancode::ENTER] {
///     ui.key(code, true);
///     ui.key(code, false);
/// }
/// assert_eq!(ui.app().count, [2, 0, 1]);
/// ```
///
/// # Overlapping regions
///
/// Regions may overlap (a fanned pile of cards). The rules:
///
/// - **Pointer:** the region added last is on top; the pointer hits the
///   topmost region under it.
/// - **Arrows:** from the focused region, an arrow goes to the region whose
///   centre lies that way and scores lowest, where the score is the
///   distance along the arrow plus twice the distance across it (so a grid
///   moves to its neighbour). A region whose centre is not strictly that
///   way is never chosen, so **regions with the same centre as the focused
///   one cannot be reached by arrows**. Of equal scores the topmost wins.
/// - **Tab** enters the canvas at its first region; there is no Tab stop
///   per region.
/// - **A vanished region:** when the focused region is not in the new view
///   (the top card went home), the region whose centre is nearest to where
///   it was takes focus, the topmost of equal ones, and
///   [`on_focus`](Self::on_focus) tells the app. With no region left, the
///   canvas itself keeps focus and the next arrow goes to the first region.
/// - **[`Task::FocusRegion`](super::Task::FocusRegion)** moves focus to any
///   region, covered or not; it does not send `on_focus` (the app chose it).
///
/// So declare what the user can act on: an exposed strip for each card of
/// a fanned run (distinct centres, so Up and Down walk it), and one region
/// for a squared stack ("Stock, 24 cards") rather than 24 coincident ones.
/// Where the cards of a stack must each be reachable, cycle them from
/// [`App::key`](super::App::key) with `Task::FocusRegion`, Page Up and Page
/// Down for example (keys the canvas does not use reach the app):
///
/// ```
/// use toren_gui::Size;
/// use toren_gui::app::{
///     App, Element, Environment, Key, KeyEvent, Layout, MsgId, Named, Palette, Role, Task,
///     Text, Ui, canvas, region, scancode,
/// };
///
/// const CARD: MsgId = MsgId("card");
/// const EN: &str = "card = Card { $n }\n";
///
/// /// A fanned run of cards 0..len (0 at the bottom, offset 0.3 down
/// /// each), and a squared stack of three cards 10, 11, 12 beside it.
/// struct Table { len: u32, cursor: u32 }
///
/// #[derive(Clone, Debug)]
/// enum Msg { Cursor(u32), Cycle(i32), Take }
///
/// impl App for Table {
///     type Message = Msg;
///     fn title(&self) -> Text { Text::id(CARD).with("n", 0) }
///     fn update(&mut self, message: Msg) -> Task {
///         match message {
///             Msg::Cursor(id) => self.cursor = id,
///             // Within the stack: the next card down or up, by the app's
///             // own order.
///             Msg::Cycle(step) => {
///                 let next = (self.cursor as i32 - 10 + step).rem_euclid(3) as u32 + 10;
///                 self.cursor = next;
///                 return Task::FocusRegion("table", next);
///             }
///             Msg::Take => self.len -= 1,
///         }
///         Task::None
///     }
///     fn view(&self) -> Element<'_, Msg> {
///         let name = |n: u32| Text::id(CARD).with("n", i64::from(n));
///         let mut table = canvas(3.0, 2.0).on_focus(Msg::Cursor);
///         for n in 0..self.len {
///             let y = n as f32 * 0.3;
///             table = table
///                 .rounded_rect(0.1, y, 0.8, 1.0, 0.1, Role::SurfaceRaised)
///                 .region(region(n, 0.1, y, 0.8, 1.0, name(n)).on_press(Msg::Take));
///         }
///         for n in 10..13 {
///             table = table.region(region(n, 2.0, 0.0, 0.8, 1.0, name(n)));
///         }
///         Element::from(table).id("table")
///     }
///     fn key(&self, event: &KeyEvent) -> Option<Msg> {
///         let in_stack = self.cursor >= 10;
///         match event.key {
///             Key::Named(Named::PageDown) if in_stack => Some(Msg::Cycle(1)),
///             Key::Named(Named::PageUp) if in_stack => Some(Msg::Cycle(-1)),
///             _ => None,
///         }
///     }
/// }
///
/// let environment = Environment {
///     language: "en", translations: &[("en", EN)], keyboard: Layout::Us,
///     palette: Palette::NIGHT, fonts: Vec::new(),
/// };
/// let mut ui = Ui::new(Table { len: 3, cursor: 0 }, environment,
///     Size { width: 300, height: 200 }).unwrap();
/// let tap = |ui: &mut Ui<Table>, code| { ui.key(code, true); ui.key(code, false); };
///
/// // Tab enters at card 0; Down walks the fanned run, although the cards
/// // overlap, because their centres differ.
/// tap(&mut ui, scancode::TAB);
/// tap(&mut ui, scancode::ARROW_DOWN);
/// tap(&mut ui, scancode::ARROW_DOWN);
/// assert_eq!(ui.focused_region(), Some(2));
///
/// // Enter takes the top card: focus goes to the nearest card left (1),
/// // and on_focus tells the app.
/// tap(&mut ui, scancode::ENTER);
/// assert_eq!((ui.focused_region(), ui.app().cursor), (Some(1), 1));
///
/// // Right reaches the stack at its topmost card (12, the last added of
/// // three equal candidates); arrows cannot go deeper, Page Down can.
/// tap(&mut ui, scancode::ARROW_RIGHT);
/// assert_eq!(ui.focused_region(), Some(12));
/// tap(&mut ui, scancode::PAGE_DOWN);
/// assert_eq!(ui.focused_region(), Some(10));
/// tap(&mut ui, scancode::PAGE_UP);
/// assert_eq!(ui.focused_region(), Some(12));
/// ```
///
/// # Contextual actions (a keyboard-accessible context menu)
///
/// Popup menus are later work (ADR-0033 section 3). Until then, actions
/// for one region are shown as a row of ordinary buttons in the view,
/// which the keyboard and a screen reader already handle. The pattern:
///
/// 1. [`on_secondary_press`](Region::on_secondary_press) (secondary click,
///    Menu key, Shift+F10) stores the target region's id in the state and
///    returns [`Task::Focus`](super::Task::Focus) to the first action.
/// 2. The view shows a label naming the target ("Actions for card 7")
///    and one button per action, each with an [`Element::id`](super::Element::id).
///    Tab and Shift+Tab move between them, Enter or a click runs one.
/// 3. An action, or Esc (it reaches [`App::key`](super::App::key) because
///    buttons do not use it), closes the row and returns
///    [`Task::FocusRegion`](super::Task::FocusRegion) with the stored id, so
///    the user is back on the board where they were.
///
/// The target is the stored id, not the focus, so it stays put while focus
/// is on the buttons:
///
/// ```
/// use toren_gui::Size;
/// use toren_gui::app::{
///     App, Element, Environment, Key, KeyEvent, Layout, MsgId, Named, Palette, Task, Text, Ui,
///     WidgetKey, button, canvas, column, label, region, row, scancode,
/// };
///
/// const CARD: MsgId = MsgId("card");
/// const ACTIONS: MsgId = MsgId("actions");
/// const HOME: MsgId = MsgId("home");
/// const CANCEL: MsgId = MsgId("cancel");
/// const EN: &str = "card = Card { $n }\nactions = Actions for card { $n }\n\
///                   home = Send home\ncancel = Cancel\n";
///
/// #[derive(Default)]
/// struct Game { menu: Option<u32>, home: Vec<u32> }
///
/// #[derive(Clone, Debug)]
/// enum Msg { Menu(u32), Home, Close }
///
/// impl App for Game {
///     type Message = Msg;
///     fn title(&self) -> Text { Text::id(CARD).with("n", 0) }
///     fn update(&mut self, message: Msg) -> Task {
///         match message {
///             Msg::Menu(card) => {
///                 self.menu = Some(card);
///                 return Task::Focus("action-home");
///             }
///             Msg::Home | Msg::Close => {
///                 let Some(card) = self.menu.take() else { return Task::None };
///                 if matches!(message, Msg::Home) {
///                     self.home.push(card);
///                 }
///                 return Task::FocusRegion("board", card);
///             }
///         }
///     }
///     fn view(&self) -> Element<'_, Msg> {
///         let mut board = canvas(3.0, 1.0);
///         for card in 0..3 {
///             board = board.region(
///                 region(card, card as f32, 0.0, 1.0, 1.0, Text::id(CARD).with("n", i64::from(card)))
///                     .on_secondary_press(Msg::Menu(card)),
///             );
///         }
///         let mut parts = vec![Element::from(board).id("board")];
///         if let Some(card) = self.menu {
///             parts.push(label(Text::id(ACTIONS).with("n", i64::from(card))));
///             parts.push(row(vec![
///                 button(Text::id(HOME)).on_press(Msg::Home).id("action-home"),
///                 button(Text::id(CANCEL)).on_press(Msg::Close).id("action-cancel"),
///             ]));
///         }
///         column(parts)
///     }
///     fn key(&self, event: &KeyEvent) -> Option<Msg> {
///         match event.key {
///             Key::Named(Named::Escape) if self.menu.is_some() => Some(Msg::Close),
///             _ => None,
///         }
///     }
/// }
///
/// let environment = Environment {
///     language: "en", translations: &[("en", EN)], keyboard: Layout::Us,
///     palette: Palette::NIGHT, fonts: Vec::new(),
/// };
/// let mut ui = Ui::new(Game::default(), environment, Size { width: 300, height: 200 }).unwrap();
/// let tap = |ui: &mut Ui<Game>, code| { ui.key(code, true); ui.key(code, false); };
///
/// // On card 1, the Menu key opens the actions: focus on "Send home",
/// // and the label tells a screen reader what they apply to.
/// tap(&mut ui, scancode::TAB);
/// tap(&mut ui, scancode::ARROW_RIGHT);
/// tap(&mut ui, scancode::CONTEXT_MENU);
/// assert_eq!(ui.focused(), Some(&WidgetKey::Id("action-home")));
/// assert!(ui.semantics().iter().any(|n| n.name == "Actions for card 1"));
///
/// // Esc closes them and puts focus back on card 1.
/// tap(&mut ui, scancode::ESCAPE);
/// assert_eq!((ui.focused(), ui.focused_region()), (Some(&WidgetKey::Id("board")), Some(1)));
///
/// // Again, and Enter runs the action for card 1, not the focused button's
/// // neighbour or whatever is focused.
/// tap(&mut ui, scancode::CONTEXT_MENU);
/// tap(&mut ui, scancode::ENTER);
/// assert_eq!(ui.app().home, [1]);
/// assert_eq!(ui.focused_region(), Some(1));
/// ```
///
/// Build one with [`canvas`], add shapes and regions, and turn it into an
/// [`Element`](super::Element) with `.into()` or `Element::from`.
pub struct Canvas<M> {
    pub(crate) width: f32,
    pub(crate) height: f32,
    pub(crate) fit: Fit,
    pub(crate) background: Option<Paint>,
    pub(crate) name: Option<Text>,
    pub(crate) shapes: Vec<Shape>,
    pub(crate) regions: Vec<Region<M>>,
    pub(crate) on_pointer: Option<PointerHandler<M>>,
    pub(crate) on_focus: Option<FocusHandler<M>>,
}

/// A canvas `width` × `height` canvas units large (any positive numbers;
/// pick what makes the drawing simple). Its natural size in a layout is the
/// same number of logical pixels; like a grid it fills the room it gets
/// unless given a [`Length`](super::Length).
pub fn canvas<M>(width: f32, height: f32) -> Canvas<M> {
    Canvas {
        width: if width > 0.0 { width } else { 1.0 },
        height: if height > 0.0 { height } else { 1.0 },
        fit: Fit::default(),
        background: None,
        name: None,
        shapes: Vec::new(),
        regions: Vec::new(),
        on_pointer: None,
        on_focus: None,
    }
}

impl<M> Canvas<M> {
    pub fn fit(mut self, fit: Fit) -> Self {
        self.fit = fit;
        self
    }

    /// Paint the canvas's area (inside the fit, not the margins around a
    /// [`Fit::Contain`] board) before the shapes. Without it the window
    /// background shows.
    pub fn background(mut self, paint: impl Into<Paint>) -> Self {
        self.background = Some(paint.into());
        self
    }

    /// The canvas's own name in the semantic tree ("Game board").
    pub fn name(mut self, name: Text) -> Self {
        self.name = Some(name);
        self
    }

    fn shape(mut self, shape: Shape) -> Self {
        self.shapes.push(shape);
        self
    }

    pub fn fill_rect(
        self,
        x: f32,
        y: f32,
        width: f32,
        height: f32,
        paint: impl Into<Paint>,
    ) -> Self {
        self.shape(Shape::FillRect(
            Area::new(x, y, width, height),
            paint.into(),
        ))
    }

    /// A rectangle's outline, `line` canvas units wide, centred on its edge.
    pub fn stroke_rect(
        self,
        x: f32,
        y: f32,
        width: f32,
        height: f32,
        line: f32,
        paint: impl Into<Paint>,
    ) -> Self {
        let area = Area::new(x, y, width, height);
        self.shape(Shape::StrokeRect(area, line, paint.into()))
    }

    /// A filled rectangle with corners rounded by `radius` canvas units.
    pub fn rounded_rect(
        self,
        x: f32,
        y: f32,
        width: f32,
        height: f32,
        radius: f32,
        paint: impl Into<Paint>,
    ) -> Self {
        let area = Area::new(x, y, width, height);
        self.shape(Shape::RoundedRect(area, radius, paint.into()))
    }

    /// A straight line `width` canvas units wide.
    pub fn line(
        self,
        x1: f32,
        y1: f32,
        x2: f32,
        y2: f32,
        width: f32,
        paint: impl Into<Paint>,
    ) -> Self {
        self.shape(Shape::Line(x1, y1, x2, y2, width, paint.into()))
    }

    /// A filled circle (an ellipse under [`Fit::Stretch`]).
    pub fn circle(self, cx: f32, cy: f32, radius: f32, paint: impl Into<Paint>) -> Self {
        self.shape(Shape::Circle(cx, cy, radius, paint.into()))
    }

    /// A circle's outline, `line` canvas units wide.
    pub fn stroke_circle(
        self,
        cx: f32,
        cy: f32,
        radius: f32,
        line: f32,
        paint: impl Into<Paint>,
    ) -> Self {
        self.shape(Shape::StrokeCircle(cx, cy, radius, line, paint.into()))
    }

    /// A filled path (non-zero winding).
    pub fn fill_path(self, path: Path, paint: impl Into<Paint>) -> Self {
        self.shape(Shape::FillPath(path, paint.into()))
    }

    /// A path's outline, `line` canvas units wide, with round joins.
    pub fn stroke_path(self, path: Path, line: f32, paint: impl Into<Paint>) -> Self {
        self.shape(Shape::StrokePath(path, line, paint.into()))
    }

    /// One line of text in a box, vertically centred. Translated like any
    /// text ([`Text::id`]); the box clips nothing, so keep it large enough
    /// for longer translations. Text drawn here is not in the semantic tree:
    /// give the region it belongs to a name that says it.
    pub fn text(
        self,
        x: f32,
        y: f32,
        width: f32,
        height: f32,
        text: Text,
        style: TextStyle,
    ) -> Self {
        self.shape(Shape::Text(Area::new(x, y, width, height), text, style))
    }

    /// An image stretched over the box.
    pub fn image(self, x: f32, y: f32, width: f32, height: f32, image: &Image) -> Self {
        self.shape(Shape::Image(Area::new(x, y, width, height), image.clone()))
    }

    /// Add a region (see "Regions" above). Later regions are on top of
    /// earlier ones for the pointer; the keyboard moves by position (see
    /// "Overlapping regions" above).
    pub fn region(mut self, region: Region<M>) -> Self {
        self.regions.push(region);
        self
    }

    /// Every pointer event over the canvas, in canvas units; return a
    /// message or `None`. Region clicks are sent as well (after this
    /// handler's message), so an app does not need both for the same thing.
    /// Capture, the click/drag rule and [`Pointer::Cancel`] are under
    /// "Pointer: clicks, drags and capture" above.
    pub fn on_pointer(mut self, handler: impl Fn(CanvasPointer) -> Option<M> + 'static) -> Self {
        self.on_pointer = Some(Box::new(handler));
        self
    }

    /// Sent with the region's id whenever keyboard or pointer focus moves to
    /// another region of this canvas, also when the focused region vanished
    /// and the nearest one took over (a game that draws its own cursor
    /// follows the focus this way). Not sent for [`Task::FocusRegion`](super::Task::FocusRegion),
    /// which the app asked for itself.
    pub fn on_focus(mut self, handler: impl Fn(u32) -> M + 'static) -> Self {
        self.on_focus = Some(Box::new(handler));
        self
    }

    pub(crate) fn interactive(&self) -> bool {
        !self.regions.is_empty() || self.on_pointer.is_some()
    }

    pub(crate) fn region_at(&self, x: f32, y: f32) -> Option<&Region<M>> {
        self.regions.iter().rev().find(|r| r.area.contains(x, y))
    }

    /// The region whose centre is nearest to (x, y); of equal ones the
    /// topmost.
    pub(crate) fn nearest(&self, x: f32, y: f32) -> Option<u32> {
        self.regions
            .iter()
            .rev()
            .map(|r| {
                let (cx, cy) = r.area.center();
                ((cx - x) * (cx - x) + (cy - y) * (cy - y), r.id)
            })
            .min_by(|a, b| a.0.total_cmp(&b.0))
            .map(|(_, id)| id)
    }

    pub(crate) fn find(&self, id: u32) -> Option<&Region<M>> {
        self.regions.iter().find(|r| r.id == id)
    }

    /// The region nearest to `from` in a direction (`dx`, `dy` one of -1,
    /// 0, 1): its centre must lie that way; the distance along the
    /// direction counts once, the distance across it twice, so a grid
    /// moves to the neighbouring cell.
    pub(crate) fn neighbour(&self, from: u32, dx: f32, dy: f32) -> Option<u32> {
        let (cx, cy) = self.find(from)?.area.center();
        self.regions
            .iter()
            // Reversed, so that of equal candidates the topmost wins.
            .rev()
            .filter(|r| r.id != from)
            .filter_map(|r| {
                let (x, y) = r.area.center();
                let along = (x - cx) * dx + (y - cy) * dy;
                let across = (x - cx) * dy + (y - cy) * dx;
                let across = if across < 0.0 { -across } else { across };
                (along > 1e-4).then_some((along + 2.0 * across, r.id))
            })
            .min_by(|a, b| a.0.total_cmp(&b.0))
            .map(|(_, id)| id)
    }
}

impl<M> fmt::Debug for Canvas<M> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("Canvas")
            .field("width", &self.width)
            .field("height", &self.height)
            .field("fit", &self.fit)
            .field("shapes", &self.shapes.len())
            .field("regions", &self.regions.len())
            .finish()
    }
}

/// Where canvas units land in a rectangle of pixels (logical or physical):
/// `pixel = offset + unit * scale` per axis.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) struct Mapping {
    pub sx: f32,
    pub sy: f32,
    pub ox: f32,
    pub oy: f32,
}

impl Mapping {
    pub fn new<M>(canvas: &Canvas<M>, rect: Rect) -> Self {
        let (w, h) = (rect.width as f32, rect.height as f32);
        let (sx, sy) = (w / canvas.width, h / canvas.height);
        let (sx, sy) = match canvas.fit {
            Fit::Stretch => (sx, sy),
            Fit::Contain => {
                let s = if sx < sy { sx } else { sy };
                (s, s)
            }
        };
        Self {
            sx,
            sy,
            ox: rect.x as f32 + (w - canvas.width * sx) / 2.0,
            oy: rect.y as f32 + (h - canvas.height * sy) / 2.0,
        }
    }

    /// A pixel point in canvas units.
    pub fn to_canvas(self, x: f32, y: f32) -> (f32, f32) {
        let inverse = |p: f32, o: f32, s: f32| if s > 0.0 { (p - o) / s } else { 0.0 };
        (inverse(x, self.ox, self.sx), inverse(y, self.oy, self.sy))
    }

    /// An area in whole pixels, rounded outwards and kept inside `clip`.
    pub fn to_pixels(self, area: Area, clip: Rect) -> Rect {
        let x0 = self.ox + area.x * self.sx;
        let y0 = self.oy + area.y * self.sy;
        let x1 = x0 + area.width * self.sx;
        let y1 = y0 + area.height * self.sy;
        let floor =
            |v: f32, lo: u32, hi: u32| (v as i64).clamp(i64::from(lo), i64::from(hi)) as u32;
        let ceil = |v: f32, lo: u32, hi: u32| {
            let t = v as i64;
            let t = if (t as f32) < v { t + 1 } else { t };
            t.clamp(i64::from(lo), i64::from(hi)) as u32
        };
        let (cx1, cy1) = (
            clip.x.saturating_add(clip.width),
            clip.y.saturating_add(clip.height),
        );
        let (x0, y0) = (floor(x0, clip.x, cx1), floor(y0, clip.y, cy1));
        let (x1, y1) = (ceil(x1, x0, cx1), ceil(y1, y0, cy1));
        Rect {
            x: x0,
            y: y0,
            width: x1 - x0,
            height: y1 - y0,
        }
    }
}
