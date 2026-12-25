// SPDX-License-Identifier: MIT OR Apache-2.0
//! The page Display: how large the desktop is drawn. A press shows the choice at once, and the
//! desktop itself asks whether to keep it, since this app may not. Without an answer it goes back.

use crate::appearance::{Answer, Job, Msg as PageMsg, Status, Worker};
use crate::ids;
use alloc::boxed::Box;
use alloc::string::String;
use alloc::vec;
use alloc::vec::Vec;
use toren_gui::app::{Align, Element, Length, Role, Text, TextSize, button, label, row};
use toren_settings::Scale;

#[derive(Clone, Debug)]
pub enum Msg {
    /// The user opened the page.
    Open,
    /// Look which scale is in use: a trial also ends without a word to this app.
    Tick,
    Try(Scale),
}

pub struct Display<W> {
    worker: W,
    /// `None` without an answer from the settings service.
    read: Box<dyn Fn() -> Option<Scale>>,
    now: Option<Scale>,
    /// A request is running.
    asked: bool,
    /// The last press meanwhile: done after that, not lost.
    waiting: Option<Scale>,
    pub status: Status,
}

impl<W: Worker<Job, Answer>> Display<W> {
    pub fn new(worker: W, read: impl Fn() -> Option<Scale> + 'static) -> Self {
        Self {
            worker,
            read: Box::new(read),
            now: None,
            asked: false,
            waiting: None,
            status: Status::None,
        }
    }

    pub fn busy(&self) -> bool {
        self.asked
    }

    fn ask(&mut self, scale: Scale) {
        if self.asked {
            self.waiting = Some(scale);
        } else {
            self.status = Status::None;
            self.worker.start(Job::Scale(scale));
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
            Msg::Try(scale) => self.ask(scale),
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
            Answer::Scale(true) => Status::None,
            _ => Status::Failed(ids::SCALE_FAILED, String::new()),
        };
        if let Some(press) = self.waiting.take() {
            self.ask(press);
        }
    }

    pub fn view(&self) -> Vec<Element<'_, PageMsg>> {
        let left = |id| label(Text::id(id)).align(Align::Start);
        // Room for two lines in every language.
        let hint = |id| left(id).color(Role::TextDim).length(Length::Fixed(44));
        let choice = |text, scale| {
            button(text)
                .on_press(PageMsg::Display(Msg::Try(scale)))
                .selected(self.now == Some(scale))
        };
        let steps = Scale::STEPS.into_iter().filter_map(Scale::percent);
        let steps = steps.filter_map(|scale| {
            let percent = alloc::format!("{} %", scale.fixed()?);
            // i18n: data (a number and a sign)
            Some(choice(Text::data(percent), scale))
        });
        vec![
            left(ids::DISPLAY).size(TextSize::Title),
            left(ids::SCALE_HINT),
            row(steps.collect()).spacing(8),
            choice(Text::id(ids::SCALE_AUTOMATIC), Scale::AUTO).id("scale-automatic"),
            hint(ids::SCALE_AUTOMATIC_HINT),
            hint(ids::SCALE_TRIAL),
        ]
    }
}
