// SPDX-License-Identifier: MIT OR Apache-2.0
//! Open-Meteo, which puts the forecasts of many national services together. Its data are free for all uses with
//! attribution, but its server is free only for **non-commercial** use (docs/NETWORK.md).

use super::{Service, degrees, server};
use crate::{DAYS, Day, Forecast, Now, Sky, Town, whole};
use alloc::format;
use alloc::string::String;
use alloc::vec::Vec;
use serde_json::Value;

pub(super) const SERVICE: Service = Service {
    key: "open-meteo",
    name: "Open-Meteo.com",
    licence: "CC BY 4.0",
    nation: None,
    covered: None,
    agent: None,
    address,
    read,
};

fn address(town: &Town) -> String {
    format!(
        "https://{}/v1/forecast?latitude={}&longitude={}\
         &current=temperature_2m,apparent_temperature,weather_code,wind_speed_10m,is_day\
         &daily=weather_code,temperature_2m_max,temperature_2m_min,precipitation_sum\
         &wind_speed_unit=ms&timezone=auto&forecast_days={DAYS}",
        server("api.open-meteo.com"),
        degrees(town.latitude),
        degrees(town.longitude)
    )
}

/// The service has put the days together itself.
fn read(bytes: &[u8], _: &Town, _: i64) -> Option<Forecast> {
    let answer: Value = serde_json::from_slice(bytes).ok()?;
    let (current, daily) = (answer.get("current")?, answer.get("daily")?);
    let now = Now {
        temperature: whole(current.get("temperature_2m")?)?,
        feels_like: Some(whole(current.get("apparent_temperature")?)?),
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

    /// In the form of Open-Meteo's documentation, 2026-12-23.
    const ANSWER: &str = include_str!("../../tests/open-meteo.json");

    fn parse(bytes: &[u8]) -> Option<Forecast> {
        let oslo = crate::town("NO\tOslo\tOslo").unwrap();
        read(bytes, &oslo, 0)
    }

    #[test]
    fn an_answer_is_read() {
        let forecast = parse(ANSWER.as_bytes()).unwrap();
        let now = Now {
            temperature: -3,
            feels_like: Some(-8),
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
}
