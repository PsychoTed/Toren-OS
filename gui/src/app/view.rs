// SPDX-License-Identifier: MIT OR Apache-2.0
//! The tree an app's `view` returns (ADR-0033 section 1). Building it is
//! cheap; the toolkit lays it out, paints it and keeps focus across
//! rebuilds by widget identity.

use super::canvas::Canvas;
use super::text::Text;
use super::theme::Role;
use alloc::boxed::Box;
use alloc::vec::Vec;

/// How much space an element takes along its container's main axis.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Length {
    /// Its natural size.
    #[default]
    Shrink,
    /// A share of the space left after the shrinking elements.
    Fill,
    /// Logical pixels.
    Fixed(u32),
}

/// Text alignment inside a label or button.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Align {
    Start,
    #[default]
    Center,
    End,
}

/// Text sizes: steps, not pixel values, so themes and scaling stay in charge.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
#[non_exhaustive]
pub enum TextSize {
    Small,
    #[default]
    Body,
    Title,
    Display,
}

impl TextSize {
    /// Font size and line height in logical pixels.
    pub(crate) fn metrics(self) -> (f32, f32) {
        match self {
            Self::Small => (12.0, 16.0),
            Self::Body => (16.0, 22.0),
            Self::Title => (22.0, 30.0),
            Self::Display => (34.0, 44.0),
        }
    }
}

/// What an element is to assistive technology (our own enum, modelled on
/// AccessKit's roles so an adapter is a mapping).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[non_exhaustive]
pub enum SemanticRole {
    Window,
    Label,
    /// A label whose content changes as the user works (a result line).
    Status,
    Button,
    /// A button that turns an option on or off ([`checkbox`]).
    CheckBox,
    Group,
    /// An app-drawn area ([`canvas`](super::canvas)); its regions follow it.
    Canvas,
    /// One cell of a board or table drawn on a canvas.
    Cell,
    /// A picture.
    Image,
}

#[derive(Debug)]
pub(crate) struct Container<M> {
    pub children: Vec<Element<M>>,
    pub spacing: u32,
}

#[derive(Debug)]
pub(crate) enum Kind<M> {
    Column(Container<M>),
    Row(Container<M>),
    Grid {
        columns: u32,
        inner: Container<M>,
    },
    Label {
        text: Text,
        role: SemanticRole,
    },
    Button {
        text: Text,
        on_press: Option<M>,
        on_secondary: Option<M>,
        selected: bool,
        /// `Some` for a [`checkbox`]: whether it is ticked.
        checked: Option<bool>,
    },
    Canvas(Box<Canvas<M>>),
}

/// One node of a view.
#[derive(Debug)]
pub struct Element<M> {
    pub(crate) kind: Kind<M>,
    pub(crate) id: Option<&'static str>,
    pub(crate) length: Length,
    pub(crate) padding: u32,
    pub(crate) align: Align,
    pub(crate) size: TextSize,
    pub(crate) color: Role,
}

impl<M> Element<M> {
    fn new(kind: Kind<M>, length: Length) -> Self {
        Self {
            kind,
            id: None,
            length,
            padding: 0,
            align: Align::default(),
            size: TextSize::default(),
            color: Role::Text,
        }
    }

    /// A stable identity for an element whose position in the tree changes
    /// between views, so it keeps focus. It is also the name
    /// [`Task::Focus`](super::Task::Focus) uses to move focus to it. Ids
    /// must be unique within one view.
    pub fn id(mut self, id: &'static str) -> Self {
        self.id = Some(id);
        self
    }

    pub fn length(mut self, length: Length) -> Self {
        self.length = length;
        self
    }

    pub fn fill(self) -> Self {
        self.length(Length::Fill)
    }

    pub fn padding(mut self, padding: u32) -> Self {
        self.padding = padding;
        self
    }

    pub fn align(mut self, align: Align) -> Self {
        self.align = align;
        self
    }

    pub fn size(mut self, size: TextSize) -> Self {
        self.size = size;
        self
    }

    /// The text colour role of a label.
    pub fn color(mut self, role: Role) -> Self {
        self.color = role;
        self
    }

