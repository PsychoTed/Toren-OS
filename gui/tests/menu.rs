// SPDX-License-Identifier: MIT OR Apache-2.0
//! Popup menus (ADR-0041 section 1): under the pointer, beside a button and
//! from the keyboard; what is chosen, what closes them, how they are drawn.

use std::time::Duration;
use toren_gui::Size;
use toren_gui::app::{
    Activity, App, Button, Element, Environment, KeyEvent, Layout, Length, Palette, Pointer, Rect,
    SemanticNode, SemanticRole, Task, Text, Ui, button, canvas, column, label, list, menu,
    menu_item, menu_separator, scancode,
};

const MENU: u16 = scancode::CONTEXT_MENU;
const ENTER: u16 = scancode::ENTER;

#[derive(Clone, Debug, PartialEq, Eq)]
enum Msg {
    Select(usize),
    Activate(usize),
    Rename,
    Remove,
    Paste,
    About,
    Key,
    /// The window got the focus: the folder is empty by then.
    Emptied,
}

struct Files {
    rows: usize,
    selected: Option<usize>,
    may_remove: bool,
    heard: Vec<Msg>,
}

impl App for Files {
    type Message = Msg;

    fn title(&self) -> Text {
        Text::data("Files") // i18n: data (test)
    }

    fn update(&mut self, message: Msg) -> Task {
        match message {
            Msg::Select(row) => self.selected = Some(row),
            Msg::Emptied => (self.rows, self.selected) = (0, None),
            _ => {}
        }
        self.heard.push(message);
        Task::None
    }

    fn key(&self, _: &KeyEvent) -> Option<Msg> {
        Some(Msg::Key)
    }

    fn activity(&self, activity: Activity) -> Option<Msg> {
        activity.focused.then_some(Msg::Emptied)
    }

    fn view(&self) -> Element<'_, Msg> {
        let text = |text: &str| Text::data(text.to_string()); // i18n: data (test)
        let remove = menu_item(text("Delete")).keys(text("Del"));
        let mut files = list(self.rows, move |index| {
            label(text(&format!("file {index}")))
        })
        .row_height(20)
        .name(text("Folder"))
        .selected(self.selected)
        .on_select(Msg::Select)
        .on_activate(Msg::Activate);
        if self.selected.is_some() {
            files = files.row_menu(menu(vec![
                menu_item(text("Rename"))
                    .keys(text("F2"))
                    .on_press(Msg::Rename),
                menu_separator(),
                if self.may_remove {
                    remove.on_press(Msg::Remove)
                } else {
                    remove
                },
                menu_item(text("About")).on_press(Msg::About),
            ]));
        }
        let paste = || menu(vec![menu_item(text("Paste")).on_press(Msg::Paste)]);
        column(vec![
            button(text("Menu"))
                .popup(paste())
                .length(Length::Fixed(30)),
            Element::from(canvas(10.0, 10.0))
                .context_menu(paste())
                .length(Length::Fixed(20)),
            Element::from(files).context_menu(paste()).id("files"),
        ])
    }
}

const SIZE: Size = Size {
    width: 300,
    height: 250,
};

fn ui(rows: usize) -> Ui<Files> {
    show(Files {
        rows,
        selected: None,
        may_remove: true,
        heard: Vec::new(),
    })
}

fn show(files: Files) -> Ui<Files> {
    let environment = Environment {
        language: "en",
        translations: &[("en", "")],
        keyboard: Layout::Us,
        palette: Palette::NIGHT,
        fonts: Vec::new(),
    };
    let mut ui = Ui::new(files, environment, SIZE).unwrap();
    ui.tick(Duration::ZERO);
    ui
}

fn tap(ui: &mut Ui<Files>, code: u16) {
    ui.key(code, true);
    ui.key(code, false);
}

fn click(ui: &mut Ui<Files>, (x, y): (i32, i32), button: Button) {
    let (x, y) = ui.to_buffer(x, y);
    ui.pointer(x, y, Pointer::Motion);
    ui.pointer(x, y, Pointer::Press(button));
    ui.pointer(x, y, Pointer::Release(button));
}

fn node(ui: &Ui<Files>, role: SemanticRole, name: &str) -> SemanticNode {
    let mut nodes = ui.semantics().into_iter();
    nodes
        .find(|n| n.role == role && n.name == name)
        .unwrap_or_else(|| panic!("no {role:?} {name}"))
}

/// The items of the open menu; empty when none is open.
fn items(ui: &Ui<Files>) -> Vec<String> {
    let nodes = ui.semantics().into_iter();
    nodes
        .filter(|n| n.role == SemanticRole::MenuItem)
        .map(|n| n.name)
        .collect()
}

