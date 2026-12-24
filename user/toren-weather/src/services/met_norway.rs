// SPDX-License-Identifier: MIT OR Apache-2.0
//! The Norwegian Meteorological Institute, for the whole world, with the finest forecast in the Nordic countries. It
//! wants to know which program asks, with a place where its makers can be reached. It must not be shown under the name
//! of its own app, Yr (docs/NETWORK.md).

use super::{Service, degrees, server};
use crate::hours::{Hours, forecast, time};
use crate::{Forecast, Sky, Town, number};
use alloc::format;
use alloc::string::String;
use alloc::vec::Vec;
use serde_json::Value;

pub(super) const SERVICE: Service = Service {
    key: "met-norway",
    name: "MET Norway",
    licence: "CC BY 4.0",
    nation: Some("NO"),
    covered: None,
    agent: Some(concat!(
        "TorenOS-Weather/",
        env!("CARGO_PKG_VERSION"),
        " https://github.com/PsychoTed/Toren-OS"
    )),
    address,
    read,
};

fn address(town: &Town) -> String {
    format!(
        "https://{}/weatherapi/locationforecast/2.0/compact?lat={}&lon={}",
        server("api.met.no"),
        degrees(town.latitude),
        degrees(town.longitude)
    )
}

fn read(bytes: &[u8], town: &Town, now: i64) -> Option<Forecast> {
    let answer: Value = serde_json::from_slice(bytes).ok()?;
    let entries = answer.get("properties")?.get("timeseries")?.as_array()?;
    // The last entry has no weather, only the temperature at the end.
    let hours: Vec<Hours> = entries.iter().filter_map(hours).collect();
    forecast(town, now, &hours)
}

fn hours(entry: &Value) -> Option<Hours> {
    let data = entry.get("data")?;
    let instant = data.get("instant")?.get("details")?;
    // An entry with both is followed by another one after an hour.
    let next = data.get("next_1_hours");
    let next = next.or_else(|| data.get("next_6_hours"))?;
    Some(Hours {
        from: time(entry.get("time")?.as_str()?)?,
        temperature: number(instant.get("air_temperature")?)?,
        wind: number(instant.get("wind_speed")?)?,
        sky: sky(next.get("summary")?.get("symbol_code")?.as_str()?),
        rain: number(next.get("details")?.get("precipitation_amount")?)?,
    })
}

/// The names of the service's pictures, such as `lightrainshowers_day`.
fn sky(symbol: &str) -> Sky {
    let name = symbol.split('_').next().unwrap_or("");
    let showers = name.contains("showers");
    match name {
        "clearsky" | "fair" => Sky::Clear,
        "partlycloudy" => Sky::PartlyCloudy,
        "cloudy" => Sky::Cloudy,
        "fog" => Sky::Fog,
        _ if name.contains("thunder") => Sky::Thunder,
        _ if name.contains("sleet") => Sky::Sleet,
        _ if name.contains("snow") && showers => Sky::SnowShowers,
        _ if name.contains("snow") => Sky::Snow,
        _ if name.contains("rain") && showers => Sky::Showers,
        _ if name.contains("rain") => Sky::Rain,
        _ => Sky::Unknown,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{DAYS, town};

    /// In the form of an answer of 2026-12-24, with fewer hours and other numbers.
    const ANSWER: &str = include_str!("../../tests/met-norway.json");

    #[test]
    fn an_answer_is_read() {
        let oslo = town("NO\tOslo\tOslo").unwrap();
        let now = time("2026-12-24T10:30:00Z").unwrap();
        let forecast = read(ANSWER.as_bytes(), &oslo, now).unwrap();
        assert_eq!((forecast.now.temperature, forecast.now.wind), (4, 3));
        assert_eq!((forecast.now.sky, forecast.now.is_day), (Sky::Rain, true));
        assert_eq!(forecast.days.len(), DAYS);
        let today = forecast.days[0];
        assert_eq!((today.weekday, today.sky), (3, Sky::Rain));
        assert_eq!((today.high, today.low, today.rain), (5, 1, 3));
        assert_eq!(forecast.days[1].sky, Sky::SnowShowers);
        for wrong in ["", "{}", "[]", r#"{"properties":{"timeseries":[]}}"#] {
            assert_eq!(read(wrong.as_bytes(), &oslo, now), None, "{wrong}");
        }
    }

    #[test]
    fn every_symbol_is_known() {
        for (symbol, expected) in [
            ("clearsky_night", Sky::Clear),
            ("fair_polartwilight", Sky::Clear),
            ("partlycloudy_day", Sky::PartlyCloudy),
            ("heavyrain", Sky::Rain),
            ("lightrainshowers_day", Sky::Showers),
            ("lightssnowshowersandthunder_day", Sky::Thunder),
            ("lightsleetshowers_night", Sky::Sleet),
            ("heavysnow", Sky::Snow),
            ("snowshowers_day", Sky::SnowShowers),
            ("frogs", Sky::Unknown),
        ] {
            assert_eq!(sky(symbol), expected, "{symbol}");
        }
    }
}
