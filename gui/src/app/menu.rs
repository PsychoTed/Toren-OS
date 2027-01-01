// SPDX-License-Identifier: MIT OR Apache-2.0
//! Popup menus (ADR-0041 section 1): a menu beside a button or under the
//! pointer, drawn above the rest of the window and kept inside it. The app
//! describes the menu in its view and hears only what was chosen; whether
//! it is open is the toolkit's business.

use super::canvas::Mapping;
use super::layout::{Placed, Rect, WidgetKey};
use super::list::ListState;
use super::text::Text;
use super::view::{Element, SemanticRole, TextSize};
use super::{App, Button, Pointer, SemanticNode, Ui};
use alloc::string::String;
use alloc::vec::Vec;
use toren_keymap::{Key, KeyEvent, Modifiers, Named};

/// Logical pixels: an item, the line between two groups, the room around
/// all items, beside a text, and between a text and its keys.
const ITEM: u32 = 28;
const SEPARATOR: u32 = 9;
const EDGE: u32 = 4;
const PADDING: u32 = 12;
const GAP: u32 = 28;
const NARROWEST: u32 = 120;

/// The items of a popup menu. Attach it with [`Element::popup`],
/// [`Element::context_menu`] or [`List::row_menu`](super::List::row_menu).
///
/// The menu opens inside the window and moves to fit there, but it does not
/// scroll: keep it shorter than the window's least height. While it is open
/// it has the keyboard: the arrows, Home and End move, Enter and Space
/// choose, Esc and Tab close it. A click beside it closes it and does
/// nothing else, but a secondary click there opens the menu of what is under
/// the pointer. It also closes when the window loses focus or changes size,
/// or when the view no longer has it.
///
/// ```
/// # use toren_gui::app::*;
/// # #[derive(Clone)] enum Msg { Open, Rename, Remove }
/// # fn view<'a>(name: String, may_change: bool) -> Element<'a, Msg> {
/// # const OPEN: MsgId = MsgId("open"); const RENAME: MsgId = MsgId("rename");
/// # const REMOVE: MsgId = MsgId("remove"); const F2: MsgId = MsgId("f2");
/// let rename = menu_item(Text::id(RENAME)).keys(Text::id(F2));
/// button(Text::data(name)).on_press(Msg::Open).context_menu(menu(vec![
///     menu_item(Text::id(OPEN)).on_press(Msg::Open),
///     menu_separator(),
///     // Without a message it is dimmed.
///     if may_change { rename.on_press(Msg::Rename) } else { rename },
///     menu_item(Text::id(REMOVE)).on_press(Msg::Remove),
/// ]))
/// # }
/// ```
#[derive(Clone, Debug)]
pub struct Menu<M> {
    items: Vec<MenuItem<M>>,
}

/// One line of a [`Menu`]: [`menu_item`] or [`menu_separator`].
#[derive(Clone, Debug)]
pub struct MenuItem<M> {
    /// `None` for a separator.
    text: Option<Text>,
    keys: Option<Text>,
    on_press: Option<M>,
}

/// A popup menu with these items, from the top.
pub fn menu<M>(items: Vec<MenuItem<M>>) -> Menu<M> {
    Menu { items }
}

/// A command in a menu. It is disabled until it has a message
/// ([`MenuItem::on_press`]).
pub fn menu_item<M>(text: Text) -> MenuItem<M> {
    MenuItem {
        text: Some(text),
        keys: None,
        on_press: None,
    }
}

/// A line between two groups of commands.
pub fn menu_separator<M>() -> MenuItem<M> {
    MenuItem {
        text: None,
        keys: None,
        on_press: None,
    }
}

impl<M> MenuItem<M> {
    /// Sent when the user chooses the item, after the menu closed.
    pub fn on_press(mut self, message: M) -> Self {
        self.on_press = Some(message);
        self
    }