fn active(ui: &Ui<Files>) -> Option<String> {
    let mut focused = ui.semantics().into_iter().filter(|n| n.focused);
    let node = focused.next()?;
    assert!(focused.next().is_none(), "one thing has the focus");
    (node.role == SemanticRole::MenuItem).then_some(node.name)
}

fn row(ui: &Ui<Files>, name: &str) -> (i32, i32) {
    node(ui, SemanticRole::ListItem, name).bounds.center()
}

fn heard(ui: &Ui<Files>, wanted: &[Msg]) {
    assert_eq!(ui.app().heard, wanted);
}

#[test]
fn a_secondary_click_selects_the_row_and_opens_its_menu_at_the_pointer() {
    let mut ui = ui(3);
    let at = row(&ui, "file 1");
    click(&mut ui, at, Button::Secondary);
    heard(&ui, &[Msg::Select(1)]);
    assert_eq!(items(&ui), ["Rename", "Delete", "About"]);
    let open = node(&ui, SemanticRole::Menu, "Folder");
    assert_eq!((open.bounds.x as i32, open.bounds.y as i32), at);
    assert!(open.focused, "no item is chosen by itself");
    let rename = node(&ui, SemanticRole::MenuItem, "Rename").bounds.center();
    click(&mut ui, rename, Button::Primary);
    heard(&ui, &[Msg::Select(1), Msg::Rename]);
    assert!(items(&ui).is_empty());
    assert!(node(&ui, SemanticRole::ListItem, "file 1").focused);
}

#[test]
fn the_empty_part_has_a_menu_of_its_own() {
    let mut ui = ui(3);
    click(&mut ui, (100, 240), Button::Secondary);
    assert_eq!(items(&ui), ["Paste"]);
    // Kept inside the window.
    let open = node(&ui, SemanticRole::Menu, "Folder").bounds;
    assert!(open.y + open.height <= 250);
    let paste = node(&ui, SemanticRole::MenuItem, "Paste").bounds.center();
    click(&mut ui, paste, Button::Secondary);
    heard(&ui, &[Msg::Paste]);
}

#[test]
fn a_button_opens_its_menu_below_it() {
    let mut ui = ui(3);
    let menu = node(&ui, SemanticRole::Button, "Menu");
    assert!(!menu.disabled);
    click(&mut ui, menu.bounds.center(), Button::Primary);
    let open = node(&ui, SemanticRole::Menu, "Menu").bounds;
    assert_eq!(open.y, menu.bounds.y + menu.bounds.height);
    // The same press again closes it.
    click(&mut ui, menu.bounds.center(), Button::Primary);
    assert!(items(&ui).is_empty());
    click(&mut ui, menu.bounds.center(), Button::Secondary);
    assert!(items(&ui).is_empty(), "it has no menu for this button");
    // With the keyboard: Tab to it, Enter, and the first item is ready.
    tap(&mut ui, scancode::TAB);
    while !node(&ui, SemanticRole::Button, "Menu").focused {
        tap(&mut ui, scancode::TAB);
    }
    tap(&mut ui, ENTER);
    assert_eq!(active(&ui).as_deref(), Some("Paste"));
    tap(&mut ui, ENTER);
    heard(&ui, &[Msg::Paste]);
}

#[test]
fn a_canvas_has_a_menu_too() {
    let mut ui = ui(3);
    click(&mut ui, (150, 40), Button::Secondary);
    assert_eq!(items(&ui), ["Paste"]);
}

#[test]
fn the_keyboard_opens_moves_and_chooses() {
    let mut ui = ui(3);
    let at = row(&ui, "file 0");
    click(&mut ui, at, Button::Primary);
    ui.key(scancode::LEFT_SHIFT, true);
    tap(&mut ui, scancode::F10);
    ui.key(scancode::LEFT_SHIFT, false);
    assert_eq!(active(&ui).as_deref(), Some("Rename"));
    let row = node(&ui, SemanticRole::ListItem, "file 0").bounds;
    let open = node(&ui, SemanticRole::Menu, "Folder").bounds;
    assert_eq!(open.y, row.y + row.height);
    let names: Vec<_> = [
        scancode::ARROW_DOWN,
        scancode::ARROW_DOWN,
        scancode::ARROW_DOWN,
        scancode::ARROW_UP,
        scancode::HOME,
        scancode::END,
    ]
    .map(|code| {
        tap(&mut ui, code);
        active(&ui).unwrap()
    })
    .into();
    assert_eq!(
        names,
        ["Delete", "About", "Rename", "About", "Rename", "About"]
    );
    // Other keys reach neither the app nor the list.
    tap(&mut ui, 0x1e);
    tap(&mut ui, scancode::ESCAPE);
    assert!(items(&ui).is_empty());
    tap(&mut ui, MENU);
    assert_eq!(items(&ui).len(), 3);
    tap(&mut ui, scancode::TAB);
    assert!(items(&ui).is_empty());
    // The Shift key itself, before the menu was there.
    heard(&ui, &[Msg::Select(0), Msg::Key]);
}

