// SPDX-License-Identifier: MIT OR Apache-2.0
//! The page Language and keyboard: a press saves the choice, and the open windows follow it. The
//! log worker saves it, since this app may not.

use crate::appearance::{Msg as PageMsg, Status, Worker};
use crate::ids;
use alloc::boxed::Box;
use alloc::string::{String, ToString};
use alloc::vec;
use alloc::vec::Vec;
use toren_gui::app::{
    Align, Element, Key, KeyEvent, Layout, Length, Modifiers, Named, Role, Text, TextSize, button,
    label, row,
};
use toren_settings::logs::{Answer, Request};
use toren_settings::{Keymap, Language};

/// Letters in the line for trying the keyboard: the oldest make room.
const TYPED_LETTERS: usize = 20;

#[derive(Clone, Debug)]
pub enum Msg {
    /// The user opened the page.
    Open,
    Language(Language),
    Keymap(Keymap),
    /// Try the keyboard.
    Type(char),
    Erase,
}

pub struct Locale<W> {
    worker: W,
    /// The language and the layout that this window uses now.
    now: Box<dyn Fn() -> (&'static str, Layout)>,
    typed: String,
    /// The request that is running.
    asked: Option<Request>,
    /// The last press meanwhile: done after that, not lost.
    waiting: Option<Request>,
    pub status: Status,
}

impl<W: Worker<Request, Option<Answer>>> Locale<W> {
    pub fn new(worker: W, now: impl Fn() -> (&'static str, Layout) + 'static) -> Self {
        Self {
            worker,
            now: Box::new(now),
            typed: String::new(),
            asked: None,
            waiting: None,
            status: Status::None,
        }
    }

    pub fn busy(&self) -> bool {
        self.asked.is_some()
    }

    fn ask(&mut self, request: Request) {
        if self.busy() {
            self.waiting = Some(request);
        } else {
            self.status = Status::None;
            self.worker.start(request);
            self.asked = Some(request);
        }
    }

    pub fn update(&mut self, message: Msg) {
        match message {
            Msg::Open => {
                self.typed.clear();
                self.status = Status::None;
            }
            Msg::Language(language) => self.ask(Request::Language(language)),
            Msg::Keymap(keymap) => self.ask(Request::Keymap(keymap)),
            Msg::Type(ch) => {
                if self.typed.chars().count() == TYPED_LETTERS {
                    self.typed.remove(0);
                }
                self.typed.push(ch);
            }
            Msg::Erase => {
                self.typed.pop();
            }
        }
    }

    /// Look for the answer to the request that is running.
    pub fn poll(&mut self) {
        if !self.busy() {
            return;
        }
        let Some(answer) = self.worker.answer() else {
            return;
        };
        self.asked = None;
        self.status = match answer {
            // The window itself shows what was chosen.
            Some(Answer::Setting(true)) => Status::None,
            _ => Status::Failed(ids::LANGUAGE_NOT_SAVED, String::new()),
        };
        if let Some(press) = self.waiting.take() {
            self.ask(press);
        }
    }

    pub fn view(&self) -> Vec<Element<'_, PageMsg>> {
        let left = |id| label(Text::id(id)).align(Align::Start);
        // Room for two lines in every language.
        let hint = |id| left(id).color(Role::TextDim).length(Length::Fixed(44));
        let (language, layout) = (self.now)();
        // Each language by its own name, for who cannot read the one in use.
        let languages = [
            ("English", "en", Language::English), // i18n: data (its own name)
            ("Svenska", "sv", Language::Swedish), // i18n: data (its own name)
        ]
        .map(|(name, tag, choice)| {
            button(Text::data(name)) // i18n: data (its own name)
                .on_press(PageMsg::Locale(Msg::Language(choice)))
                .selected(language == tag)
        });
        let layouts = [
            (ids::KEYBOARD_US, Layout::Us, Keymap::Us),
            (ids::KEYBOARD_SWEDISH, Layout::Swedish, Keymap::Swedish),
        ]
        .map(|(id, shown, choice)| {
            button(Text::id(id))
                .on_press(PageMsg::Locale(Msg::Keymap(choice)))
                .selected(layout == shown)
        });
        vec![
            left(ids::LANGUAGE_AND_KEYBOARD).size(TextSize::Title),
            left(ids::LANGUAGE_HINT),
            row(languages.into()).spacing(8),
            left(ids::KEYBOARD_HINT),
            row(layouts.into()).spacing(8),
            label(Text::id(ids::KEYBOARD_TRY).with("text", self.typed.to_string()))
                .align(Align::Start),
            hint(ids::LANGUAGE_KEPT),
            hint(ids::KEYBOARD_PASSWORD),
        ]
    }
}

/// Typing tries the keyboard, whatever has the focus.
pub fn key(event: &KeyEvent) -> Option<Msg> {
    let held = |modifier| event.modifiers.contains(modifier);
    match event.key {
        Key::Named(Named::Backspace) => Some(Msg::Erase),
        _ if held(Modifiers::CONTROL) || held(Modifiers::ALT) => None,
        _ => event.text.filter(|ch| !ch.is_control()).map(Msg::Type),
    }
}