    /// The shortcut that does the same, shown at the end of the line. Only a
    /// text: the app acts on the keys themselves in [`App::key`].
    pub fn keys(mut self, keys: Text) -> Self {
        self.keys = Some(keys);
        self
    }
}

/// The menus of one element.
#[derive(Debug)]
pub(crate) struct Menus<M> {
    pub popup: Option<Menu<M>>,
    pub context: Option<Menu<M>>,
}

impl<M> Default for Menus<M> {
    fn default() -> Self {
        Self {
            popup: None,
            context: None,
        }
    }
}

impl<M> Menus<M> {
    pub fn any(&self) -> bool {
        self.popup.is_some() || self.context.is_some()
    }
}

impl<M> Element<'_, M> {
    /// A menu that a press on this button opens below it, with the pointer
    /// or with Enter or Space. The button needs no `on_press` of its own; if
    /// it has one, that is sent first.
    pub fn popup(mut self, menu: Menu<M>) -> Self {
        self.menus.popup = Some(menu);
        self
    }

    /// A menu that a secondary click on this element opens at the pointer,
    /// and the Menu key or Shift+F10 while it has focus. For a button, a
    /// canvas and a [`list`](super::list()), where it is the menu of the
    /// empty part below the rows, and of the rows too unless they have
    /// [their own](super::List::row_menu). A message for the secondary click
    /// (`on_secondary_press` and the like) is sent first.
    ///
    /// A user with one button and no keyboard at hand cannot open it: offer
    /// the same commands in a button's [`popup`](Self::popup).
    pub fn context_menu(mut self, menu: Menu<M>) -> Self {
        self.menus.context = Some(menu);
        self
    }
}

/// Which of an element's menus.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Which {
    Popup,
    Context,
    Row,
}

/// The menu that is open.
#[derive(Debug)]
pub(crate) struct Open {
    owner: WidgetKey,
    which: Which,
    /// What it opened beside: a widget, a row, or the pointer.
    anchor: Rect,
    /// The selected row of a list: a menu of a row closes when another is
    /// selected, or it would act on that one.
    row: Option<usize>,
    /// The item that Enter would choose.
    active: Option<usize>,
    /// The pointer was pressed on this item. The release that ends the
    /// click that opened the menu chooses nothing.
    armed: Option<usize>,
    pub rect: Rect,
    pub lines: Vec<Line>,
}

/// An item as it is shown.
#[derive(Debug)]
pub(crate) struct Line {
    pub rect: Rect,
    pub text: String,
    pub keys: String,
    pub enabled: bool,
    pub separator: bool,
}

impl Line {
    /// Where its texts are.
    pub fn inner(&self) -> Rect {
        Rect {
            x: self.rect.x + PADDING,
            width: self.rect.width.saturating_sub(2 * PADDING),
            ..self.rect
        }
    }
}

impl Open {
    pub fn is_active(&self, line: usize) -> bool {
        self.active == Some(line)
    }

    fn enabled_at(&self, x: i32, y: i32) -> Option<usize> {
        self.lines
            .iter()
            .position(|line| line.enabled && line.rect.contains(x, y))
    }

    /// The next enabled item from the active one, past the end to the start.
    fn step(&self, backwards: bool) -> Option<usize> {
        let count = self.lines.len();
        let start = match (self.active, backwards) {
            (Some(at), _) => at,
            (None, false) => count - 1,
            (None, true) => 0,
        };
        (1..=count)
            .map(|by| match backwards {
                false => (start + by) % count,
                true => (start + count - by) % count,
            })
            .find(|&at| self.lines[at].enabled)
    }

    fn end(&self, last: bool) -> Option<usize> {
        match last {
            false => self.lines.iter().position(|line| line.enabled),
            true => self.lines.iter().rposition(|line| line.enabled),
        }
    }
}

