// SPDX-License-Identifier: MIT OR Apache-2.0
//! Turn a view into a flat list of placed widgets. Containers stretch their
//! children across the cross axis; along the main axis a child takes its
//! natural size, a fixed size, or a share of what is left (`Fill`).

use super::canvas::{Canvas, canvas, path};
use super::list::{PlacedList, Positions};
use super::menu::Menus;
use super::text::Text;
use super::theme::Role;
use super::view::{Align, Element, Kind, Length, SemanticRole, TextSize, label};
use alloc::boxed::Box;
use alloc::string::String;
use alloc::vec::Vec;

/// A rectangle in **logical pixels** (ADR-0033 section 8): what a widget
/// occupies at 100 % scale, whatever the output scale is. Layout, hit
/// tests and [`SemanticNode::bounds`](super::SemanticNode::bounds) use it.
/// Only the window buffer and [`Ui::pointer`](super::Ui::pointer) are in
/// physical (buffer) pixels; [`Ui::to_buffer`](super::Ui::to_buffer)
/// converts a logical point for it.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Rect {
    pub x: u32,
    pub y: u32,
    pub width: u32,
    pub height: u32,
}

impl Rect {
    /// The middle point, rounded down (a point inside unless empty).
    pub fn center(&self) -> (i32, i32) {
        let half = |start: u32, length: u32| (u64::from(start) + u64::from(length) / 2) as i32;
        (half(self.x, self.width), half(self.y, self.height))
    }

    /// Whether the point (in the same units) is inside.
    pub fn contains(&self, x: i32, y: i32) -> bool {
        let (x, y) = (i64::from(x), i64::from(y));
        x >= i64::from(self.x)
            && y >= i64::from(self.y)
            && x < i64::from(self.x) + i64::from(self.width)
            && y < i64::from(self.y) + i64::from(self.height)
    }

    fn inset(self, by: u32) -> Self {
        let twice = by.saturating_mul(2);
        Self {
            x: self.x.saturating_add(by),
            y: self.y.saturating_add(by),
            width: self.width.saturating_sub(twice),
            height: self.height.saturating_sub(twice),
        }
    }
}

/// A widget's identity across views: its explicit id, or its path of child
/// indices from the root.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum WidgetKey {
    Id(&'static str),
    Path(Vec<u16>),
}

#[derive(Debug)]
pub(crate) enum Widget<M> {
    Label {
        role: SemanticRole,
    },
    Button {
        on_press: Option<M>,
        on_secondary: Option<M>,
        selected: bool,
        checked: Option<bool>,
        /// Its text is the first of two lines ([`first_line`]); a label and a
        /// canvas after it are the second line and the arrow.
        detail: bool,
    },
    Canvas(Box<Canvas<M>>),
    List(PlacedList<M>),
    /// Only the face of an [`Element::panel`], before what is on it.
    Panel,
}

/// One placed label, button, canvas or list.
#[derive(Debug)]
pub(crate) struct Placed<M> {
    pub key: WidgetKey,
    pub rect: Rect,
    pub widget: Widget<M>,
    pub text: Text,
    pub align: Align,
    pub size: TextSize,
    pub color: Role,
    pub padding: u32,
    pub truncate: bool,
    pub bold: bool,
    /// Without a face of its own ([`Element::flat`]).
    pub flat: bool,
    /// Part of this row of the list before it: shown, but no input.
    pub row: Option<usize>,
    /// In the title bar or on a panel: a canvas stands on what is behind it.
    pub clear: bool,
    pub menus: Menus<M>,
}

impl<M> Placed<M> {
    pub fn focusable(&self) -> bool {
        if self.row.is_some() {
            return false;
        }
        match &self.widget {
            Widget::Button {
                on_press,
                on_secondary,
                ..
            } => on_press.is_some() || on_secondary.is_some() || self.menus.any(),
            Widget::Canvas(canvas) => canvas.interactive() || self.menus.any(),
            Widget::List(_) => true,
            Widget::Label { .. } | Widget::Panel => false,
        }
    }

    pub fn canvas(&self) -> Option<&Canvas<M>> {
        match &self.widget {
            Widget::Canvas(canvas) => Some(canvas),
            _ => None,
        }
    }

    pub fn list(&self) -> Option<&PlacedList<M>> {
        match &self.widget {
            Widget::List(list) => Some(list),
            _ => None,
        }
    }
}

