// SPDX-License-Identifier: MIT OR Apache-2.0
//! What the window shows, and when it asks for new weather.

use crate::ids;
use crate::picture::picture;
use alloc::string::String;
use alloc::vec;
use alloc::vec::Vec;
use core::time::Duration;
use toren_gui::app::{
    Activity, Align, App, Element, Key, KeyEvent, Length, Modifiers, MsgId, Named, Role,
    SCROLL_BAR, Task, Text, TextSize, Timer, WindowSpec, button, column, every, label, list, row,
};
use toren_time::Zone;
use toren_weather::{
    Country, Day, Forecast, SERVICES, Service, Sky, TOWNS_LICENCE, TOWNS_SOURCE, Town, Trouble,
    countries, fold, service, town,
};

/// The models behind the forecasts have news about once an hour.
const REFRESH: Duration = Duration::from_secs(30 * 60);
const POLL: Duration = Duration::from_millis(200);
/// The list's name for the focus. There is never more than one.
const LIST: &str = "list";
/// More than any name has.
const TYPED_LETTERS: usize = 40;

pub type Answer = Result<Forecast, Trouble>;

#[derive(Clone, Debug, PartialEq)]
pub struct Question {
    pub town: Town,
    pub service: &'static Service,
}

/// What the window needs from the system.
pub trait System {
    /// One question at a time.
    fn ask(&mut self, question: &Question);
    fn answer(&mut self) -> Option<Answer>;
    /// What [`keep`](System::keep) got last, in any run of the app.
    fn kept(&self) -> Option<Vec<u8>>;
    fn keep(&mut self, choice: &str);
    /// The user's, as a tag.
    fn language(&self) -> &'static str;
    /// The user's time zone.
    fn zone(&self) -> Zone;
}

