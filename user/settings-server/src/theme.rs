// SPDX-License-Identifier: MIT OR Apache-2.0
//! Bounded, allocation-free theme documents. No paths or other settings.
#![forbid(unsafe_code)]

use crate::document::{MAX_FILE, Output};
use toren_settings::reader::Rejection;
use toren_settings::theme_text::{self, field};
use toren_settings::{
    Appearance, Key, Status, ThemeId, ThemeReport, ThemeResult, Values, defaults,
};

const METADATA: usize = 60;
const _: () = assert!(Key::ALL.len() <= METADATA);

pub fn export(id: ThemeId, v: &Values, bytes: &mut [u8]) -> Option<usize> {
    serialize(id, v, None, bytes)
}

/// This boundary accepts only the reader's fixed numeric schema. Foreign
/// text, names and metadata never enter the private settings directory.
pub fn import(
    id: ThemeId,
    record: &[u8; toren_settings::reader::SIZE],
    bytes: &mut [u8],
) -> Option<usize> {
    let candidate = toren_settings::reader::validate(record)?;
    let mut values = defaults();
    for value in candidate.settings() {
        values[value.key() as usize] = value;
    }
    serialize(id, &values, candidate.panel_height, bytes)
}

fn serialize(id: ThemeId, v: &Values, height: Option<u8>, bytes: &mut [u8]) -> Option<usize> {
    let mut out = Output { bytes, len: 0 };
    theme_text::write(&mut out, id, id.name(), "", v, height).ok()?;
    Some(out.len)
}

fn string<'a>(raw: &'a str, reason: &mut Rejection) -> Option<&'a str> {
    let s = raw.strip_prefix('"')?.strip_suffix('"')?;
    if s.len() > 128 {
        *reason = Rejection::StringTooLong;
        return None;
    }
    (!s.contains(['"', '\\']) && !s.chars().any(char::is_control)).then_some(s)
}

fn integer(text: &str, reason: &mut Rejection) -> Option<i64> {
    let digits = text.strip_prefix(['+', '-']).unwrap_or(text);
    if digits.len() > 1 && digits.starts_with('0') {
        return None;
    }
    match text.parse::<i64>() {
        Ok(n) => Some(n),
        Err(e) => {
            use core::num::IntErrorKind::{NegOverflow, PosOverflow};
            if matches!(e.kind(), PosOverflow | NegOverflow)
                && digits.bytes().all(|d| d.is_ascii_digit())
            {
                *reason = Rejection::IntegerOverflow;
            }
            None
        }
    }
}

