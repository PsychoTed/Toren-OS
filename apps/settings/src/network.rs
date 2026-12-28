// SPDX-License-Identifier: MIT OR Apache-2.0
//! The page Network: whether Toren uses a network card that this computer cannot fully shield (ADR-0067, the
//! amendment). The log worker saves it, since this app may not, and the kernel reads it at the next start.

use crate::appearance::{Msg as PageMsg, Status, Worker};
use crate::ids;
use alloc::boxed::Box;
use alloc::string::String;
use alloc::vec;
use alloc::vec::Vec;
use toren_gui::app::{Align, Element, Length, Role, Text, checkbox, label};
use toren_settings::NetworkCards;
use toren_settings::logs::{Answer, Request};

#[derive(Clone, Debug)]
pub enum Msg {
    /// The user opened the page.
    Open,
    Use(NetworkCards),
}

pub struct Network<W> {
    worker: W,
    read: Box<dyn Fn() -> Option<NetworkCards>>,
    /// `None` without an answer from the settings service.
    cards: Option<NetworkCards>,
    busy: bool,
    pub status: Status,
}

impl<W: Worker<Request, Option<Answer>>> Network<W> {
    pub fn new(worker: W, read: impl Fn() -> Option<NetworkCards> + 'static) -> Self {
        Self {
            worker,
            read: Box::new(read),
            cards: None,
            busy: false,
            status: Status::None,
        }
    }

    pub fn busy(&self) -> bool {
        self.busy
    }

    pub fn update(&mut self, message: Msg) {
        match message {
            Msg::Open => {
                self.status = Status::None;
                self.cards = (self.read)();
            }
            // The switch turns when the choice is saved, so a second press meanwhile would ask for the same.
            Msg::Use(_) if self.busy => {}
            Msg::Use(cards) => {
                self.status = Status::None;
                self.worker.start(Request::NetworkCards(cards));
                self.busy = true;
            }
        }
    }

    /// Look for the answer to the request that is running.
    pub fn poll(&mut self) {
        if !self.busy {
            return;
        }
        let Some(answer) = self.worker.answer() else {
            return;
        };
        self.busy = false;
        self.cards = (self.read)();
        self.status = match answer {
            Some(Answer::Setting(true)) => Status::Good(ids::NETWORK_SAVED, String::new()),
            _ => Status::Failed(ids::NETWORK_NOT_SAVED, String::new()),
        };
    }

    pub fn view(&self) -> Vec<Element<'_, PageMsg>> {
        let text = |id, lines: u32| {
            label(Text::id(id))
                .align(Align::Start)
                .length(Length::Fixed(22 * lines))
        };
        let used = self.cards == Some(NetworkCards::All);
        let mut switch = checkbox(Text::id(ids::NETWORK_CARDS), used);
        let other = match self.cards {
            Some(NetworkCards::All) => Some(NetworkCards::Shielded),
            Some(NetworkCards::Shielded) => Some(NetworkCards::All),
            _ => None,
        };
        if let Some(other) = other {
            switch = switch.on_press(PageMsg::Network(Msg::Use(other)));
        }
        let mut page = vec![
            text(ids::NETWORK_HINT, 3),
            switch.id("network-cards"),
            text(ids::NETWORK_RISK, 4).color(Role::TextDim),
            text(ids::NETWORK_OFF, 3).color(Role::TextDim),
        ];
        if self.cards == Some(NetworkCards::Unknown) {
            page.push(text(ids::NETWORK_NOT_INSTALLED, 3));
        }
        page
    }
}
