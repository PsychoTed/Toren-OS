// SPDX-License-Identifier: MIT OR Apache-2.0
//! The question when an installed app tries to reach the home network for the first time (ADR-0053). What it tried waits for the
//! answer meanwhile.

use crate::ids;
use alloc::string::String;
use alloc::vec;
use toren_gui::app::{
    Align, App, Element, Key, KeyEvent, Named, Role, Task, Text, WindowSpec, button, column, label,
    row, visible,
};

pub struct AskHome {
    /// The app's name.
    name: String,
    answer: Option<bool>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Answer {
    Allow,
    Deny,
    /// The app is asked about again the next time that it is started.
    Later,
}

impl AskHome {
    pub fn new(name: String) -> Self {
        Self { name, answer: None }
    }

    /// Whether the app may, if the user has said so.
    pub fn answer(&self) -> Option<bool> {
        self.answer
    }
}

impl App for AskHome {
    type Message = Answer;

    fn title(&self) -> Text {
        Text::id(ids::HOME_TITLE)
    }

    fn update(&mut self, answer: Answer) -> Task {
        self.answer = match answer {
            Answer::Allow => Some(true),
            Answer::Deny => Some(false),
            Answer::Later => None,
        };
        Task::Close
    }

    /// Enter does not answer: the window comes while the user may be typing in the app.
    fn key(&self, event: &KeyEvent) -> Option<Answer> {
        matches!(event.key, Key::Named(Named::Escape)).then_some(Answer::Later)
    }

    fn view(&self) -> Element<'_, Answer> {
        let name = visible(&self.name);
        column(vec![
            // One sentence. A long name leaves the rest of it whole.
            label(Text::id(ids::HOME_APP).with("name", name)).align(Align::Start),
            label(Text::id(ids::HOME_QUESTION)).align(Align::Start),
            label(Text::id(ids::HOME_WHAT)).align(Align::Start),
            label(Text::id(ids::HOME_LATER))
                .align(Align::Start)
                .color(Role::TextDim),
            row(vec![
                button(Text::id(ids::HOME_DENY))
                    .on_press(Answer::Deny)
                    .id("deny"),
                button(Text::id(ids::HOME_ALLOW))
                    .on_press(Answer::Allow)
                    .id("allow"),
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
