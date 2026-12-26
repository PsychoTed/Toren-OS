// SPDX-License-Identifier: MIT OR Apache-2.0
//! A list whose rows are built on demand (ADR-0041 section 2).

use super::layout::{Rect, WidgetKey};
use super::menu::Menu;
use super::text::Text;
use super::view::Element;
use alloc::boxed::Box;
use alloc::vec::Vec;
use core::fmt;

/// The room a [`list`] keeps free at its right edge for the scroll bar, in
/// logical pixels, also while everything fits. A heading above the list
/// lines up with the columns when it ends this much earlier.
pub const SCROLL_BAR: u32 = 12;

/// Rows one wheel step scrolls.
pub(crate) const WHEEL_ROWS: usize = 3;

type RowMessage<M> = Box<dyn Fn(usize) -> M>;

/// A scrolling list of rows of one height. Only the rows in view are
/// built, so a list may have any number of them.
///
/// ```
/// use toren_gui::app::{App, Align, Element, List, Task, Text, label, list};
///
/// struct Names { names: Vec<String>, chosen: Option<usize>, opened: Option<usize> }
///
/// #[derive(Clone)]
/// enum Msg { Choose(usize), Open(usize) }
///
/// impl App for Names {
///     type Message = Msg;
///     fn title(&self) -> Text { Text::data("Names") } // i18n: data (example)
///
///     fn update(&mut self, message: Msg) -> Task {
///         match message {
///             Msg::Choose(row) => self.chosen = Some(row),
///             Msg::Open(row) => self.opened = Some(row),
///         }
///         Task::None
///     }
///
///     fn view(&self) -> Element<'_, Msg> {
///         list(self.names.len(), |row| {
///             label(Text::data(self.names[row].as_str())).align(Align::Start)
///         })
///         .selected(self.chosen)
///         .on_select(Msg::Choose)
///         .on_activate(Msg::Open)
///         .into()
///     }
/// }
/// ```
///
/// # What the toolkit does
///
/// The wheel, the scroll bar and the keys scroll by whole rows; the app
/// hears nothing of it. The position belongs to the widget's identity (its
/// place in the tree or its [`Element::id`]): an app that puts other
/// content in the same list goes back to its top with
/// [`Task::ScrollTo`](super::Task::ScrollTo).
///
/// The selection is the app's state. A press on a row, and the arrows,
/// Page Up, Page Down, Home and End while the list has focus, send
/// [`on_select`](List::on_select) with the wanted row; the app keeps it and
/// passes it back in [`selected`](List::selected). When that changes, the
/// list scrolls to show it. A double click or Enter sends
/// [`on_activate`](List::on_activate); the secondary button, the Menu key
/// or Shift+F10 [`on_secondary`](List::on_secondary), after the row was
/// selected.
///
/// # Rows
///
/// A row is anything that shows something: a [`label`](super::label), or a
/// [`row`](super::row()) of labels and canvases. Children of a fixed
/// [`Length`](super::Length) make columns. Widgets inside a row take no input
/// of their own, and a list in a row is left out. Text that is too long for
/// its place ends in "…". A screen reader hears each row as one item, with
/// the texts of its labels and its place in the whole list.
pub struct List<'a, M> {
    pub(crate) count: usize,
    pub(crate) row: Box<dyn Fn(usize) -> Element<'a, M> + 'a>,
    pub(crate) name: Option<Text>,
    pub(crate) state: ListState<M>,
}

/// What stays of a list once its rows are placed.
pub(crate) struct ListState<M> {
    /// Logical pixels.
    pub row_height: u32,
    pub selected: Option<usize>,
    pub on_select: Option<RowMessage<M>>,
    pub on_activate: Option<RowMessage<M>>,
    pub on_secondary: Option<RowMessage<M>>,
    /// The menu of the selected row.
    pub menu: Option<Menu<M>>,
}

/// A list of `count` rows; `row` builds one of them when it comes into view.
pub fn list<'a, M>(count: usize, row: impl Fn(usize) -> Element<'a, M> + 'a) -> List<'a, M> {
    List {
        count,
        row: Box::new(row),
        name: None,
        state: ListState {
            row_height: 28,
            selected: None,
            on_select: None,
            on_activate: None,
            on_secondary: None,
            menu: None,
        },
    }
}

