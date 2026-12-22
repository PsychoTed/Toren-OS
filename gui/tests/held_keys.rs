// SPDX-License-Identifier: MIT OR Apache-2.0
//! Held keys and window activity (GUI-116, GUI-112): a release reaches
//! `App::key_release` exactly when its press reached `App::key`; a reset or
//! focus loss releases what the app holds; `App::activity` hears focus and
//! minimize changes.

use toren_gui::Size;
use toren_gui::app::{
    Activity, App, Element, Environment, Key, KeyEvent, Layout, Named, Palette, Task, Text, Ui,
    button, column, scancode,
};

#[derive(Default)]
struct Game {
    left: bool,
    presses: u32,
    releases: u32,
    clicks: u32,
    heard: Vec<Activity>,
}

#[derive(Clone, Debug)]
enum Msg {
    Left(bool),
    Other(bool),
    Click,
    Activity(Activity),
}

impl App for Game {
    type Message = Msg;

    fn title(&self) -> Text {
        Text::data("Game") // i18n: data (test)
    }

    fn update(&mut self, message: Msg) -> Task {
        match message {
            Msg::Left(down) => self.left = down,
            Msg::Other(true) => self.presses += 1,
            Msg::Other(false) => self.releases += 1,
            Msg::Click => self.clicks += 1,
            Msg::Activity(activity) => self.heard.push(activity),
        }
        Task::None
    }

    fn view(&self) -> Element<'_, Msg> {
        column(vec![
            button(Text::data("Go")).on_press(Msg::Click).id("go"), // i18n: data (test)
        ])
    }

    fn key(&self, event: &KeyEvent) -> Option<Msg> {
        assert!(event.pressed);
        Some(match event.key {
            Key::Named(Named::ArrowLeft) => Msg::Left(true),
            _ => Msg::Other(true),
        })
    }

    fn key_release(&self, event: &KeyEvent) -> Option<Msg> {
        assert!(!event.pressed);
        assert_eq!(event.text, None);
        Some(match event.key {
            Key::Named(Named::ArrowLeft) => Msg::Left(false),
            _ => Msg::Other(false),
        })
    }

    fn activity(&self, activity: Activity) -> Option<Msg> {
        Some(Msg::Activity(activity))
    }
}

/// An app that leaves `key_release` and `activity` at their defaults.
struct Typing(u32);

impl App for Typing {
    type Message = ();

    fn title(&self) -> Text {
        Text::data("Typing") // i18n: data (test)
    }

    fn update(&mut self, (): ()) -> Task {
        self.0 += 1;
        Task::None
    }

    fn view(&self) -> Element<'_, ()> {
        column(vec![])
    }

    fn key(&self, _: &KeyEvent) -> Option<()> {
        Some(())
    }
}

