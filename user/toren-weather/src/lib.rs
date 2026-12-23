// SPDX-License-Identifier: MIT OR Apache-2.0
//! The weather in a town, for the weather app and later for the desktop's panel. No window here: a caller gives its
//! network capability and gets a [`Forecast`].
//!
//! All that is particular to the source is in this file. It is Open-Meteo, whose data are free for all uses with
//! attribution (CC BY 4.0), but whose server is free only for **non-commercial** use (docs/NETWORK.md). The server gets to
//! know the town, to a tenth of a degree, and the address that every server sees. Nothing marks the user or the installation.
#![cfg_attr(not(test), no_std)]
#![forbid(unsafe_code)]

extern crate alloc;

mod towns;

use alloc::format;
use alloc::string::String;
use alloc::vec::Vec;
use libtoren::Endpoint;
use serde_json::Value;
use toren_net::web::page;
use toren_net::{NO_NAME_SERVER, protocol as np, why};
pub use towns::{TOWNS, Town};

/// What a program that shows the weather must show beside it, with [`LICENCE`].
pub const SOURCE: &str = "Open-Meteo.com";
pub const LICENCE: &str = "CC BY 4.0";

#[cfg(not(feature = "test-server"))]
const SERVER: &str = "api.open-meteo.com";
#[cfg(feature = "test-server")]
const SERVER: &str = "192.0.2.7";
/// Today and the days after it.
pub const DAYS: usize = 7;
/// An answer has about 1 KiB.
const ANSWER_MAX: usize = 16 * 1024;

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Sky {
    Clear,
    PartlyCloudy,
    Cloudy,
    Fog,
    Drizzle,
    Rain,
    FreezingRain,
    Snow,
    Showers,
    SnowShowers,
    Thunder,
    /// A code that did not exist when this was written.
    Unknown,
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct Forecast {
    pub now: Now,
    /// Today first. At least one, at most [`DAYS`].
    pub days: Vec<Day>,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct Now {
    /// Degrees Celsius, like all temperatures here.
    pub temperature: i32,
    pub feels_like: i32,
    /// Metres per second.
    pub wind: i32,
    pub sky: Sky,
    /// The sun is up.
    pub is_day: bool,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct Day {
    /// 0 is Monday.
    pub weekday: u8,
    pub sky: Sky,
    pub high: i32,
    pub low: i32,
    /// Rain and melted snow, in millimetres.
    pub rain: i32,
}

/// Why there is no forecast.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Trouble {
    /// This machine has no network.
    Offline,
    /// The program may not reach the internet.
    NotAllowed,
    /// The server was not found, or does not answer.
    NoAnswer,
    /// The server could not prove who it is. Often because the clock here is wrong.
    Distrusted,
    /// The server answered something else than a forecast.
    Other,
}

/// Asks for the forecast for `town` and waits for it. `net`: a network capability with the right to the internet. Needs a
/// stack of 256 KiB, for TLS.
pub fn fetch(net: Endpoint, town: &Town) -> Result<Forecast, Trouble> {
    let address = address(town);
    let page = page(&address).ok_or(Trouble::Other)?;
    let response = toren_web::get(net, &page, ANSWER_MAX).map_err(trouble)?;
    if response.status != 200 {
        return Err(Trouble::Other);
    }
    parse(&response.body).ok_or(Trouble::Other)
}

fn trouble(code: u32) -> Trouble {
    match code {
        np::ERR_OFFLINE => Trouble::Offline,
        np::ERR_RIGHT => Trouble::NotAllowed,
        np::ERR_TIMEOUT
        | np::ERR_NOT_FOUND
        | np::ERR_REFUSED
        | np::ERR_RESET
        | np::ERR_NOT_CONNECTED
        | NO_NAME_SERVER
        | why::CUT => Trouble::NoAnswer,
        why::UNTRUSTED | why::OTHER_NAME | why::TIME | why::CERTIFICATE => Trouble::Distrusted,
        _ => Trouble::Other,
    }
}

fn address(town: &Town) -> String {
    format!(
        "https://{SERVER}/v1/forecast?latitude={}&longitude={}\
         &current=temperature_2m,apparent_temperature,weather_code,wind_speed_10m,is_day\
         &daily=weather_code,temperature_2m_max,temperature_2m_min,precipitation_sum\
         &wind_speed_unit=ms&timezone=auto&forecast_days={DAYS}",
        degrees(town.latitude),
        degrees(town.longitude)
    )
}

/// Tenths as a decimal number.
fn degrees(tenths: i16) -> String {
    let sign = if tenths < 0 { "-" } else { "" };
    let tenths = tenths.unsigned_abs();
    format!("{sign}{}.{}", tenths / 10, tenths % 10)
}

/// The answer comes from outside, so nothing about it is taken for granted.
fn parse(bytes: &[u8]) -> Option<Forecast> {
    let answer: Value = serde_json::from_slice(bytes).ok()?;
    let (current, daily) = (answer.get("current")?, answer.get("daily")?);
    let now = Now {
        temperature: whole(current.get("temperature_2m")?)?,
        feels_like: whole(current.get("apparent_temperature")?)?,
        wind: whole(current.get("wind_speed_10m")?)?,
        sky: sky(current.get("weather_code")?)?,
        is_day: current.get("is_day")?.as_u64()? != 0,
    };
    let column = |name: &str| daily.get(name)?.as_array();
    let (dates, skies) = (column("time")?, column("weather_code")?);
    let highs = column("temperature_2m_max")?;
    let (lows, rains) = (column("temperature_2m_min")?, column("precipitation_sum")?);
    let day = |index: usize| {
        Some(Day {
            weekday: weekday(dates.get(index)?.as_str()?)?,
            sky: sky(skies.get(index)?)?,
            high: whole(highs.get(index)?)?,
            low: whole(lows.get(index)?)?,
            rain: whole(rains.get(index)?)?,
        })
    };
    // The last days can lack a value.
    let days: Vec<Day> = (0..DAYS).map_while(day).collect();
    (!days.is_empty()).then_some(Forecast { now, days })
}

/// To the nearest whole number. No value here is ever near a thousand.
fn whole(value: &Value) -> Option<i32> {
    let value = value.as_f64().filter(|v| (-999.0..=999.0).contains(v))?;
    Some((value + if value < 0.0 { -0.5 } else { 0.5 }) as i32)
}

/// The codes of WMO's table 4677 that Open-Meteo uses.
fn sky(code: &Value) -> Option<Sky> {
    Some(match code.as_u64()? {
        0 | 1 => Sky::Clear,
        2 => Sky::PartlyCloudy,
        3 => Sky::Cloudy,
        45 | 48 => Sky::Fog,
        51 | 53 | 55 => Sky::Drizzle,
        56 | 57 | 66 | 67 => Sky::FreezingRain,
        61 | 63 | 65 => Sky::Rain,
        71 | 73 | 75 | 77 => Sky::Snow,
        80..=82 => Sky::Showers,
        85 | 86 => Sky::SnowShowers,
        95..=99 => Sky::Thunder,
        _ => Sky::Unknown,
    })
}

/// Of a date `2026-12-23`; 0 is Monday.
fn weekday(date: &str) -> Option<u8> {
    let mut parts = date.split('-').map(|part| part.parse::<u32>().ok());
    let (year, month, day) = (parts.next()??, parts.next()??, parts.next()??);
    let valid =
        (1970..=9999).contains(&year) && (1..=12).contains(&month) && (1..=31).contains(&day);
    if !valid || parts.next().is_some() {
        return None;
    }
    // Sakamoto's method, where 0 is Sunday.
    let shift = [0, 3, 2, 5, 0, 3, 5, 1, 4, 6, 2, 4][month as usize - 1];
    let year = if month < 3 { year - 1 } else { year };
    let sunday = (year + year / 4 - year / 100 + year / 400 + shift + day) % 7;
    Some(((sunday + 6) % 7) as u8)
}

#[cfg(test)]
mod tests {
    use super::*;
    use proptest::prelude::*;

    /// In the form of Open-Meteo's documentation, 2026-12-23.
    const ANSWER: &str = include_str!("../tests/answer.json");

    #[test]
    fn an_answer_is_read() {
        let forecast = parse(ANSWER.as_bytes()).unwrap();
        let now = Now {
            temperature: -3,
            feels_like: -8,
            wind: 5,
            sky: Sky::Snow,
            is_day: false,
        };
        assert_eq!(forecast.now, now);
        assert_eq!(forecast.days.len(), DAYS);
        let first = Day {
            weekday: 2,
            sky: Sky::Snow,
            high: -1,
            low: -7,
            rain: 4,
        };
        assert_eq!(forecast.days[0], first);
        assert_eq!(forecast.days[6].weekday, 1);
    }

    #[test]
    fn a_day_without_a_value_ends_the_list() {
        let missing = ANSWER.replace("-0.9,", "null,");
        assert_eq!(parse(missing.as_bytes()).unwrap().days.len(), 2);
        for wrong in [
            "",
            "{}",
            "[]",
            r#"{"error":true,"reason":"no"}"#,
            &ANSWER.replace("\"2026-12-23\"", "\"yesterday\""),
            &ANSWER.replace("-2.6", "1e300"),
            &ANSWER.replace("-2.6", "\"warm\""),
        ] {
            assert_eq!(parse(wrong.as_bytes()), None, "{wrong}");
        }
    }

    #[test]
    fn dates_have_the_right_weekday() {
        for (date, day) in [
            ("1970-01-01", 3),
            ("2024-02-29", 3),
            ("2026-12-23", 2),
            ("2027-01-01", 4),
        ] {
            assert_eq!(weekday(date), Some(day), "{date}");
        }
        for wrong in [
            "",
            "2026",
            "2026-13-01",
            "2026-12-23-1",
            "2026-12-0",
            "a-b-c",
        ] {
            assert_eq!(weekday(wrong), None, "{wrong}");
        }
    }

    #[test]
    fn the_question_has_the_town_and_nothing_else() {
        let london = TOWNS.iter().find(|town| town.name == "London").unwrap();
        let address = address(london);
        assert!(
            address.contains("latitude=51.5&longitude=-0.1&"),
            "{address}"
        );
        let page = page(&address).unwrap();
        assert!(page.is_secure && page.port == 443);
        assert_eq!(degrees(-584), "-58.4");
        assert_eq!(degrees(0), "0.0");
    }

    #[test]
    fn towns_are_sorted_and_on_earth() {
        for pair in TOWNS.windows(2) {
            assert!(pair[0].country <= pair[1].country, "{pair:?}");
        }
        for (index, town) in TOWNS.iter().enumerate() {
            assert!(town.latitude.abs() < 900 && town.longitude.abs() <= 1800);
            let same = TOWNS[..index].iter().any(|other| other.name == town.name);
            assert!(!same, "{} is there twice", town.name);
        }
    }

    proptest! {
        #[test]
        fn any_bytes_are_survived(
            bytes in proptest::collection::vec(any::<u8>(), 0..200),
            at in 0..ANSWER.len(),
        ) {
            let _ = parse(&bytes);
            let mut answer = ANSWER.as_bytes().to_vec();
            let end = answer.len().min(at + bytes.len());
            answer[at..end].copy_from_slice(&bytes[..end - at]);
            if let Some(forecast) = parse(&answer) {
                prop_assert!((1..=DAYS).contains(&forecast.days.len()));
            }
        }
    }
}
