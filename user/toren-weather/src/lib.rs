// SPDX-License-Identifier: MIT OR Apache-2.0
//! The weather in a town, for the weather app and later for the desktop's panel. No window here: a caller chooses a
//! [`Town`] and one of the [`SERVICES`] that cover it, gives its network capability and gets a [`Forecast`].
#![cfg_attr(not(test), no_std)]
#![forbid(unsafe_code)]

extern crate alloc;

mod hours;
mod services;
mod towns;

use alloc::vec::Vec;
use libtoren::{Endpoint, clock_get, unix_time_ns};
use serde_json::Value;
use toren_net::web::page;
use toren_net::{NO_NAME_SERVER, SECOND, protocol as np, why};
use toren_time::DateTime;
use toren_web::Response;

pub use services::{SERVICES, Service, service};
pub use towns::{Country, TOWNS_LICENCE, TOWNS_SOURCE, Town, countries, fold, town};

/// Today and the days after it.
pub const DAYS: usize = 7;
/// The longest answers, SMHI's, have about 80 KiB.
const ANSWER_MAX: usize = 256 * 1024;
/// So many answers are kept while they last.
const KEPT: usize = 8;
/// No answer is kept longer than this, whatever its service says.
const LASTS_MAX_S: i64 = 3 * 3600;

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Sky {
    Clear,
    PartlyCloudy,
    Cloudy,
    Fog,
    Drizzle,
    Rain,
    FreezingRain,
    Sleet,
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
    /// Not every service says it.
    pub feels_like: Option<i32>,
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

/// Asks the services, and keeps their answers for as long as they say that there will be nothing new. Their terms want
/// that, also when the user goes back and forth between towns.
pub struct Asker {
    net: Endpoint,
    kept: Vec<Kept>,
}

struct Kept {
    town: Town,
    service: &'static Service,
    forecast: Forecast,
    /// On the clock that counts from the start of the machine.
    until_ns: u64,
}

impl Asker {
    /// `net`: a network capability with the right to the internet.
    pub fn new(net: Endpoint) -> Self {
        let kept = Vec::new();
        Self { net, kept }
    }

    /// The forecast for `town` from `service`. Waits for the answer. Needs a stack of 256 KiB, for TLS.
    pub fn ask(&mut self, town: &Town, service: &'static Service) -> Result<Forecast, Trouble> {
        let now_ns = clock_get().map_err(|_| Trouble::Other)?;
        if let Some(forecast) = self.known(town, service, now_ns) {
            return Ok(forecast);
        }
        let address = (service.address)(town);
        let page = page(&address).ok_or(Trouble::Other)?;
        let response = toren_web::get(self.net, &page, service.agent, ANSWER_MAX);
        let response = response.map_err(trouble)?;
        if response.status != 200 {
            return Err(Trouble::Other);
        }
        let now = unix_time_ns().map_err(|_| Trouble::Other)? / SECOND;
        let forecast = (service.read)(&response.body, town, now as i64).ok_or(Trouble::Other)?;
        let until_ns = now_ns.saturating_add(lasts_s(&response) * SECOND);
        self.keep(town, service, &forecast, until_ns);
        Ok(forecast)
    }

    fn known(&mut self, town: &Town, service: &Service, now_ns: u64) -> Option<Forecast> {
        self.kept.retain(|kept| kept.until_ns > now_ns);
        let mut kept = self.kept.iter();
        let same = kept.find(|kept| kept.town == *town && kept.service == service)?;
        Some(same.forecast.clone())
    }

    fn keep(&mut self, town: &Town, service: &'static Service, forecast: &Forecast, until_ns: u64) {
        if self.kept.len() == KEPT {
            self.kept.remove(0);
        }
        self.kept.push(Kept {
            town: *town,
            service,
            forecast: forecast.clone(),
            until_ns,
        });
    }
}

/// How long the server says that its answer is the newest one: from its own `Date` to `Expires`.
fn lasts_s(response: &Response) -> u64 {
    let time = |name| response.header(name).and_then(http_date);
    match (time("date"), time("expires")) {
        (Some(date), Some(expires)) => (expires - date).clamp(0, LASTS_MAX_S) as u64,
        _ => 0,
    }
}

/// `Thu, 24 Dec 2026 10:38:45 GMT` in seconds since 1970.
fn http_date(text: &str) -> Option<i64> {
    const MONTHS: &str = "JanFebMarAprMayJunJulAugSepOctNovDec";
    let mut words = text.split_once(", ")?.1.split(' ');
    let day = words.next()?.parse().ok()?;
    let month = words.next().filter(|month| month.len() == 3)?;
    let month = MONTHS.find(month).filter(|at| at % 3 == 0)? / 3 + 1;
    let year = words.next()?.parse().ok()?;
    let mut clock = words.next()?.split(':').map(|part| part.parse().ok());
    let (hour, minute, second) = (clock.next()??, clock.next()??, clock.next()??);
    let valid = (1970..=9999).contains(&year)
        && (1..=31).contains(&day)
        && (hour, minute, second) <= (23, 59, 60)
        && minute <= 59
        && second <= 60;
    let time = DateTime {
        year,
        month: month as u8,
        day,
        hour,
        minute,
        second,
    };
    valid.then(|| time.seconds())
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

/// A number that a temperature, a wind or an amount of rain can be.
fn number(value: &Value) -> Option<f64> {
    value.as_f64().filter(|v| (-999.0..=999.0).contains(v))
}

/// To the nearest whole number.
fn whole(value: &Value) -> Option<i32> {
    number(value).map(round)
}

fn round(value: f64) -> i32 {
    (value + if value < 0.0 { -0.5 } else { 0.5 }) as i32
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn an_answer_is_kept_until_there_can_be_a_new_one() {
        let mut asker = Asker::new(Endpoint(libtoren::Handle::from_raw(1).unwrap()));
        let towns = countries()[0].search("");
        let now = Now {
            temperature: 1,
            feels_like: None,
            wind: 2,
            sky: Sky::Clear,
            is_day: true,
        };
        let forecast = Forecast {
            now,
            days: Vec::new(),
        };
        let [first, second, ..] = &SERVICES;
        asker.keep(&towns[0], first, &forecast, 100);
        assert_eq!(asker.known(&towns[0], first, 99), Some(forecast.clone()));
        assert_eq!(asker.known(&towns[1], first, 99), None);
        assert_eq!(asker.known(&towns[0], second, 99), None);
        assert_eq!(asker.known(&towns[0], first, 100), None);
        assert!(asker.kept.is_empty());
        for town in towns.iter().cycle().take(3 * KEPT) {
            asker.keep(town, first, &forecast, 200);
        }
        assert_eq!(asker.kept.len(), KEPT);
    }

    #[test]
    fn dates_of_servers_are_read() {
        assert_eq!(http_date("Thu, 01 Jan 1970 00:00:09 GMT"), Some(9));
        assert_eq!(
            http_date("Thu, 24 Dec 2026 10:38:45 GMT"),
            Some(1_798_108_725)
        );
        for wrong in [
            "",
            "0",
            "-1",
            "Thu, 24 Foo 2026 10:38:45 GMT",
            "Thu, 24 anF 2026 10:38:45 GMT",
            "Thu, 24 Dec 2026 10:38",
            "Thu, 44 Dec 2026 10:38:45 GMT",
            "Thu, 24 Dec 2026 30:38:45 GMT",
        ] {
            assert_eq!(http_date(wrong), None, "{wrong}");
        }
    }
}