fn line_height(size: TextSize) -> u32 {
    size.metrics().1 as u32
}

/// The place of the arrow after a button with a second line.
const ARROW: u32 = 20;

/// Where the text of a button with a second line is; the second line is below it.
pub(crate) fn first_line(rect: Rect, padding: u32, size: TextSize) -> Rect {
    let line = line_height(size);
    let free = rect
        .height
        .saturating_sub(line + line_height(TextSize::Small));
    Rect {
        x: rect.x.saturating_add(padding),
        y: rect.y.saturating_add(free / 2),
        width: rect.width.saturating_sub(padding.saturating_mul(2) + ARROW),
        height: line.min(rect.height),
    }
}

/// An arrow that points on.
fn arrow<M>() -> Canvas<M> {
    let tip = path()
        .move_to(8.0, 5.0)
        .line_to(13.0, 10.0)
        .line_to(8.0, 15.0);
    canvas(20.0, 20.0).stroke_path(tip, 1.8, Role::TextDim)
}

/// The natural extent of an element along one axis (`vertical` true for
/// height). Widths of text are not measured: rows share their width.
fn natural<M>(element: &Element<'_, M>, vertical: bool) -> u32 {
    let pad = element.padding.saturating_mul(2);
    let inner = match &element.kind {
        Kind::Button {
            detail: Some(_), ..
        } if vertical => line_height(element.size) + line_height(TextSize::Small),
        Kind::Label { .. } | Kind::Button { .. } => {
            if vertical {
                line_height(element.size)
            } else {
                0
            }
        }
        Kind::Canvas(canvas) => {
            let units = if vertical {
                canvas.height
            } else {
                canvas.width
            };
            // Whole logical pixels, rounded up; NaN and huge values clamp.
            let pixels = units as u32;
            pixels.saturating_add(u32::from((pixels as f32) < units))
        }
        Kind::List(list) => {
            if vertical {
                list.state.row_height
            } else {
                0
            }
        }
        Kind::Column(c) => {
            let gaps = c
                .spacing
                .saturating_mul(c.children.len().saturating_sub(1) as u32);
            if vertical {
                c.children
                    .iter()
                    .map(|e| main_size(e, true))
                    .fold(gaps, u32::saturating_add)
            } else {
                c.children
                    .iter()
                    .map(|e| natural(e, false))
                    .max()
                    .unwrap_or(0)
            }
        }
        Kind::Row(c) => {
            if vertical {
                c.children
                    .iter()
                    .map(|e| natural(e, true))
                    .max()
                    .unwrap_or(0)
            } else {
                0
            }
        }
        Kind::Grid { columns, inner } => {
            let rows = (inner.children.len() as u32).div_ceil(*columns);
            let cell = inner
                .children
                .iter()
                .map(|e| natural(e, vertical))
                .max()
                .unwrap_or(0);
            let count = if vertical { rows } else { *columns };
            cell.saturating_mul(count)
                .saturating_add(inner.spacing.saturating_mul(count.saturating_sub(1)))
        }
    };
    inner.saturating_add(pad)
}

fn main_size<M>(element: &Element<'_, M>, vertical: bool) -> u32 {
    match element.length {
        Length::Fixed(n) => n,
        Length::Shrink | Length::Fill => natural(element, vertical),
    }
}

