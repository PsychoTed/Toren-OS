// SPDX-License-Identifier: MIT OR Apache-2.0
//! The page Date and time (ADR-0057): the user chooses a city, and summer time follows by itself.
//! The log worker saves the choice, since this app may not.

use crate::appearance::{Msg as PageMsg, Status, Worker};
use crate::ids;
use crate::places::{Place, fold, places};
use alloc::boxed::Box;
use alloc::string::{String, ToString};
use alloc::vec;
use alloc::vec::Vec;
use toren_gui::app::{
    Align, Element, Key, KeyEvent, Length, Modifiers, Named, Role, SCROLL_BAR, Task, Text,
    TextSize, button, canvas, checkbox, label, list, path, row,
};
use toren_settings::HardwareClock;
use toren_settings::logs::{Answer, Request};
use toren_time::{DateTime, Zone};

/// The list's name for the focus.
const CITIES: &str = "cities";
/// More than any name has.
const TYPED_LETTERS: usize = 40;

#[derive(Clone, Debug)]
pub enum Msg {
    /// The user opened the page.
    Open,
    /// Another second.
    Tick,
    Type(char),
    Erase,
    Clear,
    Choose(usize),
    /// Use the chosen city.
    Use,
    More,
    /// The computer's own clock shows local time, or UTC.
    HardwareClock(HardwareClock),
}

/// What the system says now.
#[derive(Clone, Copy)]
pub struct Reading {
    /// The zone, and whether the computer's own clock shows local time. `None` without an answer
    /// from the settings service.
    pub settings: Option<(Zone, bool)>,
    pub now: Option<DateTime>,
    /// Seconds since 1970, for what a zone's offset is now.
    pub unix: Option<i64>,
    pub language: &'static str,
}

impl Reading {
    pub const UNKNOWN: Self = Self {
        settings: None,
        now: None,
        unix: None,
        language: "en",
    };

    fn offset(&self, zone: Zone) -> String {
        self.unix
            .map(|unix| zone.offset(unix).to_string())
            .unwrap_or_default()
    }
}

pub struct Time<W> {
    worker: W,
    read: Box<dyn Fn() -> Reading>,
    reading: Reading,
    /// In the language of `reading`; empty until the page is open.
    places: Vec<Place>,
    typed: String,
    /// The rows of the list, as indexes in `places`.
    found: Vec<usize>,
    /// The chosen row.
    chosen: Option<usize>,
    more: bool,
    /// The request that is running.
    asked: Option<Request>,
    pub status: Status,
}

impl<W: Worker<Request, Option<Answer>>> Time<W> {
    pub fn new(worker: W, read: impl Fn() -> Reading + 'static) -> Self {
        Self {
            worker,
            read: Box::new(read),
            reading: Reading::UNKNOWN,
            places: Vec::new(),
            typed: String::new(),
            found: Vec::new(),
            chosen: None,
            more: false,
            asked: None,
            status: Status::None,
        }
    }

    pub fn busy(&self) -> bool {
        self.asked.is_some()
    }

    fn refresh(&mut self) {
        let before = self.reading.language;
        self.reading = (self.read)();
        if self.places.is_empty() || self.reading.language != before {
            self.places = places(self.reading.language);
            self.search();
        }
    }

    /// List what fits the typed text. The first city is chosen, or the one in use before the user
    /// has typed anything.
    fn search(&mut self) {
        let text = fold(&self.typed);
        let text = text.trim();
        let places = self.places.iter().enumerate();
        self.found = places
            .filter(|(_, place)| place.matches(text))
            .map(|(at, _)| at)
            .collect();
        self.chosen = if text.is_empty() {
            let zone = self.reading.settings.map(|(zone, _)| zone);
            let mut rows = self.found.iter();
            rows.position(|at| Some(self.places[*at].zone) == zone)
        } else {
            (!self.found.is_empty()).then_some(0)
        };
    }

    fn ask(&mut self, request: Request) {
        if !self.busy() {
            self.status = Status::None;
            self.worker.start(request);
            self.asked = Some(request);
        }
    }

    pub fn update(&mut self, message: Msg) -> Task {
        match message {
            Msg::Tick => {
                self.refresh();
                return Task::None;
            }
            Msg::Open => {
                self.typed.clear();
                self.refresh();
                self.search();
                self.status = match self.reading.settings {
                    Some(_) => Status::None,
                    None => Status::Failed(ids::ERROR_SETTINGS, String::new()),
                };
            }
            Msg::Type(ch) => {
                if self.typed.chars().count() < TYPED_LETTERS {
                    self.typed.push(ch);
                    self.search();
                }
            }
            Msg::Erase => {
                self.typed.pop();
                self.search();
            }
            Msg::Clear => {
                self.typed.clear();
                self.search();
            }
            Msg::Choose(row) => {
                self.chosen = Some(row);
                return Task::None;
            }
            Msg::Use => {
                if let Some(place) = self.chosen() {
                    self.ask(Request::Zone(place.zone));
                }
                return Task::None;
            }
            Msg::More => {
                self.more = !self.more;
                return Task::None;
            }
            Msg::HardwareClock(clock) => {
                self.ask(Request::HardwareClock(clock));
                return Task::None;
            }
        }
        // So that the arrows and Enter work in what was found.
        Task::Focus(CITIES)
    }

