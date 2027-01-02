// SPDX-License-Identifier: MIT OR Apache-2.0
//! The page Updates: whether Toren looks for a newer version by itself (ADR-0058 section 8). The log worker saves the
//! choice, since this app may not.

use crate::appearance::{Msg as PageMsg, Status, Worker};
use crate::ids;
use alloc::boxed::Box;
use alloc::string::String;
use alloc::vec;
use alloc::vec::Vec;
use toren_gui::app::{Align, Element, Length, Role, Text, checkbox, label};
use toren_settings::logs::{Answer, Request};

#[derive(Clone, Debug)]
pub enum Msg {
    /// The user opened the page.
    Open,
    Check(bool),
}

pub struct Updates<W> {
    worker: W,
    /// What the settings service says.
    read: Box<dyn Fn() -> Option<bool>>,
    /// Whether this Toren has a key for the notices of new versions. Without one it asks nobody.
    has_key: bool,
    on: Option<bool>,
    is_busy: bool,
    pub status: Status,
}

impl<W: Worker<Request, Option<Answer>>> Updates<W> {
    pub fn new(worker: W, has_key: bool, read: impl Fn() -> Option<bool> + 'static) -> Self {
        Self {
            worker,
            read: Box::new(read),
            has_key,
            on: None,
            is_busy: false,
            status: Status::None,
        }
    }

    pub fn busy(&self) -> bool {
        self.is_busy
    }

    fn look(&mut self) {
        self.on = (self.read)();
        self.status = match self.on {
            Some(_) => Status::None,
            None => Status::Failed(ids::ERROR_SETTINGS, String::new()),
        };
    }

    pub fn update(&mut self, message: Msg) {
        match message {
            // The switch turns when the choice is saved, so a second press meanwhile would ask for the same.
            _ if self.is_busy => {}
            Msg::Open => self.look(),
            Msg::Check(on) => {
                self.status = Status::None;
                self.worker.start(Request::Updates(on));
                self.is_busy = true;
            }
        }
    }

    /// Look for the answer to the request that is running.
    pub fn poll(&mut self) {
        if !self.is_busy {
            return;
        }
        let Some(answer) = self.worker.answer() else {
            return;
        };
        self.is_busy = false;
        self.look();
        if answer != Some(Answer::Setting(true)) {
            self.status = Status::Failed(ids::UPDATES_NOT_SAVED, String::new());
        }
    }

    pub fn view(&self) -> Vec<Element<'_, PageMsg>> {
        let text = |id, lines: u32| {
            label(Text::id(id))
                .align(Align::Start)
                .length(Length::Fixed(22 * lines))
        };
        let mut switch = checkbox(Text::id(ids::UPDATES_CHECK), self.on == Some(true));
        if let Some(on) = self.on {
            switch = switch.on_press(PageMsg::Updates(Msg::Check(!on)));
        }
        let mut page = vec![
            text(ids::UPDATES_HINT, 3),
            switch.id("updates-check"),
            text(ids::UPDATES_QUIET, 4).color(Role::TextDim),
            text(ids::UPDATES_INSTALL, 3),
        ];
        if !self.has_key {
            page.push(text(ids::UPDATES_NO_KEY, 3).color(Role::Warning));
        }
        page
    }
}
