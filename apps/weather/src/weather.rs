// SPDX-License-Identifier: MIT OR Apache-2.0
//! What the window shows, and when it asks for new weather.

use crate::ids;
use crate::picture::picture;
use alloc::vec;
use alloc::vec::Vec;
use core::time::Duration;
use toren_gui::app::{
    Activity, Align, App, Element, Key, KeyEvent, Length, MsgId, Named, Role, Task, Text, TextSize,
    Timer, WindowSpec, button, column, every, label, list, row,
};
use toren_weather::{Day, Forecast, LICENCE, SOURCE, Sky, TOWNS, Town, Trouble};

/// The models behind the forecast have news about once an hour.
const REFRESH: Duration = Duration::from_secs(30 * 60);
const POLL: Duration = Duration::from_millis(200);

pub type Answer = Result<Forecast, Trouble>;

/// What the window needs from the system.
pub trait System {
    /// Asks for the weather in a town. One question at a time.
    fn ask(&mut self, town: &'static Town);
    fn answer(&mut self) -> Option<Answer>;
    /// The name that [`keep`](System::keep) got last, in any run of the app.
    fn kept(&self) -> Option<Vec<u8>>;
    fn keep(&mut self, name: &str);
}

pub struct Weather<S> {
    system: S,
    /// Rows of [`TOWNS`].
    town: Option<usize>,
    /// The list of towns is shown, with this row selected.
    choosing: Option<Option<usize>>,
    /// The town in the question that is under way.
    asked: Option<usize>,
    forecast: Option<Forecast>,
    trouble: Option<Trouble>,
    minimized: bool,
}

#[derive(Clone, Debug)]
pub enum Msg {
    Start(bool),
    ShowTowns,
    HideTowns,
    Select(usize),
    Letter(char),
    Take(usize),
    Refresh,
    Poll,
    Activity(Activity),
}

impl<S: System> Weather<S> {
    pub fn new(system: S) -> Self {
        Self {
            system,
            town: None,
            choosing: None,
            asked: None,
            forecast: None,
            trouble: None,
            minimized: false,
        }
    }

    fn ask(&mut self) {
        if let (Some(town), None) = (self.town, self.asked) {
            self.system.ask(&TOWNS[town]);
            self.asked = Some(town);
        }
    }

    fn poll(&mut self) {
        let Some(asked) = self.asked else { return };
        let Some(answer) = self.system.answer() else {
            return;
        };
        self.asked = None;
        if self.town != Some(asked) {
            // The user has chosen another one meanwhile.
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

    fn take(&mut self, town: usize) {
        self.choosing = None;
        if self.town != Some(town) {
            self.town = Some(town);
            self.forecast = None;
            self.trouble = None;
            self.system.keep(TOWNS[town].name);
        }
        self.ask();
    }

    fn towns(&self, selected: Option<usize>) -> Element<'_, Msg> {
        let names = list(TOWNS.len(), |index| {
            let town = &TOWNS[index];
            row(vec![
                label(Text::data(town.name)).align(Align::Start).fill(),
                label(Text::data(town.country))
                    .color(Role::TextDim)
                    .length(Length::Fixed(40)),
            ])
        })
        .name(Text::id(ids::TOWNS))
        .selected(selected)
        .on_select(Msg::Select)
        .on_activate(Msg::Take);
        let mut take = button(Text::id(ids::CHOOSE));
        if let Some(index) = selected {
            take = take.on_press(Msg::Take(index));
        }
        let mut buttons = vec![take.fill()];
        if self.town.is_some() {
            buttons.push(
                button(Text::id(ids::CANCEL))
                    .on_press(Msg::HideTowns)
                    .fill(),
            );
        }
        column(vec![
            label(Text::id(ids::CHOOSE_TOWN))
                .size(TextSize::Title)
                .align(Align::Start),
            Element::from(names).id("towns"),
            hint(ids::SENT),
            row(buttons).spacing(8),
        ])
    }

    fn weather(&self, town: &'static Town) -> Element<'_, Msg> {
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
            .with("source", alloc::string::String::from(SOURCE))
            .with("licence", alloc::string::String::from(LICENCE));
        items.push(
            label(source)
                .size(TextSize::Small)
                .color(Role::TextDim)
                .align(Align::Start),
        );
        items.push(hint(ids::SENT));
        column(items)
    }
}

/// Small text of up to two lines.
fn hint<'a>(id: MsgId) -> Element<'a, Msg> {
    label(Text::id(id))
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
    row(vec![
        Element::from(picture(now.sky, now.is_day, Text::id(name(now.sky))))
            .length(Length::Fixed(96)),
        label(number(ids::DEGREES, now.temperature))
            .size(TextSize::Display)
            .length(Length::Fixed(100)),
        column(vec![
            line(Text::id(name(now.sky))),
            line(number(ids::FEELS_LIKE, now.feels_like)).color(Role::TextDim),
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
        WindowSpec::new(460, 580).min(420, 540).uses_escape()
    }

    fn update(&mut self, message: Msg) -> Task {
        match message {
            Msg::Start(has_folder) => {
                let kept = has_folder.then(|| self.system.kept()).flatten();
                let known = |kept: Vec<u8>| TOWNS.iter().position(|t| t.name.as_bytes() == kept);
                // The user can have been faster than the folder.
                if self.town.is_none() {
                    self.town = kept.and_then(known);
                }
                match self.town {
                    Some(_) => self.ask(),
                    None => {
                        self.choosing = Some(None);
                        return Task::Focus("towns");
                    }
                }
            }
            Msg::ShowTowns => {
                self.choosing = Some(self.town);
                return Task::Focus("towns");
            }
            Msg::HideTowns if self.town.is_some() => self.choosing = None,
            Msg::HideTowns => {}
            Msg::Select(index) => self.choosing = Some(Some(index)),
            Msg::Letter(letter) => {
                if let Some(selected) = self.choosing {
                    self.choosing = Some(next(letter, selected));
                }
            }
            Msg::Take(index) => self.take(index),
            Msg::Refresh => self.ask(),
            Msg::Poll => self.poll(),
            Msg::Activity(activity) => self.minimized = activity.minimized,
        }
        Task::None
    }

    fn view(&self) -> Element<'_, Msg> {
        let shown = match (self.choosing, self.town) {
            (Some(selected), _) => self.towns(selected),
            (None, Some(town)) => self.weather(&TOWNS[town]),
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

    fn key(&self, event: &KeyEvent) -> Option<Msg> {
        match (&event.key, self.choosing) {
            (Key::Named(Named::Escape), Some(_)) => Some(Msg::HideTowns),
            (Key::Character(letter), Some(_)) => Some(Msg::Letter(*letter)),
            _ => None,
        }
    }

    fn activity(&self, activity: Activity) -> Option<Msg> {
        Some(Msg::Activity(activity))
    }

    fn data_ready(&self, available: bool) -> Option<Msg> {
        Some(Msg::Start(available))
    }
}

/// The next town after `selected` that begins with `letter`, around the end.
fn next(letter: char, selected: Option<usize>) -> Option<usize> {
    let begins = |town: &Town| {
        let mut first = town.name.chars().flat_map(char::to_lowercase);
        letter.to_lowercase().next() == first.next()
    };
    let start = selected.map_or(0, |index| index + 1);
    let mut rows = (start..TOWNS.len()).chain(0..start.min(TOWNS.len()));
    rows.find(|&index| begins(&TOWNS[index])).or(selected)
}