/// Sizes along the main axis for `children` in `available` pixels.
fn distribute<M>(
    children: &[Element<'_, M>],
    available: u32,
    spacing: u32,
    vertical: bool,
) -> Vec<u32> {
    let gaps = spacing.saturating_mul(children.len().saturating_sub(1) as u32);
    let fills = children.iter().filter(|c| c.length == Length::Fill).count() as u32;
    let used: u32 = children
        .iter()
        .filter(|c| c.length != Length::Fill)
        .map(|c| main_size(c, vertical))
        .fold(gaps, u32::saturating_add);
    let left = available.saturating_sub(used);
    let mut extra = left.checked_rem(fills).unwrap_or(0);
    children
        .iter()
        .map(|c| match c.length {
            Length::Fill => {
                // The remainder goes to the first fills, one pixel each.
                let bonus = u32::from(extra > 0);
                extra = extra.saturating_sub(1);
                left / fills + bonus
            }
            _ => main_size(c, vertical),
        })
        .collect()
}

/// Place a view in `area`; `positions` knows how far its lists are scrolled.
pub(crate) fn place<M>(
    root: Element<'_, M>,
    area: Rect,
    positions: &mut Positions,
) -> Vec<Placed<M>> {
    let mut placing = Placing {
        path: Vec::new(),
        out: Vec::new(),
        row: None,
        panel: false,
        positions,
    };
    placing.positions.begin();
    place_into(root, area, &mut placing);
    placing.positions.end();
    placing.out
}

/// Place a part of the title bar, after what is in `out`. A list there is
/// always at its top.
pub(crate) fn place_bar<M>(root: Element<'_, M>, area: Rect, out: &mut Vec<Placed<M>>) {
    let mut placing = Placing {
        // No path of the view starts like this.
        path: Vec::from([u16::MAX]),
        out: core::mem::take(out),
        row: None,
        panel: false,
        positions: &mut Positions::default(),
    };
    place_into(root, area, &mut placing);
    *out = placing.out;
}

struct Placing<'p, M> {
    path: Vec<u16>,
    out: Vec<Placed<M>>,
    /// The list row being placed.
    row: Option<usize>,
    /// Inside an [`Element::panel`].
    panel: bool,
    positions: &'p mut Positions,
}

fn place_into<M>(element: Element<'_, M>, rect: Rect, placing: &mut Placing<'_, M>) {
    let key = match element.id {
        Some(id) => WidgetKey::Id(id),
        None => WidgetKey::Path(placing.path.clone()),
    };
    let inner = rect.inset(element.padding);
    let row = placing.row;
    let outside = placing.panel;
    if element.panel {
        placing.panel = true;
        placing.out.push(Placed {
            key: key.clone(),
            rect,
            widget: Widget::Panel,
            text: Text::data(String::new()),
            align: element.align,
            size: element.size,
            color: element.color,
            padding: 0,
            truncate: false,
            bold: false,
            flat: false,
            row,
            clear: true,
            menus: Menus::default(),
        });
    }
    let truncate = element.truncate || row.is_some();
    match element.kind {
        Kind::Column(c) => {
            let sizes = distribute(&c.children, inner.height, c.spacing, true);
            let mut y = inner.y;
            let rects = sizes
                .iter()
                .map(|&h| {
                    let r = Rect {
                        x: inner.x,
                        y,
                        width: inner.width,
                        height: h,
                    };
                    y = y.saturating_add(h).saturating_add(c.spacing);
                    r
                })
                .collect();
            place_children(c.children, rects, placing);
        }
        Kind::Row(c) => {
            let widths = share_width(&c.children, inner.width, c.spacing);
            let mut x = inner.x;
            let rects = widths
                .iter()
                .map(|&width| {
                    let r = Rect {
                        x,
                        y: inner.y,
                        width,
                        height: inner.height,
                    };
                    x = x.saturating_add(width).saturating_add(c.spacing);
                    r
                })
                .collect();
            place_children(c.children, rects, placing);
        }
        Kind::Grid { columns, inner: c } => {
            let count = c.children.len() as u32;
            let rows = count.div_ceil(columns).max(1);
            let width = inner
                .width
                .saturating_sub(c.spacing.saturating_mul(columns - 1))
                / columns;
            let height = inner
                .height
                .saturating_sub(c.spacing.saturating_mul(rows - 1))
                / rows;
            let rects = (0..count)
                .map(|i| Rect {
                    x: inner.x.saturating_add(
                        (i % columns).saturating_mul(width.saturating_add(c.spacing)),
                    ),
                    y: inner.y.saturating_add(
                        (i / columns).saturating_mul(height.saturating_add(c.spacing)),
                    ),
                    width,
                    height,
                })
                .collect();
            place_children(c.children, rects, placing);
        }
        Kind::Label { text, role } => placing.out.push(Placed {
            key,
            rect,
            widget: Widget::Label { role },
            text,
            align: element.align,
            size: element.size,
            color: element.color,
            padding: element.padding,
            truncate,
            bold: element.bold,
            flat: element.flat,
            row,
            clear: placing.panel,
            menus: element.menus,
        }),
        Kind::Canvas(canvas) => placing.out.push(Placed {
            key,
            rect: inner,
            text: canvas
                .name
                .clone()
                .unwrap_or_else(|| Text::data(String::new())),
            widget: Widget::Canvas(canvas),
            align: element.align,
            size: element.size,
            color: element.color,
            padding: 0,
            truncate,
            bold: element.bold,
            flat: element.flat,
            row,
            clear: placing.panel,
            menus: element.menus,
        }),
        // A list in a list row is left out.
        Kind::List(_) if row.is_some() => {}
        Kind::List(list) => {
            let list = *list;
            let view = placing
                .positions
                .view(&key, &list.state, list.count, inner.height);
            placing.out.push(Placed {
                key,
                rect: inner,
                text: list.name.unwrap_or_else(|| Text::data(String::new())),
                widget: Widget::List(PlacedList {
                    state: list.state,
                    view,
                }),
                align: element.align,
                size: element.size,
                color: element.color,
                padding: 0,
                truncate,
                bold: element.bold,
                flat: element.flat,
                row,
                clear: placing.panel,
                menus: element.menus,
            });
            for (index, at) in view.rows().enumerate() {
                let Some(rect) = view.row_rect(inner, at) else {
                    break;
                };
                placing.row = Some(at);
                placing.path.push(index.min(usize::from(u16::MAX)) as u16);
                place_into((list.row)(at), rect, placing);
                placing.path.pop();
            }
            placing.row = None;
        }
        Kind::Button {
            text,
            on_press,
            on_secondary,
            selected,
            checked,
            detail,
        } => {
            placing.out.push(Placed {
                key,
                rect,
                widget: Widget::Button {
                    on_press,
                    on_secondary,
                    selected,
                    checked,
                    detail: detail.is_some(),
                },
                text,
                align: element.align,
                size: element.size,
                color: element.color,
                padding: element.padding,
                truncate,
                bold: element.bold,
                flat: element.flat,
                row,
                clear: placing.panel,
                menus: element.menus,
            });
            if let Some(detail) = detail {
                let first = first_line(rect, element.padding, element.size);
                let below = Rect {
                    y: first.y.saturating_add(first.height),
                    height: line_height(TextSize::Small),
                    ..first
                };
                let end = Rect {
                    x: first.x.saturating_add(first.width),
                    y: rect.y.saturating_add(rect.height.saturating_sub(ARROW) / 2),
                    width: ARROW,
                    height: ARROW,
                };
                let detail = label(detail)
                    .size(TextSize::Small)
                    .color(Role::TextDim)
                    .align(Align::Start)
                    .truncate();
                // The arrow stands on the button.
                placing.panel = true;
                let parts = Vec::from([detail, Element::from(arrow())]);
                place_children(parts, Vec::from([below, end]), placing);
            }
        }
    }
    placing.panel = outside;
}

