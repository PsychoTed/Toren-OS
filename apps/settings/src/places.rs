// SPDX-License-Identifier: MIT OR Apache-2.0
//! The cities of the page Date and time, in the user's language, and the search among them.
//! `places.txt` is made by `tools/places.py`.

use alloc::string::String;
use alloc::vec::Vec;
use toren_time::Zone;

const PLACES: &str = include_str!("places.txt");

pub struct Place {
    pub zone: Zone,
    pub city: &'static str,
    /// Empty for UTC.
    pub country: &'static str,
    /// What a search looks in: the names in the user's language and in English, and the zone's.
    names: [String; 5],
}

/// All the places, sorted by city. `language` is "en", "sv", "de" or "fr".
pub fn places(language: &str) -> Vec<Place> {
    let column = match language {
        "sv" => 1,
        "de" => 2,
        "fr" => 3,
        _ => 0,
    };
    // The names after the key of a line: in English, and in the language unless it is the same.
    let names = |line: &'static str, keys| {
        let mut names = line.split('\t').skip(keys);
        let english = names.next().unwrap_or("");
        let own = match column {
            0 => "",
            _ => names.nth(column - 1).unwrap_or(""),
        };
        (english, if own.is_empty() { english } else { own })
    };
    let lines = || PLACES.lines().filter(|line| !line.starts_with('#'));
    let countries: Vec<_> = lines()
        .take_while(|line| !line.is_empty())
        .map(|line| (line.split('\t').next().unwrap_or(""), names(line, 1)))
        .collect();
    let place = |zone: Zone, (english, city), (country_english, country)| Place {
        zone,
        city,
        country,
        names: [city, english, country, country_english, zone.name()].map(fold),
    };
    let mut places: Vec<_> = lines()
        .skip_while(|line| !line.is_empty())
        .filter_map(|line| {
            let mut keys = line.split('\t');
            let zone = Zone::from_name(keys.next()?)?;
            let code = keys.next()?;
            let country = countries.iter().find(|country| country.0 == code)?.1;
            Some(place(zone, names(line, 2), country))
        })
        .collect();
    places.push(place(Zone::UTC, ("UTC", "UTC"), ("", "")));
    // Å, Ä and Ö are letters of their own in Swedish, last in the alphabet.
    let own_letters = language == "sv";
    places.sort_by_cached_key(|place| {
        let folded = fold(place.city);
        match place.city.chars().next() {
            Some('Å') if own_letters => (1, folded),
            Some('Ä') if own_letters => (2, folded),
            Some('Ö') if own_letters => (3, folded),
            _ => (0, folded),
        }
    });
    places
}

impl Place {
    /// Whether a word of a name begins like `text`, which [`fold`] made.
    pub fn matches(&self, text: &str) -> bool {
        self.names.iter().any(|name| {
            let mut word_begins = true;
            name.char_indices().any(|(at, ch)| {
                let here = word_begins && name[at..].starts_with(text);
                word_begins = !ch.is_alphanumeric();
                here
            })
        })
    }
}

/// `text` in lower case and without the marks that a user may leave out.
pub fn fold(text: &str) -> String {
    text.chars()
        .flat_map(char::to_lowercase)
        .map(|ch| match ch {
            'à'..='å' | 'ā' | 'ă' => 'a',
            'ç' | 'č' | 'ć' => 'c',
            'è'..='ë' | 'ē' | 'ě' => 'e',
            'ì'..='ï' | 'ī' | 'ı' => 'i',
            'ñ' => 'n',
            'ò'..='ö' | 'ø' | 'ō' => 'o',
            'ş' | 'š' | 'ș' => 's',
            'ù'..='ü' | 'ū' => 'u',
            'ý' => 'y',
            '_' => ' ',
            '’' => '\'',
            ch => ch,
        })
        .collect()
}
