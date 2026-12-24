// SPDX-License-Identifier: MIT OR Apache-2.0
//! The app in the toolkit without a window, with a weather service and a folder of the test's own.

use crate::weather::{Answer, Question, System, Weather};
use alloc::format;
use alloc::rc::Rc;
use alloc::string::String;
use alloc::vec::Vec;
use core::cell::RefCell;
use core::time::Duration;
use toren_gui::Size;
use toren_gui::app::{Button, Environment, Layout, Palette, Pointer, SemanticRole, Ui};
use toren_time::Zone;
use toren_weather::{DAYS, Day, Forecast, Now, Sky, Trouble};

const SIZE: Size = Size {
    width: 460,
    height: 600,
};
const LANGUAGES: [&str; 4] = ["en", "sv", "de", "fr"];
const ENTER: u16 = 0x1c;
const ESCAPE: u16 = 0x01;
const DOWN: u16 = 0x150;
/// What the app writes down.
const MALMO: &str = "SE\tMalmö\tSkåne\t556\t130\nopen-meteo";
const OSLO: &str = "NO\tOslo\tOslo\t599\t107\nopen-meteo";

#[derive(Default)]
struct Inside {
    language: &'static str,
    /// Towns, each with the service that was asked.
    asked: Vec<String>,
    answer: Option<Answer>,
    kept: Option<Vec<u8>>,
}

#[derive(Clone, Default)]
struct World(Rc<RefCell<Inside>>);

