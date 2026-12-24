// SPDX-License-Identifier: MIT OR Apache-2.0
//! The countries and towns to choose from, and the search among them. All of it is in the program, so that nobody
//! outside is told what the user looks for. `towns.txt` is made by `tools/towns.py`, and says itself how it is written.

use alloc::format;
use alloc::string::String;
use alloc::vec::Vec;
use toren_time::Zone;

const TOWNS: &str = include_str!("towns.txt");

/// What a program that shows the towns must show with them.
pub const TOWNS_SOURCE: &str = "GeoNames";
pub const TOWNS_LICENCE: &str = "CC BY 4.0";

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct Town {
    /// As its own country writes it, in Latin letters, where that is known.
    pub name: &'static str,
    /// The country, ISO 3166-1.
    pub country: &'static str,
    /// The part of the country, for towns that share a name. Can be empty.
    pub region: &'static str,
    /// Tenths of a degree, north and east: about 10 km, which is all that a weather service gets to know.
    pub latitude: i16,
    pub longitude: i16,
    pub zone: Zone,
}

#[derive(Clone, Copy, Debug)]
pub struct Country {
    /// ISO 3166-1.
    pub code: &'static str,
    /// The rest of its first line.
    names: &'static str,
    /// The lines after the first.
    lines: &'static str,
}

/// All countries, by their code.
pub fn countries() -> Vec<Country> {
    let countries = TOWNS.split("\n=").skip(1);
    let country = |text: &'static str| {
        let (first, lines) = text.split_once('\n')?;
        let (code, names) = first.split_once('\t')?;
        Some(Country { code, names, lines })
    };
    countries.filter_map(country).collect()
}

/// The town that [`Town::key`] was made from, if it is still there.
pub fn town(key: &str) -> Option<Town> {
    let mut fields = key.split('\t');
    let (code, name, region) = (fields.next()?, fields.next()?, fields.next()?);
    let mut number = || fields.next()?.parse::<i16>().ok();
    let position = (number(), number());
    let country = countries().into_iter().find(|c| c.code == code)?;
    let towns = country.towns().map(|(town, _)| town);
    let same: Vec<Town> = towns
        .filter(|town| town.name == name && town.region == region)
        .collect();
    let there = |town: &&Town| position == (Some(town.latitude), Some(town.longitude));
    // In a later version of the list it can have moved a little.
    same.iter().find(there).or(same.first()).copied()
}

impl Town {
    /// Names the town in a file, also for the next version of the list.
    pub fn key(&self) -> String {
        let (latitude, longitude) = (self.latitude, self.longitude);
        format!(
            "{}\t{}\t{}\t{latitude}\t{longitude}",
            self.country, self.name, self.region
        )
    }
}

impl Country {
    /// Its name in the language with this tag, or in English.
    pub fn name(&self, language: &str) -> &'static str {
        let column: usize = match language {
            "sv" => 1,
            "de" => 2,
            "fr" => 3,
            _ => 0,
        };
        let mut names = self.names.split('\t');
        let english = names.next().unwrap_or("");
        let own = column.checked_sub(1).and_then(|skipped| names.nth(skipped));
        own.filter(|name| !name.is_empty()).unwrap_or(english)
    }

    /// Whether a search for `text`, which [`fold`] made, finds the country: by its name in the language, or in English.
    pub fn matches(&self, language: &str, text: &str) -> bool {
        [self.name(language), self.name("en")]
            .iter()
            .any(|name| place(&fold(name), text).is_some())
    }

    /// Whether clocks in the country follow the zone.
    pub fn has(&self, zone: Zone) -> bool {
        let mut lines = self.lines.lines().map_while(|line| line.strip_prefix('@'));
        lines.any(|name| Zone::from_name(name) == Some(zone))
    }

    /// The towns that a search for `text`, which [`fold`] made, finds: first those whose name begins like it, and the
    /// largest of them first.
    pub fn search(&self, text: &str) -> Vec<Town> {
        let mut found: Vec<(bool, Town)> = self
            .towns()
            .filter_map(|(town, others)| {
                // The other names have been folded already.
                let own = fold(town.name);
                let names = others.split('|').chain([own.as_str()]);
                let begins = names.filter_map(|name| place(name, text)).max()?;
                Some((begins, town))
            })
            .collect();
        found.sort_by_key(|(begins, _)| !begins);
        found.into_iter().map(|(_, town)| town).collect()
    }

    /// The towns, the largest first, with their other names.
    fn towns(&self) -> impl Iterator<Item = (Town, &'static str)> + use<> {
        let of = |mark| self.lines.lines().filter_map(move |l| l.strip_prefix(mark));
        let zones: Vec<Zone> = of('@')
            .map(|name| Zone::from_name(name).unwrap_or(Zone::UTC))
            .collect();
        let regions: Vec<&'static str> = of('+').collect();
        let country = self.code;
        let lines = self.lines.lines();
        lines.filter_map(move |line| {
            let mut fields = line.split('\t');
            let names = fields.next()?;
            let (name, others) = names.split_once('|').unwrap_or((names, ""));
            // The lines of zones and regions end here: they have one field.
            let (latitude, longitude) =
                (fields.next()?.parse().ok()?, fields.next()?.parse().ok()?);
            let mut number = || fields.next()?.parse::<usize>().ok();
            let (region, zone) = (number(), number().unwrap_or(0));
            let town = Town {
                name,
                country,
                region: region.and_then(|r| regions.get(r).copied()).unwrap_or(""),
                latitude,
                longitude,
                zone: *zones.get(zone)?,
            };
            Some((town, others))
        })
    }
}

