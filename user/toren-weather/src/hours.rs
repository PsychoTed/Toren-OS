// SPDX-License-Identifier: MIT OR Apache-2.0
//! Days out of hours, for the services that give the weather hour by hour in UTC.

use crate::{DAYS, Day, Forecast, Now, Sky, Town, round};
use alloc::vec::Vec;

const DAY_S: i64 = 24 * 3600;
/// Whoever sees the day's weather is awake at these hours.
const AWAKE: core::ops::Range<i64> = 7..21;

/// The weather from one time to the next: an hour, and later in the forecast six hours.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Hours {
    /// The start, in seconds since 1970.
    pub from: i64,
    pub temperature: f64,
    pub wind: f64,
    pub sky: Sky,
    /// Millimetres in all the time.
    pub rain: f64,
}

/// `hours` in the order of time. `None` if the forecast does not begin before `now`, or is over.
pub fn forecast(town: &Town, now: i64, hours: &[Hours]) -> Option<Forecast> {
    let begun = hours.partition_point(|hours| hours.from <= now);
    // A forecast can begin with the next hour.
    let current = hours.get(begun.saturating_sub(1))?;
    if (current.from - now).abs() > DAY_S / 2 {
        return None;
    }
    // Days and hours on the town's clocks.
    let local = |time: i64| time + i64::from(town.zone.offset(time).seconds());
    let date = |hours: &Hours| local(hours.from).div_euclid(DAY_S);
    let hour = |hours: &Hours| local(hours.from).rem_euclid(DAY_S) / 3600;
    let today = local(now.max(current.from)).div_euclid(DAY_S);
    let mut days = Vec::new();
    for number in today..today + DAYS as i64 {
        let day: Vec<&Hours> = hours.iter().filter(|h| date(h) == number).collect();
        // The last day can end before its warmest hours. Of today there is always only the rest.
        let is_whole = day.iter().any(|h| hour(h) >= 12);
        if number != today && !is_whole {
            break;
        }
        let awake: Vec<Sky> = day
            .iter()
            .filter(|h| AWAKE.contains(&hour(h)))
            .map(|h| h.sky)
            .collect();
        let all: Vec<Sky> = day.iter().map(|h| h.sky).collect();
        let sky = summary(&awake).or_else(|| summary(&all));
        let temperatures = || day.iter().map(|h| h.temperature);
        days.push(Day {
            // 1970 began on a Thursday.
            weekday: (number + 3).rem_euclid(7) as u8,
            sky: sky.unwrap_or(current.sky),
            high: round(temperatures().fold(f64::MIN, f64::max).max(-999.0)),
            low: round(temperatures().fold(f64::MAX, f64::min).min(999.0)),
            rain: round(day.iter().map(|h| h.rain).sum()),
        });
    }
    let now = Now {
        temperature: round(current.temperature),
        feels_like: None,
        wind: round(current.wind),
        sky: current.sky,
        is_day: is_day(town, now),
    };
    (!days.is_empty()).then_some(Forecast { now, days })
}

/// One kind of weather for all of them: the worst that falls, or else the most common.
fn summary(skies: &[Sky]) -> Option<Sky> {
    /// From the worst.
    const FALLS: [Sky; 8] = [
        Sky::Thunder,
        Sky::FreezingRain,
        Sky::Snow,
        Sky::SnowShowers,
        Sky::Sleet,
        Sky::Rain,
        Sky::Showers,
        Sky::Drizzle,
    ];
    let count = |sky: &Sky| skies.iter().filter(|other| *other == sky).count();
    let worst = FALLS.into_iter().find(|sky| skies.contains(sky));
    worst.or_else(|| skies.iter().max_by_key(|sky| count(sky)).copied())
}

/// Whether the sun is up, to a few minutes: its height over the horizon from the time of the year and of the day.
fn is_day(town: &Town, now: i64) -> bool {
    let day_of_year = (now.rem_euclid(31_556_952) / DAY_S) as f64;
    let tilt = -23.44 * libm::cos((day_of_year + 10.0).to_radians() * 360.0 / 365.24);
    let hours = now.rem_euclid(DAY_S) as f64 / 3600.0;
    let turned = (hours - 12.0) * 15.0 + f64::from(town.longitude) / 10.0;
    let latitude = (f64::from(town.latitude) / 10.0).to_radians();
    let (tilt, turned) = (tilt.to_radians(), turned.to_radians());
    let height = libm::sin(latitude) * libm::sin(tilt)
        + libm::cos(latitude) * libm::cos(tilt) * libm::cos(turned);
    // The air bends the light by 0.8 degrees.
    height > -0.0145
}

