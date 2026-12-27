// SPDX-License-Identifier: MIT OR Apache-2.0
//! The question before a program that is not installed starts (ADR-0045 section 8). A Windows program is not as locked in as
//! others, since it runs in Wine, and the question says so.

use crate::ids;
use alloc::string::String;
use alloc::vec;
use toren_gui::app::{
    Align, App, Element, Key, KeyEvent, Named, Role, Task, Text, WindowSpec, button, column, label,
    row, visible,
};

pub struct Ask {
    /// The file's name.
    name: String,
    for_windows: bool,
    yes: bool,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Answer {
    Start,
    Cancel,
}

impl Ask {
    pub fn new(name: String, for_windows: bool) -> Self {
        Self {
            name,
            for_windows,
            yes: false,
        }
    }

    /// The user wants it to start.
    pub fn yes(&self) -> bool {
        self.yes
    }
}

impl App for Ask {
    type Message = Answer;

    fn title(&self) -> Text {
        Text::id(ids::START_TITLE)
    }

    fn update(&mut self, answer: Answer) -> Task {
        self.yes = answer == Answer::Start;
        Task::Close
    }

    /// Enter does not start it: that key may still be on its way from the menu.
    fn key(&self, event: &KeyEvent) -> Option<Answer> {
        matches!(event.key, Key::Named(Named::Escape)).then_some(Answer::Cancel)
    }

    fn view(&self) -> Element<'_, Answer> {
        let name = visible(&self.name);
        let (walls, folder) = match self.for_windows {
            false => (ids::START_LOCKED, ids::START_FOLDER),
            true => (ids::START_WINDOWS, ids::START_WINDOWS_FOLDER),
        };
        column(vec![
            // A label has one line. One that is too long is cut.
            label(Text::id(ids::START_QUESTION).with("name", name)).align(Align::Start),
            label(Text::id(ids::START_FROM)).align(Align::Start),
            label(Text::id(walls)).align(Align::Start),
            label(Text::id(folder))
                .align(Align::Start)
                .color(Role::TextDim),
            row(vec![
                button(Text::id(ids::CANCEL)).on_press(Answer::Cancel),
                button(Text::id(ids::START))
                    .on_press(Answer::Start)
                    .id("start"),
            ])
            .spacing(8),
        ])
        .padding(12)
        .spacing(8)
    }

    fn window(&self) -> WindowSpec {
        WindowSpec::new(520, 184).min(520, 184).uses_escape()
    }
}
