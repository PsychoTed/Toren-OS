// SPDX-License-Identifier: MIT OR Apache-2.0
//! The weather services to choose from. Each has a file of its own with all that is particular to it. A new one needs
//! that file and a line in [`SERVICES`]; docs/NETWORK.md says what its terms must allow.

mod met_norway;
mod open_meteo;
mod smhi;

use crate::{Forecast, Town};
use alloc::format;
use alloc::string::String;

/// The ones that cover a town are offered in this order. The first covers the whole world and is used until the user
/// chooses another one.
pub static SERVICES: [Service; 3] = [open_meteo::SERVICE, met_norway::SERVICE, smhi::SERVICE];

/// A weather service. A question to it has the town, to a tenth of a degree. The service also sees the address that
/// every server sees. Nothing marks the user or the installation.
pub struct Service {
    /// Names it in a file.
    pub key: &'static str,
    /// What a program that shows its forecast must show beside it, with `licence`.
    pub name: &'static str,
    pub licence: &'static str,
    /// The country whose national weather service it is.
    pub nation: Option<&'static str>,
    /// The countries that it covers whole. `None` is the whole world.
    pub(crate) covered: Option<&'static [&'static str]>,
    /// What the service gets to know about the program that asks, where it wants that.
    pub agent: Option<&'static str>,
    pub(crate) address: fn(&Town) -> String,
    /// Reads an answer about the town at a time, in seconds since 1970. It comes from outside, so nothing about it is
    /// taken for granted.
    pub(crate) read: fn(&[u8], &Town, i64) -> Option<Forecast>,
}

impl Service {
    pub fn covers(&self, town: &Town) -> bool {
        self.covered.is_none_or(|all| all.contains(&town.country))
    }
}

impl PartialEq for Service {
    fn eq(&self, other: &Self) -> bool {
        self.key == other.key
    }
}

impl core::fmt::Debug for Service {
    fn fmt(&self, f: &mut core::fmt::Formatter<'_>) -> core::fmt::Result {
        f.write_str(self.key)
    }
}

/// The service with this [`Service::key`].
pub fn service(key: &str) -> Option<&'static Service> {
    SERVICES.iter().find(|service| service.key == key)
}

/// The server to ask. The test build asks the one of apps/check-weather.py.
const fn server(name: &'static str) -> &'static str {
    if cfg!(feature = "test-server") {
        "192.0.2.7"
    } else {
        name
    }
}

/// Tenths as a decimal number.
fn degrees(tenths: i16) -> String {
    let sign = if tenths < 0 { "-" } else { "" };
    let tenths = tenths.unsigned_abs();
    format!("{sign}{}.{}", tenths / 10, tenths % 10)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{DAYS, town};
    use proptest::prelude::*;
    use toren_net::web::page;

    /// An answer in the form of each service, and a time at which it is new.
    const ANSWERS: [(&str, i64); 3] = [
        (include_str!("../tests/open-meteo.json"), 1_798_062_300),
        (include_str!("../tests/met-norway.json"), 1_798_108_200),
        (include_str!("../tests/smhi.json"), 1_798_108_200),
    ];

    #[test]
    fn a_question_has_the_town_and_nothing_else() {
        let london = town("GB\tLondon\tEngland").unwrap();
        for service in &SERVICES {
            let address = (service.address)(&london);
            let page = page(&address).unwrap();
            assert!(page.is_secure && page.port == 443);
            assert!(address.contains("51.5") && address.contains("-0.1"));
            assert!(!address.contains("London"));
        }
        assert_eq!(degrees(-584), "-58.4");
        assert_eq!(degrees(0), "0.0");
    }

    #[test]
    fn a_service_is_offered_where_it_covers_the_town() {
        let offered = |key| {
            let town = town(key).unwrap();
            let covering = SERVICES.iter().filter(move |s| s.covers(&town));
            covering.map(|s| s.key).collect::<alloc::vec::Vec<_>>()
        };
        assert_eq!(
            offered("NO\tOslo\tOslo"),
            ["open-meteo", "met-norway", "smhi"]
        );
        assert_eq!(offered("JP\tTokyo\tTokyo"), ["open-meteo", "met-norway"]);
        assert!(SERVICES[0].covered.is_none());
        for service in &SERVICES {
            assert_eq!(super::service(service.key), Some(service));
        }
        assert_eq!(super::service("yr"), None);
    }

    proptest! {
        #[test]
        fn any_bytes_are_survived(
            bytes in proptest::collection::vec(any::<u8>(), 0..200),
            at in 0..3000_usize,
        ) {
            let oslo = town("NO\tOslo\tOslo").unwrap();
            for (service, (answer, now)) in SERVICES.iter().zip(ANSWERS) {
                let _ = (service.read)(&bytes, &oslo, now);
                let mut answer = answer.as_bytes().to_vec();
                let at = at % answer.len();
                let end = answer.len().min(at + bytes.len());
                answer[at..end].copy_from_slice(&bytes[..end - at]);
                if let Some(forecast) = (service.read)(&answer, &oslo, now) {
                    prop_assert!((1..=DAYS).contains(&forecast.days.len()));
                }
            }
        }
    }
}