#[test]
fn a_held_enter_opens_or_chooses_once() {
    let mut ui = ui(3);
    let at = row(&ui, "file 0");
    click(&mut ui, at, Button::Primary);
    tap(&mut ui, MENU);
    for _ in 0..5 {
        ui.key(ENTER, true);
    }
    ui.key(ENTER, false);
    heard(&ui, &[Msg::Select(0), Msg::Rename]);
    tap(&mut ui, ENTER);
    heard(&ui, &[Msg::Select(0), Msg::Rename, Msg::Activate(0)]);
}

#[test]
fn a_disabled_item_is_passed_over() {
    let mut ui = show(Files {
        may_remove: false,
        selected: Some(2),
        ..ui(3).into_app()
    });
    tap(&mut ui, scancode::TAB);
    while !node(&ui, SemanticRole::ListItem, "file 2").focused {
        tap(&mut ui, scancode::TAB);
    }
    tap(&mut ui, MENU);
    let delete = node(&ui, SemanticRole::MenuItem, "Delete");
    assert!(delete.disabled);
    tap(&mut ui, scancode::ARROW_DOWN);
    assert_eq!(active(&ui).as_deref(), Some("About"));
    click(&mut ui, delete.bounds.center(), Button::Primary);
    assert_eq!(items(&ui).len(), 3, "it stays open");
    heard(&ui, &[]);
}

#[test]
fn a_click_beside_a_menu_only_closes_it() {
    let mut ui = ui(3);
    let at = row(&ui, "file 0");
    click(&mut ui, at, Button::Secondary);
    let other = (10, row(&ui, "file 2").1);
    click(&mut ui, other, Button::Primary);
    assert!(items(&ui).is_empty());
    heard(&ui, &[Msg::Select(0)]);
    // A secondary click goes on to what is there.
    click(&mut ui, at, Button::Secondary);
    click(&mut ui, other, Button::Secondary);
    assert_eq!(items(&ui).len(), 3);
    heard(&ui, &[Msg::Select(0), Msg::Select(0), Msg::Select(2)]);
    // A press on an item that is let go beside it chooses nothing.
    let (x, y) = node(&ui, SemanticRole::MenuItem, "Rename").bounds.center();
    ui.pointer(x, y, Pointer::Press(Button::Primary));
    ui.pointer(5, 5, Pointer::Release(Button::Primary));
    assert_eq!(items(&ui).len(), 3);
    assert_eq!(ui.app().heard.len(), 3);
}

#[test]
fn it_closes_when_what_it_is_for_is_gone() {
    let mut ui = ui(3);
    let at = row(&ui, "file 0");
    for close in [
        |ui: &mut Ui<Files>| ui.resize(Size { width: 200, ..SIZE }),
        |ui: &mut Ui<Files>| ui.set_scale(125),
        |ui: &mut Ui<Files>| ui.set_activity(false, true),
        // The row is gone.
        |ui: &mut Ui<Files>| ui.set_activity(true, false),
    ] {
        click(&mut ui, at, Button::Secondary);
        assert_eq!(items(&ui).len(), 3);
        close(&mut ui);
        assert!(items(&ui).is_empty());
        ui.set_scale(100);
        ui.resize(SIZE);
    }
}

#[test]
fn a_menu_is_repainted_like_a_whole_frame() {
    for scale in [100, 125, 200] {
        let size = Size {
            width: SIZE.width * scale / 100,
            height: SIZE.height * scale / 100,
        };
        let mut ui = ui(3);
        ui.resize(size);
        ui.set_scale(scale as u32);
        let mut frame = vec![[0; 4]; size.width * size.height];
        ui.paint(&mut frame);
        let closed = frame.clone();
        let mut same = |ui: &mut Ui<Files>| -> Rect {
            let changed = ui.repaint(&mut frame).unwrap_or_default();
            let mut whole = vec![[0; 4]; frame.len()];
            ui.paint(&mut whole);
            assert!(frame == whole, "at {scale} %");
            changed
        };
        let menu = node(&ui, SemanticRole::Button, "Menu").bounds;
        click(&mut ui, menu.center(), Button::Primary);
        same(&mut ui);
        let paste = node(&ui, SemanticRole::MenuItem, "Paste").bounds;
        let (x, y) = ui.to_buffer(paste.center().0, paste.center().1);
        ui.pointer(x, y, Pointer::Motion);
        let changed = same(&mut ui);
        assert!(changed.width > 0 && changed.height <= paste.height * scale as u32 / 100 + 1);
        tap(&mut ui, scancode::ESCAPE);
        // Only the focus on the button is new.
        same(&mut ui);
        let below = (menu.y + menu.height) as usize * scale / 100 * size.width;
        assert!(frame[below..] == closed[below..]);
    }
}