/// Below `anchor` from its left edge, or above it, or from its right edge,
/// whichever fits; and inside `window` in any case.
fn beside(anchor: Rect, width: u32, height: u32, window: Rect) -> Rect {
    let (width, height) = (width.min(window.width), height.min(window.height));
    let right = anchor.x.saturating_add(anchor.width);
    let bottom = anchor.y.saturating_add(anchor.height);
    let x = if anchor.x.saturating_add(width) <= window.width {
        anchor.x
    } else {
        right.saturating_sub(width)
    };
    let y = if bottom.saturating_add(height) <= window.height || anchor.y < height {
        bottom
    } else {
        anchor.y - height
    };
    Rect {
        x: x.min(window.width - width),
        y: y.min(window.height - height),
        width,
        height,
    }
}

fn menu_of<M>(placed: &Placed<M>, which: Which) -> Option<&Menu<M>> {
    let menu = match which {
        Which::Popup => placed.menus.popup.as_ref(),
        Which::Context => placed.menus.context.as_ref(),
        Which::Row => row_menu(placed),
    };
    menu.filter(|menu| !menu.items.is_empty())
}

fn row_menu<M>(placed: &Placed<M>) -> Option<&Menu<M>> {
    let state: &ListState<M> = &placed.list()?.state;
    state.selected?;
    state.menu.as_ref()
}

impl<A: App> Ui<A> {
    /// Whether the widget has a menu for this button.
    pub(super) fn has_menu(&self, key: &WidgetKey, button: Button) -> bool {
        let which = match button {
            Button::Primary => Which::Popup,
            Button::Secondary => Which::Context,
            Button::Middle => return false,
        };
        self.placed(key)
            .is_some_and(|placed| menu_of(placed, which).is_some())
    }

    /// Open the menu that a click on a widget asks for, if it has one: at
    /// the logical point `at`, or beside the widget for the keyboard.
    pub(super) fn click_menu(&mut self, key: &WidgetKey, button: Button, at: Option<(i32, i32)>) {
        let Some(placed) = self.placed(key) else {
            return;
        };
        // Beside the part of a drawing that has the focus, not beside all of it.
        let part = placed.canvas().and_then(|canvas| {
            let region = canvas.find(self.region?)?;
            Some(Mapping::new(canvas, placed.rect).to_pixels(region.area, placed.rect))
        });
        let rect = part.map_or(placed.rect, |part| Rect {
            x: part.x + placed.rect.x,
            y: part.y + placed.rect.y,
            ..part
        });
        match button {
            Button::Primary => self.open_menu(key, Which::Popup, rect, at.is_none()),
            Button::Secondary => {
                self.open_menu(key, Which::Context, at.map_or(rect, point), at.is_none())
            }
            Button::Middle => {}
        }
    }

    /// Open the menu of a list: of its selected row if `row`, else of the
    /// empty part. `at` as for [`Ui::click_menu`].
    pub(super) fn list_menu(&mut self, key: &WidgetKey, row: bool, at: Option<(i32, i32)>) {
        let selected = |ui: &Self| {
            let list = ui.placed(key)?.list()?;
            list.state.selected.filter(|_| row)
        };
        if at.is_none()
            && let Some(row) = selected(self)
            && let Some(list) = self.placed(key).and_then(Placed::list)
            && !list.view.rows().contains(&row)
        {
            self.scroll(key, row);
        }
        let Some(placed) = self.placed(key) else {
            return;
        };
        let place = selected(self).and_then(|row| placed.list()?.view.row_rect(placed.rect, row));
        let which = match row && row_menu(placed).is_some() {
            true => Which::Row,
            false => Which::Context,
        };
        let top = Rect {
            height: 0,
            ..placed.rect
        };
        let anchor = at.map_or(place.unwrap_or(top), point);
        self.open_menu(key, which, anchor, at.is_none());
    }