    /// Mark a label as a status line (its content changes as the user
    /// works); a screen reader announces it.
    pub fn status(mut self) -> Self {
        if let Kind::Label { role, .. } = &mut self.kind {
            *role = SemanticRole::Status;
        }
        self
    }

    /// The message a button sends when clicked with the primary pointer
    /// button, or pressed with Enter or Space while focused. A button with
    /// neither this nor [`on_secondary_press`](Self::on_secondary_press) is
    /// shown disabled.
    pub fn on_press(mut self, message: M) -> Self {
        if let Kind::Button { on_press, .. } = &mut self.kind {
            *on_press = Some(message);
        }
        self
    }

    /// The message a button sends when clicked with the secondary pointer
    /// button (usually the right one), or when the Menu key or Shift+F10 is
    /// pressed while it has focus. Use it for a second action on the same
    /// thing, such as flagging a cell in a game; the keyboard way must
    /// work too, so do not make it the only way to do something that has
    /// no other key.
    pub fn on_secondary_press(mut self, message: M) -> Self {
        if let Kind::Button { on_secondary, .. } = &mut self.kind {
            *on_secondary = Some(message);
        }
        self
    }

    /// Show a button as the current choice among its siblings (the
    /// selected row of a list): drawn in the accent colour and announced
    /// as selected. Other elements ignore it.
    pub fn selected(mut self, on: bool) -> Self {
        if let Kind::Button { selected, .. } = &mut self.kind {
            *selected = on;
        }
        self
    }

    /// Space between a container's children.
    pub fn spacing(mut self, spacing: u32) -> Self {
        match &mut self.kind {
            Kind::Column(c) | Kind::Row(c) | Kind::Grid { inner: c, .. } => c.spacing = spacing,
            _ => {}
        }
        self
    }
}

/// Children stacked top to bottom, each as wide as the column.
pub fn column<M>(children: Vec<Element<M>>) -> Element<M> {
    Element::new(
        Kind::Column(Container {
            children,
            spacing: 0,
        }),
        Length::Fill,
    )
}

/// Children side by side, sharing the width equally.
pub fn row<M>(children: Vec<Element<M>>) -> Element<M> {
    Element::new(
        Kind::Row(Container {
            children,
            spacing: 0,
        }),
        Length::Shrink,
    )
}

/// Children in equal cells, `columns` per row, filling the space given.
pub fn grid<M>(columns: u32, children: Vec<Element<M>>) -> Element<M> {
    Element::new(
        Kind::Grid {
            columns: columns.max(1),
            inner: Container {
                children,
                spacing: 0,
            },
        },
        Length::Fill,
    )
}

impl<M> From<Canvas<M>> for Element<M> {
    /// A canvas as an element: it fills the room it gets (like a grid);
    /// give it an [`id`](Element::id) so [`Task::Focus`](super::Task::Focus)
    /// can move focus to it.
    fn from(canvas: Canvas<M>) -> Self {
        Element::new(Kind::Canvas(Box::new(canvas)), Length::Fill)
    }
}

pub fn label<M>(text: Text) -> Element<M> {
    Element::new(
        Kind::Label {
            text,
            role: SemanticRole::Label,
        },
        Length::Shrink,
    )
}

pub fn button<M>(text: Text) -> Element<M> {
    let mut element = Element::new(
        Kind::Button {
            text,
            on_press: None,
            on_secondary: None,
            selected: false,
            checked: None,
        },
        Length::Shrink,
    );
    element.padding = 8;
    element
}

/// A box the user ticks to turn an option on or off, with its label: a
/// button drawn with a box in front of the text and announced as a check
/// box with its state. Give it the message that flips the option with
/// [`on_press`](Element::on_press) (a click, or Enter or Space while
/// focused); the app keeps the state and passes it back in `checked`.
pub fn checkbox<M>(text: Text, checked: bool) -> Element<M> {
    let mut element = button(text);
    if let Kind::Button { checked: c, .. } = &mut element.kind {
        *c = Some(checked);
    }
    element.align = Align::Start;
    element
}
