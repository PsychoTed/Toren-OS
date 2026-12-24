// SPDX-License-Identifier: MIT OR Apache-2.0
//! The app in the toolkit without a window, with a weather service and a folder of the test's own.

use crate::weather::{Answer, System, Weather};
use alloc::rc::Rc;
use alloc::string::String;
use alloc::vec::Vec;
use core::cell::RefCell;
use core::time::Duration;
use toren_gui::Size;
use toren_gui::app::{Button, Environment, Layout, Palette, Pointer, SemanticRole, Ui};
use toren_weather::{DAYS, Day, Forecast, Now, Sky, Town, Trouble};

const SIZE: Size = Size {
    width: 460,
    height: 580,
};
const LANGUAGES: [&str; 4] = ["en", "sv", "de", "fr"];

#[derive(Default)]
struct Inside {
    asked: Vec<&'static str>,
    answer: Option<Answer>,
    kept: Option<Vec<u8>>,
}

#[derive(Clone, Default)]
struct World(Rc<RefCell<Inside>>);

impl System for World {
    fn ask(&mut self, town: &'static Town) {
        self.0.borrow_mut().asked.push(town.name);
    }
    fn answer(&mut self) -> Option<Answer> {
        self.0.borrow_mut().answer.take()
    }
    fn kept(&self) -> Option<Vec<u8>> {
        self.0.borrow().kept.clone()
    }
    fn keep(&mut self, name: &str) {
        self.0.borrow_mut().kept = Some(name.into());
    }
}

fn forecast(temperature: i32) -> Forecast {
    let skies = [
        Sky::Snow,
        Sky::Thunder,
        Sky::Rain,
        Sky::PartlyCloudy,
        Sky::Clear,
        Sky::Fog,
        Sky::FreezingRain,
    ];
    let day = |index: usize| Day {
        weekday: (index as u8 + 2) % 7,
        sky: skies[index],
        high: temperature + 2,
        low: temperature - 12,
        rain: index as i32 * 6,
    };
    Forecast {
        now: Now {
            temperature,
            feels_like: temperature - 5,
            wind: 7,
            sky: Sky::PartlyCloudy,
            is_day: false,
        },
        days: (0..DAYS).map(day).collect(),
    }
}

struct Test {
    ui: Ui<Weather<World>>,
    world: World,
    time: Duration,
}

impl Test {
    /// The window as it is when the app's folder has opened, with this town in it.
    fn new(language: &str, kept: Option<&str>) -> Self {
        let world = World::default();
        world.0.borrow_mut().kept = kept.map(|name| name.into());
        let environment = Environment {
            language,
            translations: &crate::TRANSLATIONS,
            keyboard: Layout::Us,
            palette: Palette::NIGHT,
            fonts: Vec::new(),
        };
        let mut ui = Ui::new(Weather::new(world.clone()), environment, SIZE).unwrap();
        ui.tick(Duration::ZERO);
        ui.set_data_ready(true);
        Self {
            ui,
            world,
            time: Duration::ZERO,
        }
    }

    fn wait(&mut self, time: Duration) {
        self.time += time;
        self.ui.tick(self.time);
    }

    fn answer(&mut self, answer: Answer) {
        self.world.0.borrow_mut().answer = Some(answer);
        self.wait(Duration::from_millis(300));
    }

    fn asked(&self) -> Vec<&'static str> {
        core::mem::take(&mut self.world.0.borrow_mut().asked)
    }

    fn click(&mut self, name: &str) {
        let nodes = self.ui.semantics();
        let node = nodes.iter().find(|n| n.name.starts_with(name));
        let bounds = node.unwrap_or_else(|| panic!("no {name:?}")).bounds;
        let (x, y) = bounds.center();
        self.ui.pointer(x, y, Pointer::Press(Button::Primary));
        self.ui.pointer(x, y, Pointer::Release(Button::Primary));
    }

    fn shows(&self, name: &str) -> bool {
        self.ui.semantics().iter().any(|n| n.name == name)
    }

    fn status(&self) -> String {
        let nodes = self.ui.semantics();
        let status = nodes.into_iter().find(|n| n.role == SemanticRole::Status);
        status.expect("a status line").name
    }
}

#[test]
fn the_first_start_asks_for_a_town_and_nobody_else_is_asked_before() {
    let mut test = Test::new("en", None);
    assert!(test.shows("Choose a town"));
    assert_eq!(test.asked(), [""; 0]);
    // Typing goes to the next town with that letter.
    for _ in 0..2 {
        test.ui.key(0x1f, true); // S
        test.ui.key(0x1f, false);
    }
    // From the top: Sydney, then Sofia.
    let nodes = test.ui.semantics();
    let selected = nodes.iter().find(|n| n.selected).expect("a selected town");
    assert!(selected.name.starts_with("Sofia"), "{selected:?}");
}