    fn open_menu(&mut self, key: &WidgetKey, which: Which, anchor: Rect, keyboard: bool) {
        let Some(placed) = self.placed(key) else {
            return;
        };
        if menu_of(placed, which).is_none() {
            return;
        }
        let row = placed.list().and_then(|list| list.state.selected);
        self.set_focus(Some(key.clone()));
        self.armed = None;
        self.armed_region = None;
        self.scrolling = None;
        self.clicked = None;
        self.menu = Some(Open {
            owner: key.clone(),
            which,
            anchor,
            row,
            active: None,
            armed: None,
            rect: Rect::default(),
            lines: Vec::new(),
        });
        self.arrange_menu();
        if keyboard && let Some(open) = &mut self.menu {
            open.active = open.end(false);
        }
        self.dirty = true;
    }

    pub(super) fn close_menu(&mut self) {
        self.dirty |= self.menu.take().is_some();
    }

    /// Bring the open menu up to date with the view, or close it when what
    /// it was for is gone.
    pub(super) fn arrange_menu(&mut self) {
        let Some(mut open) = self.menu.take() else {
            return;
        };
        let window = self.logical();
        let Some(placed) = self.placed.iter().find(|p| p.key == open.owner) else {
            return;
        };
        let Some(menu) = menu_of(placed, open.which) else {
            return;
        };
        if open.which == Which::Row && placed.list().and_then(|l| l.state.selected) != open.row {
            return;
        }
        open.lines.clear();
        let (mut texts, mut keys, mut height) = (0, 0, 2 * EDGE);
        for item in &menu.items {
            let resolve = |text: &Option<Text>| {
                let text = text.as_ref().map(|text| text.resolve(&self.localizer));
                text.unwrap_or_default()
            };
            let line = Line {
                rect: Rect {
                    x: 0,
                    y: height - EDGE,
                    width: 0,
                    height: match item.text {
                        Some(_) => ITEM,
                        None => SEPARATOR,
                    },
                },
                text: resolve(&item.text),
                keys: resolve(&item.keys),
                enabled: item.text.is_some() && item.on_press.is_some(),
                separator: item.text.is_none(),
            };
            let metrics = TextSize::Body.metrics();
            texts = self.text.width(&line.text, metrics, false).max(texts);
            keys = self.text.width(&line.keys, metrics, false).max(keys);
            height += line.rect.height;
            open.lines.push(line);
        }
        let gap = if keys > 0 { GAP } else { 0 };
        let width = (texts + gap + keys + 2 * PADDING).max(NARROWEST) + 2 * EDGE;
        open.rect = beside(open.anchor, width, height, window);
        for line in &mut open.lines {
            line.rect.x = open.rect.x + EDGE;
            line.rect.y += open.rect.y;
            line.rect.width = open.rect.width.saturating_sub(2 * EDGE);
        }
        let enabled = |at: &usize| open.lines.get(*at).is_some_and(|line| line.enabled);
        open.active = open.active.filter(enabled);
        open.armed = open.armed.filter(enabled);
        self.menu = Some(open);
    }

    /// A key while a menu is open: nothing else hears it. True if it closed
    /// the menu.
    pub(super) fn menu_key(&mut self, event: &KeyEvent) -> bool {
        let Some(open) = &mut self.menu else {
            return false;
        };
        let plain = !event.modifiers.contains(Modifiers::CONTROL)
            && !event.modifiers.contains(Modifiers::ALT);
        let active = match event.key {
            Key::Named(Named::Escape) => {
                self.close_menu();
                return true;
            }
            _ if !plain => return false,
            Key::Named(Named::Tab) => {
                self.close_menu();
                return true;
            }
            Key::Named(Named::Enter) | Key::Character(' ') => {
                let Some(item) = open.active else {
                    return false;
                };
                self.choose(item);
                return true;
            }
            Key::Named(Named::ArrowDown) => open.step(false),
            Key::Named(Named::ArrowUp) => open.step(true),
            Key::Named(Named::Home) => open.end(false),
            Key::Named(Named::End) => open.end(true),
            _ => return false,
        };
        self.dirty |= active != open.active;
        open.active = active;
        false
    }

