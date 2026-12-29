// SPDX-License-Identifier: MIT OR Apache-2.0
//! The page Network: whether Toren uses a network card that this computer cannot fully shield (ADR-0067, the
//! amendment). The kernel reads it at the next start. The page Security has the same choice among the others.

use crate::appearance::{Msg as PageMsg, Worker};
use crate::ids;
use crate::protections::{Protections, Wishes};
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
    Tick,
}

pub struct Network<W> {
    pub wishes: Wishes<W>,
}

impl<W: Worker<Request, Option<Answer>>> Network<W> {
    pub fn new(wishes: Wishes<W>) -> Self {
        Self { wishes }
    }

    pub fn update(&mut self, message: Msg) {
        match message {
            Msg::Open => self.wishes.open(),
            // The switch turns when the choice is saved, so a second press meanwhile would ask for the same.
            Msg::Use(_) if self.wishes.busy() => {}
            Msg::Use(cards) => {
                if let Some(saved) = self.wishes.saved {
                    self.wishes.ask(Protections { cards, ..saved });
                }
            }
            Msg::Tick => self.wishes.tick(),
        }
    }

    pub fn view(&self) -> Vec<Element<'_, PageMsg>> {
        let text = |id, lines: u32| {
            label(Text::id(id))
                .align(Align::Start)
                .length(Length::Fixed(22 * lines))
        };
        let cards = self.wishes.saved.map(|saved| saved.cards);
        let used = cards == Some(NetworkCards::All);
        let mut switch = checkbox(Text::id(ids::NETWORK_CARDS), used);
        let other = match cards {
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
        if cards == Some(NetworkCards::Unknown) {
            page.push(text(ids::NETWORK_NOT_INSTALLED, 3));
        }
        page
    }
}
