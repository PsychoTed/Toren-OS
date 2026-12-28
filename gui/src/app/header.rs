// SPDX-License-Identifier: MIT OR Apache-2.0
//! A title bar that the app fills and the toolkit draws (ADR-0070): the
//! app's own commands, the title and the window buttons in one row. It looks
//! like the compositor's (`user/gui-control-server/src/placement.rs`), which
//! windows without one of their own get.

use super::canvas::{Canvas, canvas, path, region};
use super::layout::{Placed, Rect, Widget, WidgetKey, place_bar};
use super::text::Text;
use super::theme::{Palette, Role};
use super::view::{Align, Element, Length, SemanticRole, label, row};
use crate::WindowState;
use alloc::vec::Vec;
use toren_i18n::{Localizer, MsgId};

/// How much of the window the title bar takes, in logical pixels.
pub const HEADER_HEIGHT: u32 = 40;
/// Room for one window button, the disc in its middle, and what is between
/// the last button's room and the window's edge.
const BUTTON: u32 = 34;
const DISC: f32 = 26.0;
const EDGE: u32 = 6;
const SPACING: u32 = 4;
/// Above and below the app's elements.
const MARGIN: u32 = 3;

const FACE: &str = "toren-title-bar";
const SIDE: &str = "toren-sidebar";
const TITLE: &str = "toren-title";
const PAGE: &str = "toren-page";

pub(super) const TEXTS: &[(&str, &str)] = &[
    ("en", include_str!("../i18n/en.ftl")),
    ("sv", include_str!("../i18n/sv.ftl")),
    ("de", include_str!("../i18n/de.ftl")),
    ("fr", include_str!("../i18n/fr.ftl")),
];

/// What an app puts in its title bar ([`App::header`](super::App::header)).
/// The toolkit adds the window buttons, and the bar moves the window where
/// nothing else takes the press.
///
/// Give each element a [`Length::Fixed`](super::Length::Fixed) width: a row does not measure text.
#[derive(Debug)]
pub struct Header<'a, M> {
    start: Vec<Element<'a, M>>,
    end: Vec<Element<'a, M>>,
    title: bool,
    sidebar: u32,
    page: Option<Text>,
}

impl<M> Default for Header<'_, M> {
    fn default() -> Self {
        Self::new()
    }
}

impl<'a, M> Header<'a, M> {
    /// Only the window's title and buttons.
    pub fn new() -> Self {
        Self {
            start: Vec::new(),
            end: Vec::new(),
            title: true,
            sidebar: 0,
            page: None,
        }
    }

    /// Elements at the left edge.
    pub fn start(mut self, elements: Vec<Element<'a, M>>) -> Self {
        self.start = elements;
        self
    }

    /// Elements before the window buttons.
    pub fn end(mut self, elements: Vec<Element<'a, M>>) -> Self {
        self.end = elements;
        self
    }

    /// The view has a sidebar at its left edge, this wide in logical pixels.
    /// The bar goes on above it in the same colour, with the title there,
    /// and the app's elements stand beside it.
    pub fn sidebar(mut self, width: u32) -> Self {
        self.sidebar = width;
        self
    }

    /// The name of the page beside the sidebar, in the middle above it.
    pub fn page(mut self, name: Text) -> Self {
        self.page = Some(name);
        self
    }

    /// Leave the title out, where the elements already say what the window
    /// shows (a path). The dock still has it.
    pub fn without_title(mut self) -> Self {
        self.title = false;
        self
    }
}

/// What the user wants done with the window, from the title bar that the
/// toolkit draws ([`Ui::take_window_command`](super::Ui::take_window_command)).
/// Closing is not one: it is [`Ui::closed`](super::Ui::closed).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum WindowCommand {
    /// Let the window follow the pointer until its button is released.
    Move,
    Minimize,
    Maximize,
    /// Back from maximized or fullscreen.
    Restore,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum WindowButton {
    Minimize,
    Maximize,
    Close,
}

impl WindowButton {
    const ALL: [Self; 3] = [Self::Minimize, Self::Maximize, Self::Close];

    const fn id(self) -> &'static str {
        match self {
            Self::Minimize => "toren-minimize",
            Self::Maximize => "toren-maximize",
            Self::Close => "toren-close",
        }
    }

    pub fn of(key: &WidgetKey) -> Option<Self> {
        Self::ALL
            .into_iter()
            .find(|button| *key == WidgetKey::Id(button.id()))
    }
}