fn ui<A: App>(app: A) -> Ui<A> {
    Ui::new(
        app,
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

#[test]
fn a_released_arrow_is_released_in_the_app() {
    let mut ui = ui(Game::default());
    ui.key(scancode::ARROW_LEFT, true);
    assert!(ui.app().left);
    // Typematic repeats are presses; the key stays held.
    ui.key(scancode::ARROW_LEFT, true);
    ui.key(scancode::ARROW_LEFT, true);
    assert!(ui.app().left);
    ui.key(scancode::ARROW_LEFT, false);
    assert!(!ui.app().left);
}

#[test]
fn repeats_add_no_releases() {
    let mut ui = ui(Game::default());
    for _ in 0..3 {
        ui.key(0x1e, true); // A
    }
    ui.key(0x1e, false);
    ui.key(0x1e, false); // a stray second release goes nowhere
    assert_eq!((ui.app().presses, ui.app().releases), (3, 1));
}

#[test]
fn a_release_without_its_press_in_the_app_stays_out() {
    let mut ui = ui(Game::default());
    // Tab moves focus: the toolkit used the press, so not the release.
    ui.key(scancode::TAB, true);
    ui.key(scancode::TAB, false);
    // Enter presses the focused button.
    ui.key(scancode::ENTER, true);
    ui.key(scancode::ENTER, false);
    assert_eq!(ui.app().clicks, 1);
    assert_eq!((ui.app().presses, ui.app().releases), (0, 0));
}

#[test]
fn a_release_follows_its_press_even_after_focus_moves_to_a_widget() {
    let mut ui = ui(Game::default());
    ui.key(scancode::ARROW_LEFT, true);
    ui.key(scancode::TAB, true);
    ui.key(scancode::TAB, false);
    ui.key(scancode::ARROW_LEFT, false);
    assert!(!ui.app().left);
}

#[test]
fn the_reset_releases_every_held_key() {
    let mut ui = ui(Game::default());
    ui.key(scancode::ARROW_LEFT, true);
    ui.key(0x1e, true);
    ui.key(0, false);
    assert!(!ui.app().left);
    assert_eq!(ui.app().releases, 1);
    // The real releases after the reset are not delivered twice.
    ui.key(scancode::ARROW_LEFT, false);
    ui.key(0x1e, false);
    assert_eq!(ui.app().releases, 1);
}

#[test]
fn focus_loss_releases_held_keys_then_tells_the_app() {
    let mut ui = ui(Game::default());
    assert_eq!(ui.activity(), Activity::INITIAL);
    assert!(ui.activity().focused && !ui.activity().minimized);
    ui.key(scancode::ARROW_LEFT, true);
    ui.set_activity(false, false);
    assert!(!ui.app().left);
    assert_eq!(ui.app().heard.len(), 1);
    assert!(!ui.app().heard[0].focused && !ui.app().heard[0].minimized);
    // Unchanged: not repeated.
    ui.set_activity(false, false);
    assert_eq!(ui.app().heard.len(), 1);
    // Minimized windows are never focused.
    ui.set_activity(true, true);
    assert_eq!(ui.activity(), ui.app().heard[1]);
    assert!(!ui.activity().focused && ui.activity().minimized);
    ui.set_activity(true, false);
    assert_eq!(ui.activity(), Activity::INITIAL);
    assert_eq!(ui.app().heard.len(), 3);
}

#[test]
fn press_only_apps_never_see_releases() {
    let mut ui = ui(Typing(0));
    ui.key(0x1e, true);
    ui.key(0x1e, false);
    ui.key(0x1e, true);
    ui.set_activity(false, false);
    assert_eq!(ui.app().0, 2);
}

/// Records the key of every press and release it hears.
#[derive(Default)]
struct Keys(Vec<(Key, bool)>);

impl App for Keys {
    type Message = (Key, bool);

    fn title(&self) -> Text {
        Text::data("Keys") // i18n: data (test)
    }

    fn update(&mut self, heard: (Key, bool)) -> Task {
        self.0.push(heard);
        Task::None
    }

    fn view(&self) -> Element<'_, (Key, bool)> {
        column(vec![])
    }

    fn key(&self, event: &KeyEvent) -> Option<(Key, bool)> {
        Some((event.key, true))
    }

    fn key_release(&self, event: &KeyEvent) -> Option<(Key, bool)> {
        Some((event.key, false))
    }
}

#[test]
fn a_release_carries_the_key_of_its_press_after_num_lock_changes() {
    // GUI-126: keypad 4 is ArrowLeft without Num Lock and '4' with it.
    // Toggling Num Lock while it is held must not turn its release into
    // another key, or an app that matched ArrowLeft keeps it held.
    const NUM_LOCK: u16 = 0x45;
    const KEYPAD_4: u16 = 0x4b;
    let mut ui = ui(Keys::default());
    ui.key(NUM_LOCK, true); // on at start: now off
    ui.key(NUM_LOCK, false);
    ui.key(KEYPAD_4, true);
    ui.key(NUM_LOCK, true); // on again while keypad 4 is held
    ui.key(NUM_LOCK, false);
    ui.key(KEYPAD_4, false);
    let arrow: Vec<_> = ui
        .app()
        .0
        .iter()
        .filter(|(key, _)| *key == Key::Named(Named::ArrowLeft))
        .collect();
    assert_eq!(arrow.len(), 2, "{:?}", ui.app().0);
    assert!(arrow[0].1 && !arrow[1].1);
}
