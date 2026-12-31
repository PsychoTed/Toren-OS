// SPDX-License-Identifier: MIT OR Apache-2.0
//! The networks in reach, from what `wpa_supplicant` answers to `BSS`, and as Toren gets them.
//!
//! Anybody nearby chooses these names, so nothing here trusts them.

/// No more than this many go to Toren, the strongest ones.
pub const MAX: usize = 32;
/// The fields that [`parse`] and [`channels`] want: id, frequency, level, flags, name and a line between two networks.
pub const FIELDS: &str = "21885";

#[derive(Clone, Copy, PartialEq, Debug)]
#[repr(u8)]
pub enum Login {
    Open = 0,
    Password = 1,
    /// A login that this guest does not do: WEP, the first WPA, or one with user names.
    Other = 2,
}

#[derive(PartialEq, Debug)]
pub struct Nearby {
    pub name: Vec<u8>,
    pub login: Login,
    /// 0 to 100.
    pub strength: u8,
}

/// Adds the networks of one answer to `found`. Answers the last id in it, `None` if there was none.
pub fn parse(answer: &str, found: &mut Vec<Nearby>) -> Option<u32> {
    let mut last = None;
    let (mut level, mut flags) = (-100, "");
    for line in answer.lines() {
        match line.split_once('=') {
            Some(("id", id)) => {
                last = id.parse().ok().or(last);
                (level, flags) = (-100, "");
            }
            Some(("level", value)) => level = value.parse().unwrap_or(-100),
            Some(("flags", value)) => flags = value,
            Some(("ssid", value)) => {
                let name = plain(value);
                // A hidden network has no name here, or zeros.
                if (1..=32).contains(&name.len()) && name.iter().any(|byte| *byte != 0) {
                    let strength = (level.clamp(-100, -50) + 100) * 2;
                    add(found, name, login(flags), strength as u8);
                }
            }
            _ => {}
        }
    }
    last
}

/// Adds the frequencies of the access points in one answer that have this name. Answers as [`parse`].
pub fn channels(answer: &str, wanted: &[u8], found: &mut Vec<u32>) -> Option<u32> {
    let (mut last, mut frequency) = (None, None);
    for line in answer.lines() {
        match line.split_once('=') {
            Some(("id", id)) => {
                last = id.parse().ok().or(last);
                frequency = None;
            }
            Some(("freq", value)) => frequency = value.parse().ok(),
            Some(("ssid", value)) if plain(value) == wanted => {
                found.extend(frequency.filter(|f| !found.contains(f)));
            }
            _ => {}
        }
    }
    last
}

/// One line for each name and kind of login, with the strongest access point's strength.
fn add(found: &mut Vec<Nearby>, name: Vec<u8>, login: Login, strength: u8) {
    match found
        .iter_mut()
        .find(|old| old.name == name && old.login == login)
    {
        Some(old) => old.strength = old.strength.max(strength),
        None => found.push(Nearby {
            name,
            login,
            strength,
        }),
    }
}

/// `[WPA2-PSK+SAE-CCMP][ESS]`: what `wifi.rs` can join is a password, WPA2 or newer, and CCMP.
fn login(flags: &str) -> Login {
    let mut result = Login::Open;
    for flag in flags.split(['[', ']']) {
        let (kind, rest) = flag.split_once('-').unwrap_or((flag, ""));
        let has = |wanted| rest.split(['-', '+']).any(|part| part == wanted);
        match kind {
            "WPA2" | "RSN" if (has("PSK") || has("SAE")) && has("CCMP") => return Login::Password,
            "WPA" | "WPA2" | "RSN" | "OSEN" | "WEP" => result = Login::Other,
            _ => {}
        }
    }
    result
}