    /// A pointer event at a logical point while a menu is open. False if it
    /// is for what lies under the menu.
    pub(super) fn menu_pointer(&mut self, x: i32, y: i32, event: Pointer) -> bool {
        let Some(open) = &mut self.menu else {
            return false;
        };
        let inside = open.rect.contains(x, y);
        let over = open.enabled_at(x, y);
        match event {
            Pointer::Press(button) if !inside => {
                self.close_menu();
                return button != Button::Secondary;
            }
            Pointer::Press(Button::Primary | Button::Secondary) => open.armed = over,
            Pointer::Release(Button::Primary | Button::Secondary) => {
                if let Some(item) = open.armed.take()
                    && over == Some(item)
                {
                    self.choose(item);
                    return true;
                }
            }
            Pointer::Motion => {}
            Pointer::Leave | Pointer::Cancel => {
                open.armed = None;
                self.dirty |= open.active.take().is_some();
                return true;
            }
            Pointer::Press(_) | Pointer::Release(_) | Pointer::Wheel(_) => return true,
        }
        // Beside the menu, the item that the keyboard went to stays.
        if inside && over != open.active {
            open.active = over;
            self.dirty = true;
        }
        true
    }

    fn choose(&mut self, item: usize) {
        let message = self.menu.as_ref().and_then(|open| {
            let menu = menu_of(self.placed(&open.owner)?, open.which)?;
            menu.items.get(item)?.on_press.clone()
        });
        self.close_menu();
        if let Some(message) = message {
            self.send(message);
        }
    }

    /// The menu and its items, after everything else in the window.
    pub(super) fn menu_semantics(&self, nodes: &mut Vec<SemanticNode>) {
        let Some(open) = &self.menu else {
            return;
        };
        let owner = self.placed.iter().position(|p| p.key == open.owner);
        let node = |role, name: &str, focused, disabled, bounds| SemanticNode {
            role,
            name: name.into(),
            focused,
            disabled,
            selected: false,
            checked: None,
            position: None,
            bounds,
        };
        nodes.push(node(
            SemanticRole::Menu,
            owner.map_or("", |at| &self.texts[at]),
            open.active.is_none(),
            false,
            open.rect,
        ));
        for (at, line) in open.lines.iter().enumerate() {
            if !line.separator {
                nodes.push(node(
                    SemanticRole::MenuItem,
                    &line.text,
                    open.is_active(at),
                    !line.enabled,
                    line.rect,
                ));
            }
        }
    }
}

/// The pointer, as something to open a menu beside.
fn point((x, y): (i32, i32)) -> Rect {
    Rect {
        x: x.max(0) as u32,
        y: y.max(0) as u32,
        width: 0,
        height: 0,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_menu_opens_beside_its_anchor_and_stays_in_the_window() {
        let rect = |x, y, width, height| Rect {
            x,
            y,
            width,
            height,
        };
        let window = rect(0, 0, 400, 300);
        let open = |anchor| beside(anchor, 100, 80, window);
        assert_eq!(open(rect(10, 20, 60, 30)), rect(10, 50, 100, 80));
        // Too low: above. Too far right: from the right edge.
        assert_eq!(open(rect(10, 250, 60, 30)), rect(10, 170, 100, 80));
        assert_eq!(open(rect(330, 20, 60, 30)), rect(290, 50, 100, 80));
        // The pointer in the corner, and beyond it.
        assert_eq!(open(rect(399, 299, 0, 0)), rect(299, 219, 100, 80));
        assert_eq!(open(rect(900, 900, 0, 0)), rect(300, 220, 100, 80));
        // No room on either side, and a window smaller than the menu.
        assert_eq!(open(rect(0, 40, 10, 240)), rect(0, 220, 100, 80));
        assert_eq!(
            beside(rect(5, 5, 9, 9), 100, 80, rect(0, 0, 50, 40)),
            rect(0, 0, 50, 40)
        );
    }
}