/// `2026-12-24T10:00:00Z` in seconds since 1970.
pub fn time(text: &str) -> Option<i64> {
    let (date, clock) = text.strip_suffix('Z')?.split_once('T')?;
    let mut date = date.split('-');
    let mut clock = clock.split(':');
    let mut number = |at_most: i64| {
        let part = date.next().or_else(|| clock.next())?;
        part.parse().ok().filter(|n| (0..=at_most).contains(n))
    };
    let (year, month, day) = (number(9999)?, number(12)?, number(31)?);
    let (hour, minute, second) = (number(23)?, number(59)?, number(60)?);
    let time = toren_time::DateTime {
        year,
        month: month as u8,
        day: day as u8,
        hour: hour as u8,
        minute: minute as u8,
        second: second as u8,
    };
    (year >= 1970 && month > 0 && day > 0).then(|| time.seconds())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::town;

    fn hours(from: &str, temperature: f64, sky: Sky, rain: f64) -> Hours {
        Hours {
            from: time(from).unwrap(),
            temperature,
            wind: 3.4,
            sky,
            rain,
        }
    }

    #[test]
    fn days_are_the_towns_own() {
        // 20:00 UTC is 05:00 the next day in Tokyo, a Friday.
        let tokyo = town("JP\tTokyo\tTokyo").unwrap();
        let all = [
            hours("2026-12-24T14:00:00Z", 1.0, Sky::Snow, 9.0),
            hours("2026-12-24T20:00:00Z", 4.6, Sky::Thunder, 0.3),
            hours("2026-12-25T02:00:00Z", 9.4, Sky::Cloudy, 0.4),
            hours("2026-12-25T03:00:00Z", 8.0, Sky::Clear, 0.0),
            hours("2026-12-25T04:00:00Z", 8.0, Sky::Clear, 0.0),
            hours("2026-12-25T20:00:00Z", -2.6, Sky::Clear, 0.0),
        ];
        let now = time("2026-12-24T21:10:00Z").unwrap();
        let forecast = forecast(&tokyo, now, &all).unwrap();
        assert_eq!((forecast.now.temperature, forecast.now.wind), (5, 3));
        assert_eq!(forecast.now.feels_like, None);
        assert!(!forecast.now.is_day);
        // Thunder came while people slept. The next day has no more than its night.
        let friday = Day {
            weekday: 4,
            sky: Sky::Clear,
            high: 9,
            low: 5,
            rain: 1,
        };
        assert_eq!(forecast.days, [friday]);
        for late in ["2026-12-27T00:00:00Z", "2026-12-23T00:00:00Z"] {
            assert_eq!(super::forecast(&tokyo, time(late).unwrap(), &all), None);
        }
        assert_eq!(super::forecast(&tokyo, now, &[]), None);
    }

    #[test]
    fn the_worst_that_falls_is_the_days_weather() {
        let some = [Sky::Cloudy, Sky::Clear, Sky::Clear];
        assert_eq!(summary(&some), Some(Sky::Clear));
        let some = [Sky::Cloudy, Sky::Drizzle, Sky::Rain, Sky::Cloudy];
        assert_eq!(summary(&some), Some(Sky::Rain));
        assert_eq!(summary(&[]), None);
    }

    #[test]
    fn the_sun_is_up_by_day() {
        for (key, at, is_up) in [
            ("NO\tOslo\tOslo", "2026-12-24T11:00:00Z", true),
            ("NO\tOslo\tOslo", "2026-12-24T07:30:00Z", false),
            ("NO\tOslo\tOslo", "2026-12-24T15:00:00Z", false),
            ("NO\tTromsø\tTroms", "2026-12-24T11:00:00Z", false),
            ("NO\tTromsø\tTroms", "2026-06-24T23:00:00Z", true),
            ("AU\tSydney\tNew South Wales", "2026-12-24T01:00:00Z", true),
            ("AU\tSydney\tNew South Wales", "2026-12-24T12:00:00Z", false),
        ] {
            let town = town(key).expect(key);
            assert_eq!(is_day(&town, time(at).unwrap()), is_up, "{key} {at}");
        }
    }

    #[test]
    fn times_are_read() {
        assert_eq!(time("1970-01-02T00:00:01Z"), Some(DAY_S + 1));
        assert_eq!(time("2026-12-24T10:38:45Z"), Some(1_798_108_725));
        for wrong in [
            "",
            "2026-12-24",
            "2026-12-24T10:00Z",
            "2026-13-24T10:00:00Z",
            "2026-12-24T10:00:00",
            "2026-12-00T10:00:00Z",
            "xTyZ",
        ] {
            assert_eq!(time(wrong), None, "{wrong}");
        }
    }
}