impl<M> List<'_, M> {
    /// The height of every row in logical pixels (28 unless set).
    pub fn row_height(mut self, height: u32) -> Self {
        self.state.row_height = height.max(1);
        self
    }

    /// The list's own name in the semantic tree ("Files").
    pub fn name(mut self, name: Text) -> Self {
        self.name = Some(name);
        self
    }

    /// The selected row. One past the end counts as none.
    pub fn selected(mut self, row: Option<usize>) -> Self {
        self.state.selected = row.filter(|row| *row < self.count);
        self
    }

    /// The user chose a row, with the pointer or the keyboard.
    pub fn on_select(mut self, message: impl Fn(usize) -> M + 'static) -> Self {
        self.state.on_select = Some(Box::new(message));
        self
    }

    /// The user opened a row: a double click, or Enter on the selected one.
    pub fn on_activate(mut self, message: impl Fn(usize) -> M + 'static) -> Self {
        self.state.on_activate = Some(Box::new(message));
        self
    }

    /// A press of the secondary button on a row, or the Menu key or
    /// Shift+F10 on the selected one.
    pub fn on_secondary(mut self, message: impl Fn(usize) -> M + 'static) -> Self {
        self.state.on_secondary = Some(Box::new(message));
        self
    }

    /// The menu of a row: a secondary click selects the row (`on_select`)
    /// and opens this at the pointer; the Menu key and Shift+F10 open it at
    /// the selected row. It is described for the row that is selected, so an
    /// app that keeps no selection cannot have one. The part of the list
    /// below the rows has [`Element::context_menu`].
    pub fn row_menu(mut self, menu: Menu<M>) -> Self {
        self.state.menu = Some(menu);
        self
    }
}

impl<M> fmt::Debug for List<'_, M> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("List")
            .field("count", &self.count)
            .field("state", &self.state)
            .finish_non_exhaustive()
    }
}

impl<M> fmt::Debug for ListState<M> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("ListState")
            .field("row_height", &self.row_height)
            .field("selected", &self.selected)
            .finish_non_exhaustive()
    }
}

/// A list in the window: which rows it shows.
#[derive(Debug)]
pub(crate) struct PlacedList<M> {
    pub state: ListState<M>,
    pub view: View,
}

/// The rows of a list that are in view. Logical pixels.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct View {
    pub count: usize,
    pub first: usize,
    /// Whole rows that fit, at least one.
    pub fits: usize,
    pub row_height: u32,
}

impl View {
    /// The rows in view.
    pub fn rows(&self) -> core::ops::Range<usize> {
        self.first..self.count.min(self.first.saturating_add(self.fits))
    }

    /// Where `row` is in the list `rect`, if it is in view.
    pub fn row_rect(&self, rect: Rect, row: usize) -> Option<Rect> {
        if !self.rows().contains(&row) {
            return None;
        }
        let top = (row - self.first) as u32 * self.row_height;
        Some(Rect {
            x: rect.x,
            y: rect.y.saturating_add(top),
            width: rect.width.saturating_sub(SCROLL_BAR),
            height: self.row_height.min(rect.height.saturating_sub(top)),
        })
    }

    /// The row at a point of the list, if there is one.
    pub fn row_at(&self, rect: Rect, x: i32, y: i32) -> Option<usize> {
        let row = self
            .first
            .checked_add(usize::try_from(y - rect.y as i32).ok()? / self.row_height as usize)?;
        self.row_rect(rect, row)
            .is_some_and(|r| r.contains(x, y))
            .then_some(row)
    }

    fn last_first(&self) -> usize {
        self.count.saturating_sub(self.fits)
    }

    /// The scroll bar's handle; `None` while every row fits.
    pub fn handle(&self, rect: Rect) -> Option<Rect> {
        if self.last_first() == 0 {
            return None;
        }
        let share = u64::from(rect.height) * self.fits as u64 / self.count as u64;
        let height = (share as u32).max(24).min(rect.height);
        let free = u64::from(rect.height - height);
        let top = free * self.first as u64 / self.last_first() as u64;
        Some(Rect {
            x: rect
                .x
                .saturating_add(rect.width.saturating_sub(SCROLL_BAR - 3)),
            y: rect.y + top as u32,
            width: (SCROLL_BAR - 4).min(rect.width),
            height,
        })
    }