/// How the bar looks now.
pub(super) struct Look<'a> {
    pub palette: &'a Palette,
    pub texts: &'a Localizer,
    pub title: &'a str,
    /// How wide the title is.
    pub title_width: u32,
    pub focused: bool,
    pub state: WindowState,
    /// The window button under the pointer.
    pub hot: Option<WindowButton>,
}

/// The bar's own widgets in a window this wide: what goes before the view,
/// and the window buttons, which go after it so that Tab comes to them last.
pub(super) fn place<M>(
    header: Header<'_, M>,
    window: Rect,
    look: &Look<'_>,
) -> (Vec<Placed<M>>, Vec<Placed<M>>) {
    let width = window.width;
    let bar = Rect {
        height: HEADER_HEIGHT,
        ..window
    };
    let sidebar = header.sidebar.min(width);
    let buttons = WindowButton::ALL.len() as u32 * BUTTON + EDGE;
    let left = width.saturating_sub(buttons);

    let mut placed = Vec::new();
    let face = Element::from(face(width, sidebar != 0, look)).id(FACE);
    place_bar(face, bar, &mut placed);
    if sidebar != 0 {
        let side = Rect {
            width: sidebar,
            ..window
        };
        let (wide, high) = (sidebar as f32, window.height as f32);
        let face = canvas(wide, high).background(Role::Surface);
        place_bar(Element::from(face).id(SIDE), side, &mut placed);
    }

    let between = header.title && sidebar == 0;
    let title = if between { look.title } else { "" };
    let ink = if look.focused {
        Role::TextBright
    } else {
        Role::TextDim
    };
    let mut items = header.start;
    // Between the two sides, unless something there already takes the room.
    if between || items.iter().all(|item| item.length != Length::Fill) {
        items.push(
            label(Text::data(title))
                .align(Align::Start)
                .color(ink)
                .truncate()
                .bold()
                .id(TITLE)
                .fill(),
        );
    }
    items.extend(header.end);
    let start = sidebar + EDGE;
    let room = Rect {
        x: start,
        y: MARGIN,
        width: left.saturating_sub(start + SPACING),
        height: HEADER_HEIGHT - 2 * MARGIN,
    };
    place_bar(row(items).spacing(SPACING), room, &mut placed);
    if between {
        for placed in &mut placed {
            if placed.key == WidgetKey::Id(TITLE) {
                centre(&mut placed.rect, look.title_width, width);
            }
        }
    } else {
        placed.retain(|placed| placed.key != WidgetKey::Id(TITLE));
    }
    if header.title && !between {
        let title = label(Text::data(look.title)).color(ink).truncate().bold();
        let above = Rect {
            x: EDGE,
            width: sidebar.saturating_sub(2 * EDGE),
            ..bar
        };
        place_bar(title.id(TITLE), above, &mut placed);
    }

    if let Some(name) = header.page {
        // As much room on both sides, so that the text is in the middle.
        let page = Rect {
            x: sidebar + buttons,
            width: left.saturating_sub(sidebar + buttons),
            ..bar
        };
        let name = label(name).color(Role::TextBright).truncate().bold();
        place_bar(name.id(PAGE), page, &mut placed);
    }

    let mut after = Vec::new();
    for (index, button) in (0..).zip(WindowButton::ALL) {
        // The corner belongs to the last one, so that a quick throw of the
        // pointer hits it.
        let edge = if button == WindowButton::Close {
            EDGE
        } else {
            0
        };
        let place = Rect {
            x: left + index * BUTTON,
            width: BUTTON + edge,
            ..bar
        };
        let drawing = Element::from(sign(button, place.width, look)).id(button.id());
        place_bar(drawing, place, &mut after);
    }
    for placed in placed.iter_mut().chain(&mut after) {
        placed.clear = true;
        // The face of the bar is as light as a panel's, but not beside a sidebar.
        if look.focused && sidebar == 0 && matches!(placed.widget, Widget::Panel) {
            placed.color = Role::Background;
        }
        // The app's own labels are as quiet as the title without the focus.
        if !look.focused && matches!(placed.widget, Widget::Label { .. }) {
            placed.color = Role::TextDim;
        }
    }
    (placed, after)
}

