// SPDX-License-Identifier: MIT OR Apache-2.0
//! Where keys go after a click (GUI-093): a focused button takes Enter,
//! `Task::Focus` and `Task::Unfocus` hand focus back to the app.

use toren_gui::Size;
use toren_gui::app::{
    App, Button, Element, Environment, Key, KeyEvent, Layout, Named, Palette, Pointer, Task, Text,
    Ui, WidgetKey, button, column, scancode,
};

#[derive(Default)]
struct Game {
    marking: bool,
    entered: u32,
    /// What the toggle returns from `update`.
    release: Release,
}

#[derive(Default, Clone, Copy, PartialEq)]
enum Release {
    #[default]
    Keep,
    Unfocus,
    ToOther,
    ToMissing,
}

#[derive(Clone, Debug)]
enum Msg {
    Toggle,
    Enter,
    Other,
}

impl App for Game {
    type Message = Msg;

    fn title(&self) -> Text {
        Text::data("Game") // i18n: data (test)
    }

    fn update(&mut self, message: Msg) -> Task {
        match message {
            Msg::Toggle => {
                self.marking = !self.marking;
                match self.release {
                    Release::Keep => Task::None,
                    Release::Unfocus => Task::Unfocus,
                    Release::ToOther => Task::Focus("other"),
                    Release::ToMissing => Task::Focus("missing"),
                }
            }
            Msg::Enter => {
                self.entered += 1;
                Task::None
            }
            Msg::Other => Task::None,
        }
    }

    fn view(&self) -> Element<'_, Msg> {
        column(vec![
            button(Text::data("Mode")).on_press(Msg::Toggle).id("mode"), // i18n: data (test)
            button(Text::data("Other")).on_press(Msg::Other).id("other"), // i18n: data (test)
        ])
    }

    fn key(&self, event: &KeyEvent) -> Option<Msg> {
        (event.key == Key::Named(Named::Enter)).then_some(Msg::Enter)
    }
}

fn ui(release: Release) -> Ui<Game> {
    Ui::new(
        Game {
            release,
            ..Game::default()
        },
        Environment {
            language: "en",
            translations: &[("en", "")],
            keyboard: Layout::Us,
            palette: Palette::NIGHT,
            fonts: Vec::new(),
        },
        Size {
            width: 200,
            height: 100,
        },
    )
    .unwrap()
}

fn click_mode(ui: &mut Ui<Game>) {
    let (x, y) = ui.semantics()[1].bounds.center();
    ui.pointer(x, y, Pointer::Press(Button::Primary));
    ui.pointer(x, y, Pointer::Release(Button::Primary));
}

fn enter(ui: &mut Ui<Game>) {
    ui.key(scancode::ENTER, true);
    ui.key(scancode::ENTER, false);
}

#[test]
fn a_clicked_button_keeps_focus_and_takes_enter() {
    let mut ui = ui(Release::Keep);
    click_mode(&mut ui);
    assert!(ui.app().marking);
    assert_eq!(ui.focused(), Some(&WidgetKey::Id("mode")));
    enter(&mut ui);
    // Enter pressed the button again; the app never saw it.
    assert!(!ui.app().marking);
    assert_eq!(ui.app().entered, 0);
}

#[test]
fn unfocus_sends_the_next_keys_to_the_app() {
    let mut ui = ui(Release::Unfocus);
    click_mode(&mut ui);
    assert!(ui.app().marking);
    assert_eq!(ui.focused(), None);
    assert!(ui.semantics().iter().all(|n| !n.focused));
    enter(&mut ui);
    assert!(ui.app().marking);
    assert_eq!(ui.app().entered, 1);
}

#[test]
fn focus_moves_to_the_named_element() {
    let mut ui = ui(Release::ToOther);
    click_mode(&mut ui);
    assert_eq!(ui.focused(), Some(&WidgetKey::Id("other")));
    assert!(ui.semantics()[2].focused);
}

#[test]
fn focus_on_an_unknown_id_changes_nothing() {
    let mut ui = ui(Release::ToMissing);
    click_mode(&mut ui);
    assert_eq!(ui.focused(), Some(&WidgetKey::Id("mode")));
}