fn parse(
    id: &mut Option<ThemeId>,
    bytes: &[u8],
    report: &mut ThemeReport,
    panel: &mut Option<u8>,
    reason: &mut Rejection,
) -> Option<Values> {
    if bytes.len() > MAX_FILE {
        *reason = Rejection::FileTooLarge;
        return None;
    }
    let mut values = defaults();
    let mut section = "";
    let mut groups = 0u32;
    // One bit per key, and from METADATA one per text field of [theme].
    let mut seen = 0u64;
    for (i, line) in core::str::from_utf8(bytes).ok()?.lines().enumerate() {
        report.line = i as u32 + 1;
        if line.chars().any(|c| c.is_control() && c != '\t') {
            return None;
        }
        let mut quoted = false;
        let mut end = line.len();
        for (pos, b) in line.bytes().enumerate() {
            match b {
                b'"' => quoted = !quoted,
                b'#' if !quoted => {
                    end = pos;
                    break;
                }
                _ => {}
            }
        }
        if quoted {
            return None;
        }
        let line = line[..end].trim();
        if line.is_empty() {
            continue;
        }
        if let Some(name) = line.strip_prefix('[').and_then(|s| s.strip_suffix(']')) {
            let bit = 1
                << ["theme", "colors", "shape", "glass", "wallpaper", "terminal"]
                    .iter()
                    .position(|&s| s == name)?;
            if groups & bit != 0 {
                return None;
            }
            groups |= bit;
            section = name;
            continue;
        }
        let (name, raw) = line.split_once('=')?;
        let (name, raw) = (name.trim(), raw.trim());
        if section == "theme"
            && let Some(n) = ["id", "name", "author", "license"]
                .iter()
                .position(|&s| s == name)
        {
            let bit = 1u64 << (METADATA + n);
            let text = string(raw, reason)?;
            if seen & bit != 0 {
                return None;
            }
            if n == 0 {
                let found = ThemeId::new(text)?;
                if *id.get_or_insert(found) != found {
                    return None;
                }
            }
            seen |= bit;
            continue;
        }
        // The design reserves these fields. Validate them and tell the user
        // which ones have no renderer, without introducing new settings.
        if let Some(i) = toren_settings::RESERVED_FIELDS
            .iter()
            .position(|&pair| pair == (section, name))
        {
            let bit = 1 << i;
            if report.unused & bit != 0 {
                return None;
            }
            match name {
                "panel_height" => {
                    let n = integer(raw, reason)?;
                    let height = n.clamp(24, 64);
                    *panel = Some(height as u8);
                    if n != height {
                        report.clamped[2] = Some(height as u8);
                    }
                }
                "kind" => {
                    if !matches!(string(raw, reason)?, "solid" | "gradient") {
                        return None;
                    }
                }
                _ => {
                    let rgb = string(raw, reason)?.strip_prefix('#')?;
                    if rgb.len() != 6 || !rgb.bytes().all(|c| c.is_ascii_hexdigit()) {
                        return None;
                    }
                }
            }
            report.unused |= bit;
            continue;
        }
        let key = Key::ALL
            .into_iter()
            .find(|k| k.is_theme() && field(*k) == (section, name))?;
        let bit = 1u64 << key as usize;
        if seen & bit != 0 {
            return None;
        }
        seen |= bit;
        let text = if key.quoted() {
            string(raw, reason)?
        } else {
            raw
        };
        let text = match (key, text) {
            (Key::Theme, "toren-night") => "night",
            (Key::Theme, "toren-day") => "day",
            _ => text,
        };
        if matches!(key, Key::GlassOpacity | Key::CornerRadius) {
            let n = integer(text, reason)?;
            let bounds = if key == Key::GlassOpacity {
                55..=90
            } else {
                0..=16
            };
            if !bounds.contains(&n) {
                report.clamped[usize::from(key == Key::GlassOpacity)] =
                    Some(n.clamp(*bounds.start(), *bounds.end()) as u8);
            }
        }
        values[key as usize] = key.parse(text)?;
    }
    report.line = 0;
    (seen & (1 << METADATA) != 0 && seen & (1 << Key::Theme as usize) != 0).then_some(values)
}

pub fn check(id: ThemeId, bytes: &[u8]) -> (ThemeReport, Option<Values>) {
    let (report, values) = check_with_panel(id, bytes, &mut None);
    (report, values.ok())
}

pub fn check_with_panel(
    id: ThemeId,
    bytes: &[u8],
    panel: &mut Option<u8>,
) -> (ThemeReport, Result<Values, Rejection>) {
    check_document(&mut Some(id), bytes, panel)
}

/// `id` is the ID the file must have. `None` takes the file's own, for a
/// file the user picked: its name on disk says nothing about the theme.
pub fn check_document(
    id: &mut Option<ThemeId>,
    bytes: &[u8],
    panel: &mut Option<u8>,
) -> (ThemeReport, Result<Values, Rejection>) {
    *panel = None;
    let mut report = ThemeReport::new(ThemeResult::Invalid);
    let mut reason = Rejection::Syntax;
    let Some(v) = parse(id, bytes, &mut report, panel, &mut reason) else {
        return (report, Err(reason));
    };
    let (status, result) = match Appearance::diagnose(&v, &mut report.failed) {
        Ok(_) => (ThemeResult::Ok, Ok(v)),
        Err(Status::ReservedColour) => (ThemeResult::Reserved, Err(Rejection::ReservedColour)),
        Err(Status::Contrast) => (ThemeResult::Contrast, Err(Rejection::Contrast)),
        _ => (ThemeResult::Invalid, Err(Rejection::Syntax)),
    };
    report.result = status;
    (report, result)
}