/// What the window shows instead of the weather.
enum Choosing {
    /// Countries by their names in the user's language.
    Country(Vec<(&'static str, Country)>),
    Town(Country, Vec<Town>),
    Service(Vec<&'static Service>),
}

pub struct Weather<S> {
    system: S,
    /// In the order that the user's language gives them.
    countries: Vec<(&'static str, Country)>,
    town: Option<Town>,
    service: &'static Service,
    choosing: Option<Choosing>,
    /// The search in what is being chosen, and the row selected there.
    typed: String,
    selected: Option<usize>,
    /// The question that is under way.
    asked: Option<Question>,
    forecast: Option<Forecast>,
    trouble: Option<Trouble>,
    minimized: bool,
}

#[derive(Clone, Debug)]
pub enum Msg {
    Start(bool),
    ShowCountries,
    ShowTowns,
    ShowServices,
    Back,
    Type(char),
    Erase,
    Select(usize),
    Take(usize),
    Refresh,
    Poll,
    Activity(Activity),
}

impl<S: System> Weather<S> {
    pub fn new(system: S) -> Self {
        Self {
            system,
            countries: Vec::new(),
            town: None,
            service: &SERVICES[0],
            choosing: None,
            typed: String::new(),
            selected: None,
            asked: None,
            forecast: None,
            trouble: None,
            minimized: false,
        }
    }

    fn ask(&mut self) {
        if let (Some(town), None) = (self.town, &self.asked) {
            let service = self.service;
            let question = Question { town, service };
            self.system.ask(&question);
            self.asked = Some(question);
        }
    }

    fn poll(&mut self) {
        if self.asked.is_none() {
            return;
        }
        let Some(answer) = self.system.answer() else {
            return;
        };
        let current = self.town.map(|town| Question {
            town,
            service: self.service,
        });
        if self.asked.take() != current {
            // The user has chosen something else meanwhile.
            return self.ask();
        }
        match answer {
            Ok(forecast) => {
                self.forecast = Some(forecast);
                self.trouble = None;
            }
            // What was shown stays, with the message.
            Err(trouble) => self.trouble = Some(trouble),
        }
    }

    /// The weather that is shown from now on.
    fn show(&mut self, town: Town, service: &'static Service) {
        self.choosing = None;
        if self.town != Some(town) || self.service != service {
            (self.town, self.service) = (Some(town), service);
            self.forecast = None;
            self.trouble = None;
            let choice = [&town.key(), "\n", service.key].concat();
            self.system.keep(&choice);
        }
        self.ask();
    }

    /// The town and the service that [`show`](Self::show) wrote down. The town can be gone after an update of Toren.
    fn remember(&mut self) {
        let Some(kept) = self.system.kept() else {
            return;
        };
        let mut lines = core::str::from_utf8(&kept).unwrap_or("").lines();
        self.town = lines.next().and_then(town);
        let service = lines.next().and_then(service);
        let covers = |service: &&Service| self.town.is_some_and(|town| service.covers(&town));
        self.service = service.filter(covers).unwrap_or(&SERVICES[0]);
    }

    fn choose_country(&mut self, selected: Option<&'static str>) {
        let language = self.system.language();
        self.countries = countries()
            .into_iter()
            .map(|country| (country.name(language), country))
            .collect();
        self.countries
            .sort_by_cached_key(|(name, _)| order(language, name));
        self.typed.clear();
        self.selected = selected.and_then(|code| {
            let mut countries = self.countries.iter();
            countries.position(|(_, country)| country.code == code)
        });
        self.choosing = Some(Choosing::Country(self.countries.clone()));
    }

    fn choose_town(&mut self, country: Country) {
        self.typed.clear();
        let towns = country.search("");
        self.selected = towns.iter().position(|town| Some(*town) == self.town);
        self.choosing = Some(Choosing::Town(country, towns));
    }

    /// Lists what fits the typed text, with the best one selected.
    fn search(&mut self) {
        let text = fold(&self.typed);
        let count = match &mut self.choosing {
            Some(Choosing::Country(found)) => {
                let language = self.system.language();
                let countries = self.countries.iter();
                *found = countries
                    .filter(|(_, country)| country.matches(language, &text))
                    .copied()
                    .collect();
                found.len()
            }
            Some(Choosing::Town(country, found)) => {
                *found = country.search(&text);
                found.len()
            }
            _ => return,
        };
        self.selected = (count > 0 && !text.is_empty()).then_some(0);
    }

    fn take(&mut self, row: usize) {
        match (&self.choosing, self.town) {
            (Some(Choosing::Country(found)), _) => {
                if let Some((_, country)) = found.get(row).copied() {
                    self.choose_town(country);
                }
            }
            (Some(Choosing::Town(_, found)), _) => {
                if let Some(town) = found.get(row).copied() {
                    let covers = self.service.covers(&town);
                    let service = if covers { self.service } else { &SERVICES[0] };
                    self.show(town, service);
                }
            }
            (Some(Choosing::Service(found)), Some(town)) => {
                if let Some(service) = found.get(row).copied() {
                    self.show(town, service);
                }
            }
            _ => {}
        }
    }

    fn back(&mut self) {
        if !self.typed.is_empty() {
            self.typed.clear();
            self.search();
        } else if self.town.is_some() {
            self.choosing = None;
        } else if let Some(Choosing::Town(country, _)) = &self.choosing {
            let code = country.code;
            self.choose_country(Some(code));
        }
    }

    fn chooser<'a>(&'a self, choosing: &'a Choosing) -> Element<'a, Msg> {
        let title = |id| label(Text::id(id)).size(TextSize::Title);
        let (title, rows, name) = match choosing {
            Choosing::Country(found) => {
                let rows = list(found.len(), |at| line(Text::data(found[at].0), None));
                (title(ids::CHOOSE_COUNTRY), rows, ids::COUNTRIES)
            }
            Choosing::Town(_, found) => {
                let rows = list(found.len(), |at| {
                    let town = &found[at];
                    line(Text::data(town.name), Some(Text::data(town.region)))
                });
                (title(ids::CHOOSE_TOWN), rows, ids::TOWNS)
            }
            Choosing::Service(found) => {
                let rows = list(found.len(), |at| {
                    let service = found[at];
                    line(Text::data(service.name), Some(self.about(service)))
                });
                (title(ids::CHOOSE_SERVICE), rows, ids::SERVICES)
            }
        };
        let is_empty = match choosing {
            Choosing::Country(found) => found.is_empty(),
            Choosing::Town(_, found) => found.is_empty(),
            Choosing::Service(found) => found.is_empty(),
        };
        let rows = rows
            .name(Text::id(name))
            .selected(self.selected)
            .on_select(Msg::Select)
            .on_activate(Msg::Take);
        let mut take = button(Text::id(ids::CHOOSE));
        if let Some(row) = self.selected {
            take = take.on_press(Msg::Take(row));
        }
        let mut buttons = vec![take.fill()];
        let mut items = vec![title.align(Align::Start)];
        if !matches!(choosing, Choosing::Service(_)) {
            let typed = Text::id(ids::SEARCH).with("text", self.typed.clone());
            items.push(label(typed).align(Align::Start).truncate());
        }
        if let Choosing::Town(country, _) = choosing {
            let country = country.name(self.system.language());
            // i18n: data (a name from CLDR in the user's language)
            let country = label(Text::data(country)).align(Align::Start).truncate();
            let other = button(Text::id(ids::OTHER_COUNTRY)).on_press(Msg::ShowCountries);
            items.insert(1, row(vec![country.fill(), other]).spacing(8));
        }
        items.push(if is_empty {
            let nothing = label(Text::id(ids::NOTHING_FOUND)).align(Align::Start);
            nothing.color(Role::TextDim).fill()
        } else {
            Element::from(rows).id(LIST)
        });
        items.push(match choosing {
            Choosing::Service(found) => {
                let selected = self.selected.and_then(|row| found.get(row));
                hint(sent(selected.copied().unwrap_or(self.service)))
            }
            _ => hint(
                Text::id(ids::STAYS_HERE)
                    .with("source", String::from(TOWNS_SOURCE))
                    .with("licence", String::from(TOWNS_LICENCE)),
            ),
        });
        if self.town.is_some() {
            buttons.push(button(Text::id(ids::CANCEL)).on_press(Msg::Back).fill());
        }
        items.push(row(buttons).spacing(8));
        column(items)
    }

    /// Whose service it is.
    fn about(&self, service: &Service) -> Text {
        let nation = service.nation.and_then(|code| {
            let mut countries = self.countries.iter();
            countries.find(|(_, country)| country.code == code)
        });
        match nation {
            Some((name, _)) => Text::id(ids::NATIONAL).with("country", String::from(*name)),
            None => Text::id(ids::COMBINED),
        }
    }

    fn weather(&self, town: Town) -> Element<'_, Msg> {
        let mut refresh = button(Text::id(ids::REFRESH));
        if self.asked.is_none() {
            refresh = refresh.on_press(Msg::Refresh);
        }
        let mut items = vec![
            row(vec![
                label(Text::data(town.name))
                    .size(TextSize::Title)
                    .align(Align::Start)
                    .truncate()
                    .fill(),
                button(Text::id(ids::OTHER_TOWN)).on_press(Msg::ShowTowns),
                refresh,
            ])
            .spacing(8),
        ];
        if let Some(forecast) = &self.forecast {
            items.push(now(forecast));
            items.extend(forecast.days.iter().enumerate().map(day));
        }
        let (id, role) = match (self.trouble, &self.forecast) {
            _ if self.asked.is_some() => (ids::ASKING, Role::TextDim),
            (Some(trouble), _) => (explain(trouble), Role::Warning),
            (None, _) => (ids::UP_TO_DATE, Role::TextDim),
        };
        items.push(label(Text::data("")).fill()); // i18n: data (the empty rest)
        items.push(
            label(Text::id(id))
                .align(Align::Start)
                .color(role)
                .length(Length::Fixed(44))
                .status(),
        );
        let source = Text::id(ids::SOURCE)
            .with("source", String::from(self.service.name))
            .with("licence", String::from(self.service.licence));
        items.push(
            row(vec![
                hint(source).fill(),
                button(Text::id(ids::OTHER_SERVICE)).on_press(Msg::ShowServices),
            ])
            .spacing(8)
            .length(Length::Fixed(32)),
        );
        items.push(hint(sent(self.service)));
        column(items)
    }
}

/// What the service gets to know.
fn sent(service: &Service) -> Text {
    let id = match service.agent {
        Some(_) => ids::SENT_WITH_NAME,
        None => ids::SENT,
    };
    Text::id(id).with("service", String::from(service.name))
}

/// A row of a list.
fn line<'a>(name: Text, about: Option<Text>) -> Element<'a, Msg> {
    let room = |width| label(Text::data("")).length(Length::Fixed(width)); // i18n: data (empty)
    // For the mark at the edge of the selected row.
    let mut cells = vec![room(2), label(name).align(Align::Start).truncate().fill()];
    if let Some(about) = about {
        let about = label(about).align(Align::Start).color(Role::TextDim);
        cells.push(about.truncate().fill());
    }
    cells.push(room(SCROLL_BAR));
    row(cells).spacing(8)
}

/// Where a name comes in the alphabet. Å, Ä and Ö are letters of their own in Swedish, last in it.
fn order(language: &str, name: &str) -> (usize, String) {
    let own = if language == "sv" { "ÅÄÖ" } else { "" };
    let first = name.chars().next();
    let last = own.chars().position(|letter| Some(letter) == first);
    (last.map_or(0, |at| at + 1), fold(name))
}

/// Small text of up to two lines.
fn hint<'a>(text: Text) -> Element<'a, Msg> {
    label(text)
        .size(TextSize::Small)
        .color(Role::TextDim)
        .align(Align::Start)
        .length(Length::Fixed(32))
}

fn number(id: MsgId, value: i32) -> Text {
    Text::id(id).with("n", i64::from(value))
}

fn now<'a>(forecast: &Forecast) -> Element<'a, Msg> {
    let now = forecast.now;
    let line = |text| label(text).align(Align::Start);
    let feels_like = match now.feels_like {
        Some(degrees) => number(ids::FEELS_LIKE, degrees),
        None => Text::data(""), // i18n: data (the service does not say it)
    };
    row(vec![
        Element::from(picture(now.sky, now.is_day, Text::id(name(now.sky))))
            .length(Length::Fixed(96)),
        label(number(ids::DEGREES, now.temperature))
            .size(TextSize::Display)
            .length(Length::Fixed(100)),
        column(vec![
            line(Text::id(name(now.sky))),
            line(feels_like).color(Role::TextDim),
            line(number(ids::WIND, now.wind)).color(Role::TextDim),
        ])
        .fill(),
    ])
    .spacing(8)
    .length(Length::Fixed(96))
}

fn day<'a>((index, day): (usize, &Day)) -> Element<'a, Msg> {
    const WEEKDAYS: [MsgId; 7] = [
        ids::MONDAY,
        ids::TUESDAY,
        ids::WEDNESDAY,
        ids::THURSDAY,
        ids::FRIDAY,
        ids::SATURDAY,
        ids::SUNDAY,
    ];
    let weekday = match index {
        0 => ids::TODAY,
        _ => WEEKDAYS[usize::from(day.weekday) % 7],
    };
    let cell = |text, width| label(text).align(Align::End).length(Length::Fixed(width));
    let rain = match day.rain {
        0 => Text::data(""), // i18n: data (a dry day)
        rain => number(ids::MILLIMETRES, rain),
    };
    row(vec![
        label(Text::id(weekday)).align(Align::Start).fill(),
        Element::from(picture(day.sky, true, Text::id(name(day.sky)))).length(Length::Fixed(32)),
        cell(rain, 72).color(Role::Accent),
        cell(number(ids::DEGREES, day.high), 52),
        cell(number(ids::DEGREES, day.low), 52).color(Role::TextDim),
    ])
    .spacing(8)
    .length(Length::Fixed(32))
}

fn name(sky: Sky) -> MsgId {
    match sky {
        Sky::Clear => ids::CLEAR,
        Sky::PartlyCloudy => ids::PARTLY_CLOUDY,
        Sky::Cloudy => ids::CLOUDY,
        Sky::Fog => ids::FOG,
        Sky::Drizzle => ids::DRIZZLE,
        Sky::Rain => ids::RAIN,
        Sky::FreezingRain => ids::FREEZING_RAIN,
        Sky::Sleet => ids::SLEET,
        Sky::Snow => ids::SNOW,
        Sky::Showers => ids::SHOWERS,
        Sky::SnowShowers => ids::SNOW_SHOWERS,
        Sky::Thunder => ids::THUNDER,
        Sky::Unknown => ids::UNKNOWN,
    }
}

fn explain(trouble: Trouble) -> MsgId {
    match trouble {
        Trouble::Offline => ids::OFFLINE,
        Trouble::NotAllowed => ids::NOT_ALLOWED,
        Trouble::NoAnswer => ids::NO_ANSWER,
        Trouble::Distrusted => ids::DISTRUSTED,
        Trouble::Other => ids::STRANGE_ANSWER,
    }
}

impl<S: System> App for Weather<S> {
    type Message = Msg;

    fn title(&self) -> Text {
        Text::id(ids::WEATHER_TITLE)
    }

    fn window(&self) -> WindowSpec {
        WindowSpec::new(460, 600).min(420, 570).uses_escape()
    }

    fn update(&mut self, message: Msg) -> Task {
        match message {
            Msg::Start(has_folder) => {
                // The user can have been faster than the folder.
                if has_folder && self.town.is_none() {
                    self.remember();
                }
                if self.town.is_none() {
                    // Most people want to know about the country that they are in.
                    let zone = self.system.zone();
                    let country = countries().into_iter().find(|country| country.has(zone));
                    self.choose_country(country.map(|country| country.code));
                } else {
                    self.ask();
                }
            }
            Msg::ShowCountries => {
                let code = match &self.choosing {
                    Some(Choosing::Town(country, _)) => Some(country.code),
                    _ => self.town.map(|town| town.country),
                };
                self.choose_country(code);
            }
            Msg::ShowTowns => {
                let country = self.town.and_then(|town| {
                    let mut countries = countries().into_iter();
                    countries.find(|country| country.code == town.country)
                });
                match country {
                    Some(country) => self.choose_town(country),
                    None => self.choose_country(None),
                }
            }
            Msg::ShowServices => {
                if let Some(town) = self.town {
                    let language = self.system.language();
                    let countries = countries().into_iter();
                    self.countries = countries.map(|c| (c.name(language), c)).collect();
                    let found: Vec<_> = SERVICES.iter().filter(|s| s.covers(&town)).collect();
                    self.typed.clear();
                    self.selected = found.iter().position(|service| *service == self.service);
                    self.choosing = Some(Choosing::Service(found));
                }
            }
            Msg::Back => self.back(),
            Msg::Type(letter) => {
                if self.typed.chars().count() < TYPED_LETTERS {
                    self.typed.push(letter);
                    self.search();
                }
            }
            Msg::Erase => {
                if self.typed.pop().is_some() {
                    self.search();
                }
            }
            Msg::Take(row) => self.take(row),
            // The rest leaves the focus where it is.
            Msg::Select(row) => {
                self.selected = Some(row);
                return Task::None;
            }
            Msg::Refresh => {
                self.ask();
                return Task::None;
            }
            Msg::Poll => {
                self.poll();
                return Task::None;
            }
            Msg::Activity(activity) => {
                self.minimized = activity.minimized;
                return Task::None;
            }
        }
        // So that the arrows and Enter work in the list.
        match self.choosing {
            Some(_) => Task::Focus(LIST),
            None => Task::None,
        }
    }

    fn view(&self) -> Element<'_, Msg> {
        let shown = match (&self.choosing, self.town) {
            (Some(choosing), _) => self.chooser(choosing),
            (None, Some(town)) => self.weather(town),
            // Until the folder with the chosen town is open.
            (None, None) => column(Vec::new()),
        };
        shown.padding(12).spacing(6)
    }

    fn timers(&self) -> Vec<Timer<Msg>> {
        if self.asked.is_some() {
            vec![every("answer", POLL, Msg::Poll)]
        } else if self.town.is_some() && !self.minimized {
            vec![every("refresh", REFRESH, Msg::Refresh)]
        } else {
            Vec::new()
        }
    }

    /// Typing searches, whatever has the focus.
    fn key(&self, event: &KeyEvent) -> Option<Msg> {
        let choosing = self.choosing.as_ref()?;
        let held = |modifier| event.modifiers.contains(modifier);
        match event.key {
            Key::Named(Named::Escape) => Some(Msg::Back),
            _ if matches!(choosing, Choosing::Service(_)) => None,
            Key::Named(Named::Backspace) => Some(Msg::Erase),
            _ if held(Modifiers::CONTROL) || held(Modifiers::ALT) => None,
            _ => event.text.filter(|ch| !ch.is_control()).map(Msg::Type),
        }
    }

    fn activity(&self, activity: Activity) -> Option<Msg> {
        Some(Msg::Activity(activity))
    }

    fn data_ready(&self, available: bool) -> Option<Msg> {
        Some(Msg::Start(available))
    }
}