/// Whether a widget only paints the bar: nothing to tell about it.
pub(super) fn is_face(key: &WidgetKey) -> bool {
    [FACE, SIDE].iter().any(|id| *key == WidgetKey::Id(id))
}

/// Text this wide in the middle of the window, or as near as `room` allows.
fn centre(room: &mut Rect, text: u32, window: u32) {
    let text = text.min(room.width);
    let last = room.x + room.width - text;
    room.x = (window.saturating_sub(text) / 2).clamp(room.x, last);
    room.width = text;
}

fn face<M>(width: u32, sidebar: bool, look: &Look<'_>) -> Canvas<M> {
    let high = HEADER_HEIGHT as f32;
    // Beside a sidebar the bar is a part of the view.
    let role = if look.focused && !sidebar {
        Role::Surface
    } else {
        Role::Background
    };
    let face = canvas(width as f32, high).background(role);
    // High Contrast has one colour for both: a line shows the focus there.
    if look.focused && look.palette.surface == look.palette.background {
        face.fill_rect(0.0, high - 2.0, width as f32, 2.0, Role::Accent)
    } else {
        face
    }
}

/// A window button: the same shapes as the compositor's (its `build.rs`).
fn sign<M>(button: WindowButton, width: u32, look: &Look<'_>) -> Canvas<M> {
    const LINE: f32 = 1.3;
    let (wide, high) = (width as f32, HEADER_HEIGHT as f32);
    let (x, y) = (BUTTON as f32 / 2.0, high / 2.0);
    let normal = look.state == WindowState::Normal;
    let id = MsgId(match button {
        WindowButton::Minimize => "minimize",
        WindowButton::Maximize if normal => "maximize",
        WindowButton::Maximize => "restore",
        WindowButton::Close => "close",
    });
    let name = |id| Text::data(look.texts.format(id, &[]));
    let (fill, ink) = match (look.hot == Some(button), button) {
        (true, WindowButton::Close) => (Some(Role::Error), Role::Background),
        (true, _) => (Some(Role::Accent), Role::Background),
        _ if look.focused => (Some(Role::SurfaceRaised), Role::TextBright),
        _ => (None, Role::TextDim),
    };
    let mut drawing = canvas(wide, high);
    if let Some(fill) = fill {
        drawing = drawing.circle(x, y, DISC / 2.0, fill);
    }
    let line = |drawing: Canvas<M>, points: [(f32, f32); 2]| {
        let [(x1, y1), (x2, y2)] = points;
        drawing.line(x + x1, y + y1, x + x2, y + y2, LINE, ink)
    };
    // A square with cut corners around (cx, cy).
    let ring = |drawing: Canvas<M>, (cx, cy): (f32, f32), half: f32, cut: f32| {
        let (cx, cy, near) = (x + cx, y + cy, half - cut);
        let outline = path()
            .move_to(cx - near, cy - half)
            .line_to(cx + near, cy - half)
            .quad_to(cx + half, cy - half, cx + half, cy - near)
            .line_to(cx + half, cy + near)
            .quad_to(cx + half, cy + half, cx + near, cy + half)
            .line_to(cx - near, cy + half)
            .quad_to(cx - half, cy + half, cx - half, cy + near)
            .line_to(cx - half, cy - near)
            .quad_to(cx - half, cy - half, cx - near, cy - half)
            .close();
        drawing.stroke_path(outline, LINE, ink)
    };
    drawing = match button {
        WindowButton::Close => {
            let one = line(drawing, [(-3.8, -3.8), (3.8, 3.8)]);
            line(one, [(-3.8, 3.8), (3.8, -3.8)])
        }
        WindowButton::Minimize => line(drawing, [(-4.2, 0.0), (4.2, 0.0)]),
        WindowButton::Maximize if normal => ring(drawing, (0.0, 0.0), 4.5, 1.4),
        WindowButton::Maximize => {
            let front = ring(drawing, (-1.0, -1.0), 3.6, 1.2);
            // The window behind: only what the one in front leaves to see.
            let below = line(front, [(-1.8, 4.2), (2.8, 4.2)]);
            let corner = line(below, [(2.8, 4.2), (4.2, 2.8)]);
            line(corner, [(4.2, 2.8), (4.2, -1.8)])
        }
    };
    drawing.region(region(0, 0.0, 0.0, wide, high, name(id)).role(SemanticRole::Button))
}