    /// The first row to show when the handle's top is dragged to `top`,
    /// counted from the top of the list.
    pub fn dragged(&self, rect: Rect, top: i32) -> usize {
        let Some(handle) = self.handle(rect) else {
            return 0;
        };
        let free = u64::from(rect.height - handle.height).max(1);
        let top = (top.max(0) as u64).min(free);
        ((top * self.last_first() as u64 + free / 2) / free) as usize
    }
}

/// Where each list of the window is scrolled to, across views.
#[derive(Default)]
pub(crate) struct Positions(Vec<Position>);

struct Position {
    key: WidgetKey,
    first: usize,
    /// The selection it was last scrolled for.
    selected: Option<usize>,
    seen: bool,
}

impl Positions {
    /// Before a new view is placed.
    pub fn begin(&mut self) {
        for position in &mut self.0 {
            position.seen = false;
        }
    }

    /// After it: lists that are gone lose their position.
    pub fn end(&mut self) {
        self.0.retain(|position| position.seen);
    }

    /// The rows the list `key` shows in `height` pixels, with a changed
    /// selection in view.
    pub fn view<M>(
        &mut self,
        key: &WidgetKey,
        state: &ListState<M>,
        count: usize,
        height: u32,
    ) -> View {
        let index = match self.0.iter().position(|p| p.key == *key) {
            Some(index) => index,
            None => {
                self.0.push(Position {
                    key: key.clone(),
                    first: 0,
                    selected: None,
                    seen: false,
                });
                self.0.len() - 1
            }
        };
        let position = &mut self.0[index];
        position.seen = true;
        let mut view = View {
            count,
            first: position.first,
            fits: (height / state.row_height).max(1) as usize,
            row_height: state.row_height,
        };
        if state.selected != position.selected {
            position.selected = state.selected;
            if let Some(row) = state.selected {
                let lowest = row.saturating_sub(view.fits - 1);
                view.first = view.first.clamp(lowest, row);
            }
        }
        view.first = view.first.min(view.last_first());
        position.first = view.first;
        view
    }

    /// Show `first` at the top, as far as the list goes (the next
    /// [`Positions::view`] limits it).
    pub fn set(&mut self, key: &WidgetKey, first: usize) {
        if let Some(position) = self.0.iter_mut().find(|p| p.key == *key) {
            position.first = first;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const RECT: Rect = Rect {
        x: 10,
        y: 20,
        width: 200,
        height: 105,
    };

    fn view(count: usize, first: usize) -> View {
        View {
            count,
            first,
            fits: 5,
            row_height: 20,
        }
    }

    #[test]
    fn a_point_finds_its_row() {
        let v = view(100, 40);
        assert_eq!(v.row_at(RECT, 10, 20), Some(40));
        assert_eq!(v.row_at(RECT, 10, 119), Some(44));
        // Below the last whole row, above the list, on the scroll bar.
        assert_eq!(v.row_at(RECT, 10, 121), None);
        assert_eq!(v.row_at(RECT, 10, 19), None);
        assert_eq!(v.row_at(RECT, 199, 30), None);
        assert_eq!(view(2, 0).row_at(RECT, 10, 60), None);
    }

    #[test]
    fn the_handle_reaches_both_ends_and_drags_back_to_every_row() {
        assert_eq!(view(5, 0).handle(RECT), None);
        for count in [6, 30, 50] {
            let last = count - 5;
            assert_eq!(view(count, 0).handle(RECT).unwrap().y, 20);
            let end = view(count, last).handle(RECT).unwrap();
            assert_eq!(end.y + end.height, 125);
            for first in 0..=last {
                let v = view(count, first);
                let top = v.handle(RECT).unwrap().y as i32 - 20;
                assert!(v.dragged(RECT, top).abs_diff(first) <= 1, "{count} {first}");
            }
            assert_eq!(view(count, 0).dragged(RECT, 9999), last);
            assert_eq!(view(count, 0).dragged(RECT, -5), 0);
        }
        // No overflow however long the list.
        let huge = view(usize::MAX / 1024, 1 << 40);
        assert!(huge.handle(RECT).is_some());
    }
}