#[test]
fn a_chosen_town_is_kept_and_its_weather_shown() {
    let mut test = Test::new("en", None);
    test.click("Dubai");
    let choose = test.ui.semantics();
    let choose = choose
        .iter()
        .find(|n| n.role == SemanticRole::Button && n.name == "Choose");
    let (x, y) = choose.unwrap().bounds.center();
    test.ui.pointer(x, y, Pointer::Press(Button::Primary));
    test.ui.pointer(x, y, Pointer::Release(Button::Primary));
    assert_eq!(test.asked(), ["Dubai"]);
    assert_eq!(test.world.0.borrow().kept.as_deref(), Some(&b"Dubai"[..]));
    assert_eq!(test.status(), "Fetching the weather…");
    test.answer(Ok(forecast(31)));
    for text in [
        "Dubai",
        "31°",
        "Feels like 26°",
        "Wind 7 m/s",
        "Today",
        "Thursday",
        "Tuesday",
        "12 mm",
        "Weather data by Open-Meteo.com (CC BY 4.0), rounded",
    ] {
        assert!(test.shows(text), "{text}");
    }
    assert!(!test.shows("0 mm"));
}

#[test]
fn the_kept_town_is_asked_for_at_start_and_every_half_hour() {
    let mut test = Test::new("sv", Some("Malmö"));
    assert_eq!(test.asked(), ["Malmö"]);
    test.answer(Ok(forecast(-3)));
    assert!(test.shows("-3°") || test.shows("−3°"));
    test.wait(Duration::from_secs(29 * 60));
    assert_eq!(test.asked(), [""; 0]);
    test.wait(Duration::from_secs(2 * 60));
    assert_eq!(test.asked(), ["Malmö"]);
    // A failure says why, and what was known stays.
    test.answer(Err(Trouble::Offline));
    assert!(test.status().starts_with("Datorn har inget nät"));
    assert!(test.shows("Onsdag") || test.shows("Torsdag"));
    test.click("Uppdatera");
    assert_eq!(test.asked(), ["Malmö"]);
    // Nobody sees it, so nothing is fetched.
    test.answer(Ok(forecast(1)));
    test.ui.set_activity(false, true);
    test.wait(Duration::from_secs(3600));
    assert_eq!(test.asked(), [""; 0]);
}

#[test]
fn an_answer_for_another_town_is_not_shown() {
    let mut test = Test::new("en", Some("Lund"));
    assert_eq!(test.asked(), ["Lund"]);
    test.click("Other town");
    test.ui.key(0x32, true); // M: the next one after Lund is Malmö
    test.ui.key(0x32, false);
    test.ui.key(0x1c, true); // Enter in the list
    test.ui.key(0x1c, false);
    assert!(test.shows("Malmö"));
    assert_eq!(test.asked(), [""; 0]);
    test.answer(Ok(forecast(9)));
    assert!(!test.shows("9°"));
    assert_eq!(test.asked(), ["Malmö"]);
    test.answer(Ok(forecast(8)));
    assert!(test.shows("8°"));
}

#[test]
fn an_unknown_kept_town_is_asked_for_again() {
    let test = Test::new("en", Some("Atlantis"));
    assert!(test.shows("Choose a town"));
}

#[test]
fn every_text_fits_the_smallest_window() {
    const SMALLEST: Size = Size {
        width: 420,
        height: 540,
    };
    for language in LANGUAGES {
        let mut test = Test::new(language, Some("Frankfurt am Main"));
        test.answer(Ok(forecast(-30)));
        for trouble in [
            Trouble::Offline,
            Trouble::NotAllowed,
            Trouble::NoAnswer,
            Trouble::Distrusted,
            Trouble::Other,
        ] {
            test.wait(Duration::from_secs(31 * 60));
            test.answer(Err(trouble));
            test.ui.resize(SMALLEST);
            for node in test.ui.semantics() {
                let (right, bottom) = (
                    node.bounds.x + node.bounds.width,
                    node.bounds.y + node.bounds.height,
                );
                assert!(
                    right as usize <= SMALLEST.width && bottom as usize <= SMALLEST.height,
                    "{language}: {node:?}"
                );
            }
            picture(
                &mut test,
                SMALLEST,
                &alloc::format!("{language}-{trouble:?}"),
            );
        }
        test.answer(Ok(forecast(12)));
    }
    let mut test = Test::new("sv", Some("Stockholm"));
    test.answer(Ok(forecast(-3)));
    picture(&mut test, SIZE, "weather");
    test.click("Annan ort");
    picture(&mut test, SIZE, "towns");
}

/// Writes what the window looks like to the folder in `TOREN_PICTURES`, for people to look at.
fn picture(test: &mut Test, size: Size, name: &str) {
    let Ok(folder) = std::env::var("TOREN_PICTURES") else {
        return;
    };
    let mut pixels = alloc::vec![[0; 4]; size.width * size.height];
    test.ui.paint(&mut pixels);
    let mut file = alloc::format!("P6 {} {} 255\n", size.width, size.height).into_bytes();
    file.extend(pixels.iter().flat_map(|[r, g, b, _]| [*r, *g, *b]));
    std::fs::write(alloc::format!("{folder}/{name}.ppm"), file).unwrap();
}
