// SPDX-License-Identifier: MIT OR Apache-2.0
//! The Swedish Meteorological and Hydrological Institute, for the Nordic and Baltic countries.

use super::{Service, degrees, server};
use crate::hours::{Hours, forecast, time};
use crate::{Forecast, Sky, Town, number};
use alloc::format;
use alloc::string::String;
use alloc::vec::Vec;
use serde_json::Value;

pub(super) const SERVICE: Service = Service {
    key: "smhi",
    name: "SMHI",
    licence: "CC BY 4.0",
    nation: Some("SE"),
    // The area goes on into other countries, but not over all of them.
    covered: Some(&["AX", "DK", "EE", "FI", "LT", "LV", "NO", "SE"]),
    agent: None,
    address,
    read,
};

fn address(town: &Town) -> String {
    format!(
        "https://{}/api/category/snow1g/version/1/geotype/point/lon/{}/lat/{}/data.json",
        server("opendata-download-metfcst.smhi.se"),
        degrees(town.longitude),
        degrees(town.latitude)
    )
}

fn read(bytes: &[u8], town: &Town, now: i64) -> Option<Forecast> {
    let answer: Value = serde_json::from_slice(bytes).ok()?;
    let entries = answer.get("timeSeries")?.as_array()?;
    let hours: Vec<Hours> = entries.iter().filter_map(hours).collect();
    forecast(town, now, &hours)
}

/// The rain fell from the start time to the entry's own. A missing value is 9999, which is no [`number`] here.
fn hours(entry: &Value) -> Option<Hours> {
    let data = entry.get("data")?;
    Some(Hours {
        from: time(entry.get("intervalParametersStartTime")?.as_str()?)?,
        temperature: number(data.get("air_temperature")?)?,
        wind: number(data.get("wind_speed")?)?,
        sky: sky(data.get("symbol_code")?)?,
        rain: number(data.get("precipitation_amount_mean")?)?,
    })
}

fn sky(code: &Value) -> Option<Sky> {
    // Whole numbers can be written with a decimal.
    Some(match number(code)? as i32 {
        1 | 2 => Sky::Clear,
        3 | 4 => Sky::PartlyCloudy,
        5 | 6 => Sky::Cloudy,
        7 => Sky::Fog,
        8..=10 => Sky::Showers,
        11 | 21 => Sky::Thunder,
        12..=14 | 22..=24 => Sky::Sleet,
        15..=17 => Sky::SnowShowers,
        18..=20 => Sky::Rain,
        25..=27 => Sky::Snow,
        _ => Sky::Unknown,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{DAYS, town};

    /// In the form of an answer of 2026-12-24, with fewer hours and other numbers.
    const ANSWER: &str = include_str!("../../tests/smhi.json");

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
        // An entry without a value is left out.
        let missing = ANSWER.replacen("\"air_temperature\":3.8", "\"air_temperature\":9999", 1);
        assert_ne!(missing, ANSWER);
        let forecast = read(missing.as_bytes(), &oslo, now).unwrap();
        assert_eq!(forecast.now.temperature, 5);
        for wrong in ["", "{}", "[]", r#"{"timeSeries":[]}"#] {
            assert_eq!(read(wrong.as_bytes(), &oslo, now), None, "{wrong}");
        }
    }
}