    fn chosen(&self) -> Option<&Place> {
        self.places.get(*self.found.get(self.chosen?)?)
    }

    /// Look for the answer to the request that is running.
    pub fn poll(&mut self) {
        let Some(asked) = self.asked else { return };
        let Some(answer) = self.worker.answer() else {
            return;
        };
        self.asked = None;
        self.status = match (answer, asked) {
            (Some(Answer::Setting(true)), Request::Zone(zone)) => {
                Status::Good(ids::TIME_ZONE_SAVED, String::from(self.city(zone)))
            }
            (Some(Answer::Setting(true)), _) => Status::None,
            _ => Status::Failed(ids::TIME_NOT_SAVED, String::new()),
        };
        self.refresh();
    }

    fn place(&self, zone: Zone) -> Option<&Place> {
        self.places.iter().find(|place| place.zone == zone)
    }

    /// The zone's own name if it is in use without being on the list, from a command.
    fn city(&self, zone: Zone) -> &'static str {
        self.place(zone).map_or(zone.name(), |place| place.city)
    }

    pub fn view(&self) -> Vec<Element<'_, PageMsg>> {
        let left = |text| label(text).align(Align::Start);
        let now = self.reading.now.map(|now| now.to_string());
        let zone = self.reading.settings.map(|(zone, _)| {
            let country = self.place(zone).map_or("", |place| place.country);
            let comma = if country.is_empty() { "" } else { ", " };
            let offset = self.reading.offset(zone);
            alloc::format!("{}{comma}{country} ({offset})", self.city(zone))
        });
        let cities = if self.found.is_empty() {
            left(Text::id(ids::NO_CITY)).color(Role::TextDim).fill()
        } else {
            list(self.found.len(), |at| {
                self.line(&self.places[self.found[at]])
            })
            .name(Text::id(ids::CITIES))
            .selected(self.chosen)
            .on_select(|at| PageMsg::Time(Msg::Choose(at)))
            .on_activate(|_| PageMsg::Time(Msg::Use))
            .into()
        };
        let mut page = vec![
            left(Text::id(ids::TIME)).size(TextSize::Title),
            // i18n: data (the time, the same in every language)
            left(Text::data(now.unwrap_or_default())).size(TextSize::Title),
            // i18n: data (names from CLDR in the user's language)
            left(Text::data(zone.unwrap_or_default())),
            left(Text::id(ids::CITY_SEARCH).with("text", self.typed.clone())),
            cities.id(CITIES),
            button(Text::id(ids::USE_CITY))
                .on_press(PageMsg::Time(Msg::Use))
                .id("use-city"),
            row(vec![
                button(Text::id(ids::MORE_OPTIONS))
                    .on_press(PageMsg::Time(Msg::More))
                    .selected(self.more)
                    .id("more-options"),
                arrow(self.more),
            ])
            .spacing(8),
        ];
        if self.more {
            page.extend(self.hardware_clock());
        }
        page
    }

    /// One city of the list, with its time now against UTC.
    fn line(&self, place: &Place) -> Element<'_, PageMsg> {
        // i18n: data (names from CLDR in the user's language)
        let cell = |text: &str| label(Text::data(text)).align(Align::Start).truncate();
        // Room for the mark at the edge of the chosen row.
        let edge = Element::from(canvas(1.0, 1.0)).length(Length::Fixed(2));
        row(vec![
            edge,
            cell(place.city).fill(),
            cell(place.country).fill(),
            cell(&self.reading.offset(place.zone)).length(Length::Fixed(60 + SCROLL_BAR)),
        ])
        .spacing(8)
    }

    fn hardware_clock(&self) -> [Element<'_, PageMsg>; 2] {
        let local = self.reading.settings.map(|(_, local)| local);
        let mut switch = checkbox(Text::id(ids::HARDWARE_CLOCK), local == Some(true));
        if let Some(local) = local {
            let other = if local {
                HardwareClock::Utc
            } else {
                HardwareClock::Local
            };
            switch = switch.on_press(PageMsg::Time(Msg::HardwareClock(other)));
        }
        let hint = label(Text::id(ids::HARDWARE_CLOCK_HINT))
            .align(Align::Start)
            .color(Role::TextDim)
            .length(Length::Fixed(44));
        [switch.id("hardware-clock"), hint]
    }
}

/// Points down, or up when a press hides the options again.
fn arrow<'a, M>(up: bool) -> Element<'a, M> {
    let (base, tip) = if up { (13.0, 7.0) } else { (7.0, 13.0) };
    let arrow = path().move_to(4.0, base).line_to(10.0, tip);
    let arrow = arrow.line_to(16.0, base);
    let picture = canvas(20.0, 20.0).stroke_path(arrow, 2.0, Role::Text);
    Element::from(picture).length(Length::Fixed(20))
}

/// Typing searches, whatever has the focus.
pub fn key(event: &KeyEvent) -> Option<Msg> {
    let held = |modifier| event.modifiers.contains(modifier);
    match event.key {
        Key::Named(Named::Escape) => Some(Msg::Clear),
        Key::Named(Named::Backspace) => Some(Msg::Erase),
        _ if held(Modifiers::CONTROL) || held(Modifiers::ALT) => None,
        _ => event.text.filter(|ch| !ch.is_control()).map(Msg::Type),
    }
}