#[cfg(test)]
mod tests {
    use super::*;
    use toren_settings::{Theme, Value};
    fn id() -> ThemeId {
        ThemeId::new("sample").unwrap()
    }
    const HEAD: &str = "[theme]\nid=\"sample\"\nbase=\"toren-night\" # default\n";
    #[test]
    fn documented_theme_is_valid() {
        let doc = include_str!("../../../docs/THEMES.md");
        let example = doc
            .split_once("```toml\n")
            .unwrap()
            .1
            .split_once("```")
            .unwrap()
            .0;
        let (r, _) = check(ThemeId::new("amber-works").unwrap(), example.as_bytes());
        assert_eq!(r.result, ThemeResult::Ok, "{r:?}");
        assert_eq!(r.unused, 15);
    }
    #[test]
    fn import_rechecks_the_wire_record_and_only_serializes_theme_fields() {
        let mut v = defaults();
        v[Key::Theme as usize] = Value::Theme(Theme::Day);
        v[Key::CornerRadius as usize] = Key::CornerRadius.parse("13").unwrap();
        let mut out = [0; 2048];
        let mut record = toren_settings::reader::encode(&v, Some(64));
        let n = import(id(), &record, &mut out).unwrap();
        let mut height = None;
        assert_eq!(check_with_panel(id(), &out[..n], &mut height).1, Ok(v));
        assert_eq!(height, Some(64));
        record[4] = 65;
        assert!(import(id(), &record, &mut out).is_none());
        for (key, s) in [
            (Key::OverrideAccent, "#56C8E8"),
            (Key::OverrideText, "#FFFFFF"),
        ] {
            let mut bad = v;
            bad[key as usize] = key.parse(s).unwrap();
            let forged = toren_settings::reader::encode(&bad, None);
            assert!(import(id(), &forged, &mut out).is_none());
        }
    }

    #[test]
    fn a_picked_file_brings_its_own_valid_id() {
        let read = |text: &str| {
            let mut found = None;
            let result = check_document(&mut found, text.as_bytes(), &mut None).1;
            result.map(|_| found)
        };
        assert_eq!(read(HEAD), Ok(Some(id())));
        for bad in ["", "night", "../up", "Upper", "a b"] {
            assert_eq!(
                read(&HEAD.replace("sample", bad)),
                Err(Rejection::Syntax),
                "{bad}"
            );
        }
        assert_eq!(
            read("[theme]\nbase=\"day\"\n"),
            Err(Rejection::Syntax),
            "an ID is required"
        );
    }
    #[test]
    fn the_terminal_has_its_own_section() {
        let text = format!(
            "{HEAD}author=\"a\"\n[terminal]\ncolors=\"console\"\nbackground=\"#000000\"\ntext=\"#FFB000\"\n"
        );
        let v = check(id(), text.as_bytes()).1.unwrap();
        let terminal = Appearance::resolve(&v).unwrap().terminal();
        assert_eq!(terminal.background, [0; 3]);
        assert_eq!(terminal.text, [0xFF, 0xB0, 0]);
        // A file from before the section means the same as one with its defaults.
        let old = check(id(), HEAD.as_bytes()).1.unwrap();
        let new = format!("{HEAD}[terminal]\ncolors=\"auto\"\ntext=\"inherit\"");
        assert_eq!(check(id(), new.as_bytes()).1, Some(old));
        for bad in [
            "colors=\"day\"",
            "surface=\"#000000\"",
            "text=\"inherit\"\ntext=\"inherit\"",
        ] {
            let text = format!("{HEAD}[terminal]\n{bad}");
            assert_eq!(check(id(), text.as_bytes()).0.result, ThemeResult::Invalid);
        }
    }
    #[test]
    fn round_trip_only_style_and_base() {
        for base in Theme::ALL {
            let mut v = defaults();
            v[Key::Theme as usize] = Value::Theme(base);
            v[Key::CornerRadius as usize] = Key::CornerRadius.parse("12").unwrap();
            let mut bytes = [0; 2048];
            let n = export(id(), &v, &mut bytes).unwrap();
            assert_eq!(check(id(), &bytes[..n]).1, Some(v));
            assert!(
                !core::str::from_utf8(&bytes[..n])
                    .unwrap()
                    .contains("desktop")
            );
        }
    }
    #[test]
    fn clamps_and_collects_all_failing_pairs() {
        let text = format!(
            "{HEAD}[shape]\ncorner_radius=-1\n[glass]\nopacity=111\n[colors]\ntext=\"#10141C\"\n"
        );
        let (r, v) = check(id(), text.as_bytes());
        assert!(v.is_none());
        assert_eq!(r.result, ThemeResult::Contrast);
        assert_eq!(r.clamped, [Some(0), Some(90), None]);
        assert!(r.failures().count() >= 3);
        assert_eq!(
            check(
                id(),
                format!("{HEAD}[colors]\naccent=\"#56C8E8\"").as_bytes()
            )
            .0
            .result,
            ThemeResult::Reserved
        );
    }
    #[test]
    fn panel_height_is_bounded_even_while_reserved() {
        for (height, expected) in [
            (i64::MIN, Some(24)),
            (23, Some(24)),
            (24, None),
            (64, None),
            (65, Some(64)),
            (i64::MAX, Some(64)),
        ] {
            let input = format!("{HEAD}[shape]\npanel_height={height}");
            let (r, values) = check(id(), input.as_bytes());
            assert_eq!(values, Some(defaults()));
            assert_eq!(r.unused, 1);
            assert_eq!(r.clamped, [None, None, expected]);
        }
        let overflow = format!("{HEAD}[shape]\npanel_height=9223372036854775808");
        assert_eq!(
            check(id(), overflow.as_bytes()).0.result,
            ThemeResult::Invalid
        );
    }