/// Whether `text` is at the start of `name` (`true`) or of a later word in it (`false`).
fn place(name: &str, text: &str) -> Option<bool> {
    if name.starts_with(text) {
        return Some(true);
    }
    let mut words = name.match_indices(|ch: char| !ch.is_alphanumeric());
    words
        .any(|(at, mark)| name[at + mark.len()..].starts_with(text))
        .then_some(false)
}

/// `text` as the search compares it: in small letters, without the marks and signs that a user may leave out.
pub fn fold(text: &str) -> String {
    let mut folded = String::with_capacity(text.len());
    for letter in text.chars().flat_map(char::to_lowercase) {
        match letter {
            'a'..='z' | ' ' => folded.push(letter),
            '-' | '–' => folded.push(' '),
            // Signs in words, and marks that stand for themselves.
            '\'' | '’' | '‘' | 'ʻ' | 'ʼ' | '`' | '\u{300}'..='\u{36f}' => {}
            _ if letter.is_ascii() => folded.push(letter),
            _ => match plain(letter) {
                Some(plain) => folded.push_str(plain),
                None => folded.push(letter),
            },
        }
    }
    folded.truncate(folded.trim_end().len());
    folded.drain(..folded.len() - folded.trim_start().len());
    folded
}

/// The letter without its marks, for the Latin letters that have them.
fn plain(letter: char) -> Option<&'static str> {
    let groups = TOWNS.lines().skip_while(|line| line.starts_with('#'));
    let mut groups = groups.map_while(|line| line.strip_prefix('~')?.split_once('\t'));
    groups
        .find(|(_, letters)| letters.contains(letter))
        .map(|(plain, _)| plain)
}

#[cfg(test)]
mod tests {
    use super::*;
    use proptest::prelude::*;

    fn country(code: &str) -> Country {
        *countries().iter().find(|c| c.code == code).unwrap()
    }

    fn first(code: &str, typed: &str) -> &'static str {
        country(code)
            .search(&fold(typed))
            .first()
            .map_or("", |t| t.name)
    }

    #[test]
    fn every_line_is_read_and_on_earth() {
        let countries = countries();
        assert!(countries.len() > 240);
        let mut count = 0;
        for country in &countries {
            assert!(!country.name("sv").is_empty());
            for zone in country.lines.lines().filter_map(|l| l.strip_prefix('@')) {
                assert!(Zone::from_name(zone).is_some(), "{zone}");
            }
            for (town, _) in country.towns() {
                assert!(town.latitude.abs() <= 900 && town.longitude.abs() <= 1800);
                assert!(!town.name.is_empty());
                count += 1;
            }
        }
        let tabs = TOWNS.lines().filter(|l| l.matches('\t').count() >= 3);
        let countries = tabs.clone().filter(|l| l.starts_with('=')).count();
        assert_eq!(count, tabs.count() - countries);
        assert!(count > 90_000);
    }

    #[test]
    fn a_search_finds_towns_as_people_write_them() {
        for (code, typed, name) in [
            ("SE", "malmo", "Malmö"),
            ("SE", "GÖTEB", "Göteborg"),
            ("SE", "Gothenburg", "Göteborg"),
            ("SE", "borlange", "Borlänge"),
            ("DE", "munich", "München"),
            ("DE", "Frankfurt am", "Frankfurt am Main"),
            ("DE", "muenchen", "München"),
            ("IT", "Florens", "Firenze"),
            ("DK", "köpenhamn", "København"),
            ("PL", "lodz", "Łódź"),
            ("VN", "ha noi", "Hà Nội"),
            ("CN", "xian", "Xi’an"),
            ("US", "New york", "New York"),
            ("BR", " sao paulo ", "São Paulo"),
            ("AX", "marieh", "Mariehamn"),
            ("SE", "qqq", ""),
        ] {
            assert_eq!(first(code, typed), name, "{code} {typed}");
        }
        // The largest first when nothing is typed, and the start of a name before the start of a later word.
        assert_eq!(first("JP", ""), "Tokyo");
        let found = country("US").search("lake");
        assert!(found[0].name.starts_with("Lake"));
        assert!(found.iter().any(|t| t.name == "Salt Lake City"));
    }

    #[test]
    fn towns_of_one_name_are_told_apart_and_found_again() {
        let found = country("US").search("springfield");
        let regions: Vec<_> = found.iter().map(|t| t.region).collect();
        assert!(regions.contains(&"Illinois") && regions.contains(&"Missouri"));
        for wanted in &found {
            assert_eq!(town(&wanted.key()), Some(*wanted));
        }
        let moved = town("NO\tOslo\tOslo\t1\t2").unwrap();
        assert_eq!((moved.name, moved.latitude), ("Oslo", 599));
        for wrong in ["", "Oslo", "NO\tOslo", "NO\tAtlantis\tOslo", "\t\t"] {
            assert_eq!(town(wrong), None, "{wrong}");
        }
    }

    #[test]
    fn countries_have_names_in_the_languages() {
        let sweden = country("SE");
        let names = ["en", "sv", "de", "fr", "xx"].map(|language| sweden.name(language));
        assert_eq!(names, ["Sweden", "Sverige", "Schweden", "Suède", "Sweden"]);
        assert!(sweden.matches("sv", "sver") && sweden.matches("sv", "swe"));
        assert!(!sweden.matches("sv", "suede"));
        let stockholm = Zone::from_name("Europe/Stockholm").unwrap();
        assert!(sweden.has(stockholm) && !country("DE").has(stockholm));
    }

    proptest! {
        #[test]
        fn any_text_can_be_typed(typed in "\\PC{0,12}") {
            let folded = fold(&typed);
            prop_assert_eq!(&fold(&folded), &folded);
            for town in country("SE").search(&folded) {
                prop_assert_eq!(town.country, "SE");
            }
        }
    }
}