fn place_children<M>(
    children: Vec<Element<'_, M>>,
    rects: Vec<Rect>,
    placing: &mut Placing<'_, M>,
) {
    for (index, (child, rect)) in children.into_iter().zip(rects).enumerate() {
        placing.path.push(index.min(usize::from(u16::MAX)) as u16);
        place_into(child, rect, placing);
        placing.path.pop();
    }
}

/// The widths of a row's children: the fixed ones as asked, the others
/// equal shares of what is left. Fixed ones that do not fit shrink alike, so
/// that nothing lands outside the row.
fn share_width<M>(children: &[Element<'_, M>], available: u32, spacing: u32) -> Vec<u32> {
    let fixed = |c: &Element<'_, M>| match c.length {
        Length::Fixed(n) => Some(n),
        _ => None,
    };
    let gaps = spacing.saturating_mul(children.len().saturating_sub(1) as u32);
    let used = children
        .iter()
        .filter_map(fixed)
        .fold(gaps, u32::saturating_add);
    let sharing = children.iter().filter(|c| fixed(c).is_none()).count() as u32;
    let share = available
        .saturating_sub(used)
        .checked_div(sharing)
        .unwrap_or(0);
    let room = u64::from(available.saturating_sub(gaps));
    let wanted = u64::from(used.saturating_sub(gaps));
    let fit = |n: u32| match wanted > room {
        true => (u64::from(n) * room / wanted) as u32,
        false => n,
    };
    children
        .iter()
        .map(|c| fixed(c).map_or(share, fit))
        .collect()
}