/// Takes back what `printf_encode` in `wpa_supplicant` did.
fn plain(text: &str) -> Vec<u8> {
    let mut out = Vec::new();
    let mut rest = text.as_bytes();
    while let [first, more @ ..] = rest {
        let byte;
        (byte, rest) = match (first, more) {
            (b'\\', [b'x', high, low, more @ ..]) => {
                let digit = |byte: &u8| char::from(*byte).to_digit(16).unwrap_or(0) as u8;
                (digit(high) << 4 | digit(low), more)
            }
            (b'\\', [b'e', more @ ..]) => (0x1b, more),
            (b'\\', [b'n', more @ ..]) => (b'\n', more),
            (b'\\', [b'r', more @ ..]) => (b'\r', more),
            (b'\\', [b't', more @ ..]) => (b'\t', more),
            (b'\\', [same, more @ ..]) | (same, more) => (*same, more),
        };
        out.push(byte);
    }
    out
}

/// How many, then for each: the length of the name, the name, the kind of login and the strength, a byte each but the name.
pub fn encode(mut found: Vec<Nearby>) -> Vec<u8> {
    found.sort_by_key(|network| std::cmp::Reverse(network.strength));
    found.truncate(MAX);
    let mut out = vec![found.len() as u8];
    for network in &found {
        out.push(network.name.len() as u8);
        out.extend(&network.name);
        out.extend([network.login as u8, network.strength]);
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn answers() {
        let mut found = Vec::new();
        let answer = "id=3\nlevel=-60\nflags=[WPA2-PSK-CCMP][ESS]\nssid=home\n====\n\
                      id=4\nlevel=-40\nflags=[WPA2-PSK-CCMP][ESS]\nssid=home\n====\n\
                      id=7\nlevel=-90\nflags=[ESS]\nssid=caf\\xc3\\xa9 \\\\ \\\"=\\n\n====\n\
                      id=9\nlevel=-30\nflags=[WPA2-PSK-CCMP][ESS]\nssid=\n====\n\
                      id=10\nlevel=-30\nflags=[ESS]\nssid=\\x00\\x00\n####\n";
        assert_eq!(parse(answer, &mut found), Some(10));
        assert_eq!(found.len(), 2);
        assert_eq!(found[0].strength, 100);
        assert_eq!(found[1].name, "café \\ \"=\n".as_bytes());
        assert_eq!((found[1].login, found[1].strength), (Login::Open, 20));
        assert_eq!(parse("", &mut found), None);
        let bytes = encode(found);
        assert_eq!(&bytes[..8], b"\x02\x04home\x01\x64");
    }

    #[test]
    fn channels_of_a_name() {
        let answer = "id=3\nfreq=2412\nlevel=-60\nssid=home\n====\n\
                      id=4\nfreq=5180\nssid=home\n====\nid=5\nfreq=2412\nssid=home\n====\n\
                      id=6\nfreq=2437\nssid=cafe\n====\nid=8\nssid=home\n####\n";
        let mut found = Vec::new();
        assert_eq!(channels(answer, b"home", &mut found), Some(8));
        assert_eq!(found, [2412, 5180]);
        assert_eq!(channels("", b"home", &mut found), None);
    }

    #[test]
    fn logins() {
        for (flags, expected) in [
            ("[ESS]", Login::Open),
            ("", Login::Open),
            ("[WPA2-PSK-CCMP][ESS]", Login::Password),
            ("[WPA-PSK-TKIP][WPA2-PSK-CCMP+TKIP][ESS]", Login::Password),
            (
                "[WPA2-PSK+SAE+PSK-SHA256-CCMP][SAE-H2E][ESS]",
                Login::Password,
            ),
            ("[WPA2-SAE-CCMP-preauth][ESS]", Login::Password),
            ("[WPA-PSK-CCMP+TKIP][ESS]", Login::Other),
            ("[WPA2-PSK-TKIP][ESS]", Login::Other),
            ("[WPA2-EAP-CCMP][ESS]", Login::Other),
            ("[WPA2-FT/PSK-CCMP][ESS]", Login::Other),
            ("[WEP][ESS]", Login::Other),
        ] {
            assert_eq!(login(flags), expected, "{flags}");
        }
    }

    #[test]
    fn only_the_strongest_go_to_toren() {
        let found = (0..100).map(|i| Nearby {
            name: vec![b'x'; 32],
            login: Login::Open,
            strength: i,
        });
        let bytes = encode(found.collect());
        assert_eq!(bytes.len(), 1 + MAX * 35);
        assert_eq!((bytes[0], bytes[35]), (32, 99));
    }
}