    #[test]
    fn reserved_fields_are_reported_but_cannot_change_settings() {
        let text = format!(
            "{HEAD}[shape]\npanel_height=32\n[wallpaper]\nkind=\"gradient\"\ntop=\"#FFFFFF\"\nbottom=\"#000000\""
        );
        let (r, v) = check(id(), text.as_bytes());
        assert_eq!(v, Some(defaults()));
        assert_eq!(r.unused, 15);
        assert!(
            check(id(), format!("{text}\ntop=\"#222222\"").as_bytes())
                .1
                .is_none()
        );
    }
    #[test]
    fn rejection_codes_are_specific_and_do_not_mask_syntax_errors() {
        let reject = |s: &str| {
            check_with_panel(id(), s.as_bytes(), &mut None)
                .1
                .unwrap_err()
        };
        for bad in ["", "01", "oops", "-9223372036854775809px"] {
            assert_eq!(
                reject(&format!("{HEAD}[shape]\npanel_height={bad}")),
                Rejection::Syntax
            );
        }
        for overflow in ["9223372036854775808", "-9223372036854775809"] {
            assert_eq!(
                reject(&format!("{HEAD}[glass]\nopacity={overflow}")),
                Rejection::IntegerOverflow
            );
        }
        assert_eq!(
            reject(&format!("{HEAD}author=\"{}\"", "å".repeat(65))),
            Rejection::StringTooLong
        );
        assert_eq!(reject(&" ".repeat(MAX_FILE + 1)), Rejection::FileTooLarge);
    }

    #[test]
    fn strict_documents() {
        for bad in [
            "[theme]",
            "id=\"sample\"",
            "[colors]\naccent=123",
            "[shape]\ncorner_radius=01",
            "[glass]\nmode=\"gpu\"",
            "[glass]\nsurfaces=[\"dock\",\"dock\"]",
            "desktop.dock.pins=\"terminal\"",
            "name=\"abc",
            "license=\"a\\b\"",
            "author=\"a\" trailing",
        ] {
            assert_eq!(
                check(id(), format!("{HEAD}{bad}").as_bytes()).0.result,
                ThemeResult::Invalid
            );
        }
        assert!(
            check(ThemeId::new("other").unwrap(), HEAD.as_bytes())
                .1
                .is_none()
        );
        for len in [128, 129] {
            let s = format!("{HEAD}author=\"{}\"", "x".repeat(len));
            assert_eq!(check(id(), s.as_bytes()).1.is_some(), len == 128);
        }
        let mut file = HEAD.to_owned();
        file.push_str(&" ".repeat(MAX_FILE - file.len()));
        assert!(check(id(), file.as_bytes()).1.is_some());
        file.push(' ');
        assert!(check(id(), file.as_bytes()).1.is_none());
    }
    #[test]
    fn fuzz_theme_bytes_and_reparse_every_valid_candidate() {
        let mut buf = [0; 1024];
        let n = export(id(), &defaults(), &mut buf).unwrap();
        let mut seed = 17u32;
        for i in 0..4096 {
            let mut mutated = buf;
            for _ in 0..=i % 8 {
                seed = seed.wrapping_mul(1664525).wrapping_add(1013904223);
                mutated[seed as usize % n] = (seed >> 24) as u8;
            }
            if let (_, Some(v)) = check(id(), &mutated[..if i % 3 == 0 { i % n } else { n }]) {
                let len = export(id(), &v, &mut mutated).unwrap();
                assert_eq!(check(id(), &mutated[..len]).1, Some(v));
            }
        }
    }
}
