// SPDX-License-Identifier: MIT OR Apache-2.0
//! The page Display: how large the desktop is drawn, and in how many pixels. A press shows the choice at once, and the
//! desktop itself asks whether to keep it, since this app may not. Without an answer it goes back.

use crate::appearance::{Answer, Job, Msg as PageMsg, Status, Worker};
use crate::ids;
use alloc::boxed::Box;
use alloc::string::String;
use alloc::vec;
use alloc::vec::Vec;
use toren_gui::app::{Align, Element, Length, Role, Text, TextSize, button, label, row};
use toren_settings::{Resolution, Scale, Value};

#[derive(Clone, Debug)]
pub enum Msg {
    /// The user opened the page.
    Open,
    /// Look what is in use: a trial also ends without a word to this app.
    Tick,
    /// A scale or a resolution.
    Try(Value),
    /// How many pixels the screen has.
    Screen(u32, u32),
}

pub struct Display<W> {
    worker: W,
    /// `None` without an answer from the settings service.
    read: Box<dyn Fn() -> Option<(Scale, Resolution)>>,
    now: Option<(Scale, Resolution)>,
    /// A request is running.
    asked: bool,
    /// The last press meanwhile: done after that, not lost.
    waiting: Option<Value>,
    screen: Option<(u32, u32)>,
    pub status: Status,
}

impl<W: Worker<Job, Answer>> Display<W> {
    pub fn new(worker: W, read: impl Fn() -> Option<(Scale, Resolution)> + 'static) -> Self {
        Self {
            worker,
            read: Box::new(read),
            now: None,
            asked: false,
            waiting: None,
            screen: None,
            status: Status::None,
        }
    }

    pub fn busy(&self) -> bool {
        self.asked
    }

    fn ask(&mut self, value: Value) {
        if self.asked {
            self.waiting = Some(value);
        } else {
            self.status = Status::None;
            self.worker.start(Job::Display(value));
            self.asked = true;
        }
    }

    pub fn update(&mut self, message: Msg) {
        match message {
            Msg::Open => {
                self.now = (self.read)();
                self.status = match self.now {
                    Some(_) => Status::None,
                    None => Status::Failed(ids::ERROR_SETTINGS, String::new()),
                };
            }
            Msg::Tick => self.now = (self.read)(),
            Msg::Try(value) => self.ask(value),
            Msg::Screen(width, height) => self.screen = Some((width, height)),
        }
    }

    /// Look for the answer to the request that is running.
    pub fn poll(&mut self) {
        if !self.asked {
            return;
        }
        let Some(answer) = self.worker.answer() else {
            return;
        };
        self.asked = false;
        self.now = (self.read)();
        self.status = match answer {
            // The desktop shows it, and asks.
            Answer::Display(true) => Status::None,
            _ => Status::Failed(ids::DISPLAY_FAILED, String::new()),
        };
        if let Some(press) = self.waiting.take() {
            self.ask(press);
        }
    }

    pub fn view(&self) -> Vec<Element<'_, PageMsg>> {
        let left = |id| label(Text::id(id)).align(Align::Start);
        // Room for two lines in every language.
        let hint = |id| left(id).color(Role::TextDim).length(Length::Fixed(44));
        let choice = |text, value, now| {
            button(text)
                .on_press(PageMsg::Display(Msg::Try(value)))
                .selected(now)
        };
        let now = self.now;
        let scale = |text, scale| {
            let chosen = now.is_some_and(|(now, _)| now == scale);
            choice(text, Value::Scale(scale), chosen)
        };
        let steps = Scale::STEPS.into_iter().filter_map(Scale::percent);
        let steps = steps.filter_map(|step| {
            let percent = alloc::format!("{} %", step.fixed()?);
            // i18n: data (a number and a sign)
            Some(scale(Text::data(percent), step))
        });
        let parts = Resolution::STEPS.into_iter();
        let resolutions = parts.filter_map(|percent| {
            let part = Resolution::percent(percent)?;
            let text = match self.screen {
                Some((width, height)) => {
                    alloc::format!("{} \u{d7} {}", part.of(width), part.of(height))
                }
                None => alloc::format!("{percent} %"),
            };
            let chosen = now.is_some_and(|(_, now)| now == part);
            // i18n: data (numbers and a sign)
            Some(choice(Text::data(text), Value::Resolution(part), chosen))
        });
        vec![
            left(ids::DISPLAY).size(TextSize::Title),
            left(ids::SCALE_HINT),
            row(steps.collect()).spacing(8),
            scale(Text::id(ids::SCALE_AUTOMATIC), Scale::AUTO).id("scale-automatic"),
            hint(ids::SCALE_AUTOMATIC_HINT),
            left(ids::RESOLUTION),
            row(resolutions.collect()).spacing(8),
            hint(ids::RESOLUTION_HINT),
            hint(ids::DISPLAY_TRIAL),
        ]
    }
}