impl System for World {
    fn ask(&mut self, question: &Question) {
        let asked = format!("{}, {}", question.town.name, question.service.key);
        self.0.borrow_mut().asked.push(asked);
    }
    fn answer(&mut self) -> Option<Answer> {
        self.0.borrow_mut().answer.take()
    }
    fn kept(&self) -> Option<Vec<u8>> {
        self.0.borrow().kept.clone()
    }
    fn keep(&mut self, choice: &str) {
        self.0.borrow_mut().kept = Some(choice.into());
    }
    fn language(&self) -> &'static str {
        self.0.borrow().language
    }
    fn zone(&self) -> Zone {
        Zone::from_name("Europe/Stockholm").unwrap()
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
            feels_like: Some(temperature - 5),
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
    /// The window as it is when the app's folder has opened, with this choice in it.
    fn new(language: &'static str, kept: Option<&str>) -> Self {
        let world = World::default();
        world.0.borrow_mut().kept = kept.map(|choice| choice.into());
        world.0.borrow_mut().language = language;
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

    fn asked(&self) -> Vec<String> {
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

    fn press(&mut self, key: u16) {
        self.ui.key(key, true);
        self.ui.key(key, false);
    }

    /// Small letters on a keyboard from the United States.
    fn write(&mut self, text: &str) {
        const ROWS: [(&str, u16); 3] =
            [("qwertyuiop", 0x10), ("asdfghjkl", 0x1e), ("zxcvbnm", 0x2c)];
        for letter in text.chars() {
            let mut rows = ROWS.iter();
            let key = rows.find_map(|(row, first)| Some(first + row.find(letter)? as u16));
            self.press(key.unwrap());
        }
    }

    fn selected(&self) -> String {
        let nodes = self.ui.semantics();
        let node = nodes.into_iter().find(|n| n.selected);
        node.map_or(String::new(), |node| node.name)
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
fn a_country_and_then_a_town_are_chosen_and_nobody_is_asked_before() {
    let mut test = Test::new("en", None);
    assert!(test.shows("Choose a country"));
    // From the time zone of the computer.
    assert_eq!(test.selected(), "Sweden");
    test.write("norw");
    assert_eq!(test.selected(), "Norway");
    test.press(ENTER);
    assert!(test.shows("Choose a town") && test.shows("Norway"));
    test.write("tromso");
    assert!(test.shows("Type to search: tromso|"));
    assert!(test.selected().starts_with("Tromsø"));
    // Back to all of Norway, back to the countries, and again.
    test.press(ESCAPE);
    assert!(test.shows("Type to search: |"));
    test.press(ESCAPE);
    assert!(test.shows("Choose a country"));
    assert_eq!(test.selected(), "Norway");
    test.press(ENTER);
    test.write("osl");
    assert_eq!(test.asked(), [""; 0]);
    test.press(ENTER);
    assert_eq!(test.asked(), ["Oslo, open-meteo"]);
    let kept = test.world.0.borrow().kept.clone();
    assert_eq!(kept.as_deref(), Some(OSLO.as_bytes()));
    assert_eq!(test.status(), "Fetching the weather…");
    test.answer(Ok(forecast(31)));
    for text in [
        "Oslo",
        "31°",
        "Feels like 26°",
        "Wind 7 m/s",
        "Today",
        "Thursday",
        "Tuesday",
        "12 mm",
        "Weather data by Open-Meteo.com (CC BY 4.0), adapted",
    ] {
        assert!(test.shows(text), "{text}");
    }
    assert!(!test.shows("0 mm"));
}

#[test]
fn the_service_is_chosen_among_those_that_cover_the_town() {
    let mut test = Test::new("en", Some(OSLO));
    assert_eq!(test.asked(), ["Oslo, open-meteo"]);
    test.answer(Ok(forecast(1)));
    let told = |test: &Test, start: &str| {
        let nodes = test.ui.semantics();
        nodes.iter().any(|n| n.name.starts_with(start))
    };
    assert!(told(&test, "Open-Meteo.com sees the town"));
    test.click("Other source");
    assert!(test.selected().starts_with("Open-Meteo.com"));
    test.press(DOWN);
    assert!(test.selected().starts_with("MET Norway"));
    assert!(told(&test, "MET Norway sees the town"));
    test.press(ENTER);
    assert_eq!(test.asked(), ["Oslo, met-norway"]);
    // The old weather is not shown under the new name.
    assert!(!test.shows("1°"));
    test.answer(Ok(forecast(2)));
    assert!(test.shows("Weather data by MET Norway (CC BY 4.0), adapted"));
    assert!(told(&test, "MET Norway sees the town"));
    test.click("Other source");
    test.press(DOWN);
    assert!(test.selected().starts_with("SMHI"));
    test.press(ENTER);
    assert_eq!(test.asked(), ["Oslo, smhi"]);
    let kept = test.world.0.borrow().kept.clone().unwrap();
    assert!(kept.ends_with(b"\nsmhi"));
    test.answer(Ok(forecast(3)));
    // SMHI does not know Tokyo, so another one is asked.
    test.click("Other town");
    test.click("Other country");
    test.write("japan");
    test.press(ENTER);
    test.write("tokyo");
    test.press(ENTER);
    assert_eq!(test.asked(), ["Tokyo, open-meteo"]);
    test.answer(Ok(forecast(4)));
    test.click("Other source");
    assert!(!told(&test, "SMHI"));
    test.click("Cancel");
    assert!(test.shows("Tokyo"));
    assert_eq!(test.asked(), [""; 0]);
}

#[test]
fn the_kept_choice_is_asked_for_at_start_and_every_half_hour() {
    let mut test = Test::new("sv", Some(MALMO));
    assert_eq!(test.asked(), ["Malmö, open-meteo"]);
    test.answer(Ok(forecast(-3)));
    assert!(test.shows("-3°") || test.shows("−3°"));
    test.wait(Duration::from_secs(29 * 60));
    assert_eq!(test.asked(), [""; 0]);
    test.wait(Duration::from_secs(2 * 60));
    assert_eq!(test.asked(), ["Malmö, open-meteo"]);
    // A failure says why, and what was known stays.
    test.answer(Err(Trouble::Offline));
    assert!(test.status().starts_with("Datorn har inget nät"));
    assert!(test.shows("Onsdag") || test.shows("Torsdag"));
    test.click("Uppdatera");
    assert_eq!(test.asked(), ["Malmö, open-meteo"]);
    // Nobody sees it, so nothing is fetched.
    test.answer(Ok(forecast(1)));
    test.ui.set_activity(false, true);
    test.wait(Duration::from_secs(3600));
    assert_eq!(test.asked(), [""; 0]);
}

#[test]
fn an_answer_for_another_choice_is_not_shown() {
    let mut test = Test::new("en", Some(MALMO));
    assert_eq!(test.asked(), ["Malmö, open-meteo"]);
    test.click("Other town");
    // The own town is selected, in its country.
    assert!(test.selected().starts_with("Malmö"));
    test.write("lund");
    test.press(ENTER);
    assert!(test.shows("Lund"));
    test.click("Other source");
    test.press(DOWN);
    test.press(ENTER);
    assert_eq!(test.asked(), [""; 0]);
    test.answer(Ok(forecast(9)));
    assert!(!test.shows("9°"));
    assert_eq!(test.asked(), ["Lund, met-norway"]);
    test.answer(Ok(forecast(8)));
    assert!(test.shows("8°"));
}

#[test]
fn a_kept_choice_that_is_not_understood_is_asked_for_again() {
    for kept in ["Atlantis", "Oslo", "", "SE\tAtlantis\tSkåne\t1\t1\nsmhi"] {
        let test = Test::new("en", Some(kept));
        assert!(test.shows("Choose a country"), "{kept}");
    }
    for service in ["", "\nyr", "\nopen-meteo\nmore"] {
        let town = OSLO.split('\n').next().unwrap();
        let test = Test::new("en", Some(&format!("{town}{service}")));
        assert_eq!(test.asked(), ["Oslo, open-meteo"], "{service}");
    }
}

#[test]
fn a_search_without_a_result_says_so() {
    let mut test = Test::new("sv", None);
    test.write("qqq");
    assert!(test.shows("Inget hittades"));
    test.press(ENTER);
    assert!(test.shows("Välj land"));
    // In Swedish, Österrike comes last, and it is found without the dots.
    test.press(ESCAPE);
    test.write("oster");
    assert_eq!(test.selected(), "Österrike");
}

#[test]
fn every_text_fits_the_smallest_window() {
    const SMALLEST: Size = Size {
        width: 420,
        height: 570,
    };
    const KEPT: &str = "DE\tFrankfurt am Main\tHesse\t501\t87\nmet-norway";
    let fits = |test: &mut Test, name: &str| {
        test.ui.resize(SMALLEST);
        for node in test.ui.semantics() {
            let (right, bottom) = (
                node.bounds.x + node.bounds.width,
                node.bounds.y + node.bounds.height,
            );
            assert!(
                right as usize <= SMALLEST.width && bottom as usize <= SMALLEST.height,
                "{name}: {node:?}"
            );
        }
        picture(test, SMALLEST, name);
    };
    for language in LANGUAGES {
        let mut test = Test::new(language, Some(KEPT));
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
            fits(&mut test, &format!("{language}-{trouble:?}"));
        }
        test.answer(Ok(forecast(12)));
        let [source, town, country] = match language {
            "sv" => ["Annan källa", "Annan ort", "Annat land"],
            "de" => ["Andere Quelle", "Anderer Ort", "Anderes Land"],
            "fr" => ["Autre source", "Autre ville", "Autre pays"],
            _ => ["Other source", "Other town", "Other country"],
        };
        test.click(source);
        fits(&mut test, &format!("{language}-services"));
        test.press(ESCAPE);
        test.click(town);
        fits(&mut test, &format!("{language}-towns"));
        test.click(country);
        fits(&mut test, &format!("{language}-countries"));
    }
    let mut test = Test::new("sv", Some(MALMO));
    test.answer(Ok(forecast(-3)));
    picture(&mut test, SIZE, "weather");
    test.click("Annan ort");
    test.write("lin");
    picture(&mut test, SIZE, "towns");
}

/// Writes what the window looks like to the folder in `TOREN_PICTURES`, for people to look at.
fn picture(test: &mut Test, size: Size, name: &str) {
    let Ok(folder) = std::env::var("TOREN_PICTURES") else {
        return;
    };
    let mut pixels = alloc::vec![[0; 4]; size.width * size.height];
    test.ui.paint(&mut pixels);
    let mut file = format!("P6 {} {} 255\n", size.width, size.height).into_bytes();
    file.extend(pixels.iter().flat_map(|[r, g, b, _]| [*r, *g, *b]));
    std::fs::write(format!("{folder}/{name}.ppm"), file).unwrap();
}
