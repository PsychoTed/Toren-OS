// SPDX-License-Identifier: MIT OR Apache-2.0
//! Turn a view into a flat list of placed widgets. Containers stretch their
//! children across the cross axis; along the main axis a child takes its
//! natural size, a fixed size, or a share of what is left (`Fill`).

use super::canvas::Canvas;
use super::text::Text;
use super::theme::Role;
use super::view::{Align, Element, Kind, Length, SemanticRole, TextSize};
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
    },
    Canvas(Box<Canvas<M>>),
}

/// One placed label, button or canvas.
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
}

impl<M> Placed<M> {
    pub fn focusable(&self) -> bool {
        match &self.widget {
            Widget::Button {
                on_press,
                on_secondary,
                ..
            } => on_press.is_some() || on_secondary.is_some(),
            Widget::Canvas(canvas) => canvas.interactive(),
            Widget::Label { .. } => false,
        }
    }

    pub fn canvas(&self) -> Option<&Canvas<M>> {
        match &self.widget {
            Widget::Canvas(canvas) => Some(canvas),
            _ => None,
        }
    }
}

fn line_height(size: TextSize) -> u32 {
    size.metrics().1 as u32
}

/// The natural extent of an element along one axis (`vertical` true for
/// height). Widths of text are not measured: rows share their width.
fn natural<M>(element: &Element<M>, vertical: bool) -> u32 {
    let pad = element.padding.saturating_mul(2);
    let inner = match &element.kind {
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

fn main_size<M>(element: &Element<M>, vertical: bool) -> u32 {
    match element.length {
        Length::Fixed(n) => n,
        Length::Shrink | Length::Fill => natural(element, vertical),
    }
}

/// Sizes along the main axis for `children` in `available` pixels.
fn distribute<M>(
    children: &[Element<M>],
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

pub(crate) fn place<M>(root: Element<M>, area: Rect) -> Vec<Placed<M>> {
    let mut out = Vec::new();
    let mut path = Vec::new();
    place_into(root, area, &mut path, &mut out);
    out
}

fn place_into<M>(element: Element<M>, rect: Rect, path: &mut Vec<u16>, out: &mut Vec<Placed<M>>) {
    let key = match element.id {
        Some(id) => WidgetKey::Id(id),
        None => WidgetKey::Path(path.clone()),
    };
    let inner = rect.inset(element.padding);
    let mut children = |kids: Vec<Element<M>>, rects: Vec<Rect>, out: &mut Vec<Placed<M>>| {
        for (index, (child, rect)) in kids.into_iter().zip(rects).enumerate() {
            path.push(index.min(usize::from(u16::MAX)) as u16);
            place_into(child, rect, path, out);
            path.pop();
        }
    };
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
            children(c.children, rects, out);
        }
        Kind::Row(c) => {
            let count = c.children.len() as u32;
            let gaps = c.spacing.saturating_mul(count.saturating_sub(1));
            let width = inner
                .width
                .saturating_sub(gaps)
                .checked_div(count)
                .unwrap_or(0);
            let rects = (0..count)
                .map(|i| Rect {
                    x: inner
                        .x
                        .saturating_add(i.saturating_mul(width.saturating_add(c.spacing))),
                    y: inner.y,
                    width,
                    height: inner.height,
                })
                .collect();
            children(c.children, rects, out);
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
            children(c.children, rects, out);
        }
        Kind::Label { text, role } => out.push(Placed {
            key,
            rect,
            widget: Widget::Label { role },
            text,
            align: element.align,
            size: element.size,
            color: element.color,
            padding: element.padding,
        }),
        Kind::Canvas(canvas) => out.push(Placed {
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
        }),
        Kind::Button {
            text,
            on_press,
            on_secondary,
            selected,
            checked,
        } => out.push(Placed {
            key,
            rect,
            widget: Widget::Button {
                on_press,
                on_secondary,
                selected,
                checked,
            },
            text,
            align: element.align,
            size: element.size,
            color: element.color,
            padding: element.padding,
        }),
    }
}
