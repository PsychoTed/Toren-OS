// SPDX-License-Identifier: MIT OR Apache-2.0

use core::fmt::{self, Write};
use toren_settings::{Key, SCHEMA, Scope, Value};

pub const MAX_FILE: usize = 64 * 1024;
const HEADER: &str = "[settings]";

pub fn defaults() -> [Value; Key::ALL.len()] {
    toren_settings::defaults()
}

pub fn parse(bytes: &[u8], scope: Scope) -> Option<[Value; Key::ALL.len()]> {
    let (values, recovered) = load(bytes, scope)?;
    (!recovered).then_some(values)
}

/// Only disk reads may recover style settings. Writes always use strict parse.
pub fn load(bytes: &[u8], scope: Scope) -> Option<([Value; Key::ALL.len()], bool)> {
    let mut recovered = false;
    if bytes.len() > MAX_FILE {
        return None;
    }
    let text = core::str::from_utf8(bytes).ok()?;
    let mut lines = text
        .lines()
        .map(str::trim)
        .filter(|line| !line.is_empty() && !line.starts_with('#'));
    if lines.next()? != HEADER {
        return None;
    }

    let mut values = defaults();
    let mut names = [""; 256];
    let mut schema = false;
    for (index, line) in lines.enumerate() {
        if index >= 256 {
            return None;
        }
        let (name, raw) = entry(line)?;
        if names[..index].contains(&name) {
            return None;
        }
        names[index] = name;
        if name == "schema" {
            if raw.parse::<u32>().ok()? != SCHEMA {
                return None;
            }
            schema = true;
        } else if let Some(key) = Key::from_name(name) {
            // The first settings-server stored this key in settings.conf.
            // Keep the rest of that document readable after the split.
            if key == Key::LayoutLocked && scope == Scope::User {
                key.parse(raw)?;
                continue;
            }
            if key.scope() != scope {
                return None;
            }
            if key == Key::DockPins {
                if let Some(pins) = raw
                    .strip_prefix('"')
                    .and_then(|v| v.strip_suffix('"'))
                    .and_then(|v| toren_settings::Pins::parse(v, true))
                {
                    values[key as usize] = Value::DockPins(pins);
                }
                continue;
            }
            let value = if key.quoted() { quoted(raw) } else { Some(raw) };
            match value.and_then(|text| key.parse(text)) {
                Some(v) => values[key as usize] = v,
                None if key.is_style() => recovered = true,
                // A zone that only a newer Toren has: UTC, and the line stays.
                None if matches!(key, Key::TimeZone | Key::Language | Key::Keymap)
                    && value.is_some() => {}
                None => return None,
            }
        } else if !valid_unknown(raw) {
            return None;
        }
    }
    if recovered || toren_settings::Appearance::resolve(&values).is_err() {
        for key in Key::ALL.into_iter().filter(|k| k.is_style()) {
            values[key as usize] = key.default_value();
        }
        recovered = true;
        toren_settings::Appearance::resolve(&values).ok()?;
    }
    schema.then_some((values, recovered))
}

fn entry(line: &str) -> Option<(&str, &str)> {
    let (name, raw) = line.split_once('=')?;
    let name = name.trim();
    if name.len() > 128
        || !name.split('.').all(|part| {
            !part.is_empty()
                && part
                    .bytes()
                    .all(|byte| byte.is_ascii_alphanumeric() || matches!(byte, b'_' | b'-'))
        })
    {
        return None;
    }
    Some((name, raw.trim()))
}

fn quoted(raw: &str) -> Option<&str> {
    let inner = raw.strip_prefix('"')?.strip_suffix('"')?;
    (inner.len() <= 128
        && !inner
            .chars()
            .any(|ch| ch.is_control() || matches!(ch, '"' | '\\')))
    .then_some(inner)
}

fn valid_unknown(raw: &str) -> bool {
    let scalar = |value: &str| {
        quoted(value).is_some() || matches!(value, "true" | "false") || value.parse::<i64>().is_ok()
    };
    if let Some(array) = raw.strip_prefix('[').and_then(|raw| raw.strip_suffix(']')) {
        let mut inside_string = false;
        array.trim().is_empty()
            || array
                .split(|ch| {
                    if ch == '"' {
                        inside_string = !inside_string;
                    }
                    ch == ',' && !inside_string
                })
                .all(|part| scalar(part.trim()))
    } else {
        scalar(raw)
    }
}

pub(crate) struct Output<'a> {
    pub(crate) bytes: &'a mut [u8],
    pub(crate) len: usize,
}

impl Write for Output<'_> {
    fn write_str(&mut self, text: &str) -> fmt::Result {
        let end = self.len.checked_add(text.len()).ok_or(fmt::Error)?;
        self.bytes
            .get_mut(self.len..end)
            .ok_or(fmt::Error)?
            .copy_from_slice(text.as_bytes());
        self.len = end;
        Ok(())
    }
}

/// Preserve valid unknown entries and comments from the previous file.
#[cfg(test)]
pub fn replace(old: &[u8], value: Value, bytes: &mut [u8]) -> Option<usize> {
    rewrite(old, &[value], false, bytes)
}

/// An empty slice resets all known theme keys in one file replacement.
pub fn rewrite(
    old: &[u8],
    changes: &[Value],
    discard_style: bool,
    bytes: &mut [u8],
) -> Option<usize> {
    let mut out = Output { bytes, len: 0 };
    let scope = changes
        .first()
        .copied()
        .map_or(Key::Theme, Value::key)
        .scope();
    if old.is_empty() {
        writeln!(out, "{HEADER}\nschema = {SCHEMA}").ok()?;
    } else {
        for line in core::str::from_utf8(old).ok()?.lines() {
            if !entry(line.trim()).is_some_and(|(name, _)| {
                changes.iter().any(|v| v.key().name() == name)
                    || (changes.is_empty() && Key::from_name(name).is_some_and(Key::is_theme))
                    || (discard_style && Key::from_name(name).is_some_and(Key::is_style))
            }) {
                writeln!(out, "{line}").ok()?;
            }
        }
    }
    for &value in changes {
        let key = value.key();
        if value == key.default_value() {
            continue;
        }
        if key.quoted() {
            writeln!(out, "{} = \"{value}\"", key.name())
        } else {
            writeln!(out, "{} = {value}", key.name())
        }
        .ok()?;
    }
    // Enforce the same schema and key-count limit on writes as on loads.
    parse(&out.bytes[..out.len], scope)?;
    Some(out.len)
}

#[cfg(test)]
mod tests {
    use super::*;
    use toren_settings::{Component, FRACTION, Language, Look, Placement, Theme};

    #[test]
    fn desktop_layout_round_trips_in_desktop_conf() {
        let mut document = [0; 512];
        let mut length = 0;
        let mut previous = [0; 512];
        let values = [
            Value::Position(Component::Clock, Placement::Free { x: 200, y: 9600 }),
            Value::Position(Component::AppsButton, Placement::Free { x: FRACTION, y: 0 }),
            Value::ClockLook(Look::Transparent),
        ];
        for value in values {
            previous[..length].copy_from_slice(&document[..length]);
            length = replace(&previous[..length], value, &mut document).unwrap();
        }
        let text = core::str::from_utf8(&document[..length]).unwrap();
        assert!(text.contains("desktop.primary.clock.position = \"0.0200,0.9600\""));
        assert!(text.contains("desktop.primary.apps_button.position = \"1.0000,0.0000\""));
        assert!(text.contains("desktop.clock.look = \"transparent\""));
        let parsed = parse(&document[..length], Scope::Desktop).unwrap();
        for value in values {
            assert_eq!(parsed[value.key() as usize], value);
        }
        assert!(parse(&document[..length], Scope::User).is_none());
        // Pixel coordinates from the first clock prototype are not fractions.
        assert!(
            parse(
                b"[settings]\nschema = 1\ndesktop.primary.clock.position = \"4096,8\"\n",
                Scope::Desktop
            )
            .is_none()
        );
    }

    #[test]
    fn a_zone_of_a_newer_version_is_utc_and_stays() {
        let mut document = [0; 512];
        let zone = Key::TimeZone.parse("Europe/Stockholm").unwrap();
        let len = replace(b"", zone, &mut document).unwrap();
        let text = core::str::from_utf8(&document[..len]).unwrap();
        assert!(text.contains("locale.timezone = \"Europe/Stockholm\""));
        let parsed = parse(&document[..len], Scope::System).unwrap();
        assert_eq!(parsed[Key::TimeZone as usize], zone);

        let newer = b"[settings]\nschema = 1\nlocale.timezone = \"Mars/Base\"\n";
        let parsed = parse(newer, Scope::System).unwrap();
        assert_eq!(
            parsed[Key::TimeZone as usize],
            Key::TimeZone.default_value()
        );
        let swedish = Value::Language(Language::Swedish);
        let len = replace(newer, swedish, &mut document).unwrap();
        assert!(document[..len].windows(9).any(|part| part == b"Mars/Base"));
        // Not a string: the file is damaged.
        assert!(
            parse(
                b"[settings]\nschema = 1\nlocale.timezone = 1\n",
                Scope::System
            )
            .is_none()
        );
    }

    #[test]
    fn version_type_and_namespace_errors_are_rejected() {
        for bad in [
            b"[settings]\nschema=2\n".as_slice(),
            b"[settings]\nschema=1\ndesktop.layout_locked=3",
            b"[settings]\nschema=1\nlocale.language=\"sv\"",
            b"[settings]\nschema=1\nschema=1",
            b"[settings]\nschema=1\nfuture=true\nfuture=false",
            b"[settings]\nschema=1\ninput.repeat_delay_ms=2100",
            b"[settings]\nschema=1\nfuture=[\"unterminated]",
            b"\xff",
        ] {
            assert!(parse(bad, Scope::User).is_none(), "{bad:?}");
        }
        assert_eq!(
            parse(
                b"[settings]\nschema=1\nlocale.language=\"sv\"",
                Scope::System
            )
            .unwrap()[0],
            Value::Language(Language::Swedish)
        );
    }

    #[test]
    fn update_preserves_unknown_entries_and_removes_default_overrides() {
        let old = b"[settings]\nschema = 1\nfuture = [\"a,b\", true]\n# keep me\ntheme.selected = \"day\"\n";
        let mut bytes = [0; 256];
        let len = replace(old, Value::Theme(Theme::Night), &mut bytes).unwrap();
        assert_eq!(
            &bytes[..len],
            b"[settings]\nschema = 1\nfuture = [\"a,b\", true]\n# keep me\n"
        );
        let len = replace(old, Value::Theme(Theme::HighContrast), &mut bytes).unwrap();
        assert_eq!(
            parse(&bytes[..len], Scope::User).unwrap()[1],
            Value::Theme(Theme::HighContrast)
        );
        assert!(replace(old, Value::Theme(Theme::Day), &mut bytes[..8]).is_none());
    }
}

#[cfg(test)]
mod theme_tests {
    use super::*;
    #[test]
    fn reset_preserves_other_and_future_keys() {
        let old=b"[settings]\nschema = 1\ntheme.selected = \"day\"\ntheme.override.accent = \"#123456\"\ntheme.glass.surfaces = [\"dock\", \"menu\"]\ntheme.future = true\ninput.repeat_delay_ms = 700\n";
        let v = parse(old, Scope::User).unwrap();
        assert_eq!(
            v[Key::GlassSurfaces as usize],
            Key::GlassSurfaces.parse("[\"dock\",\"menu\"]").unwrap()
        );
        let mut out = [0; 512];
        let len = rewrite(old, &[], false, &mut out).unwrap();
        assert_eq!(
            &out[..len],
            b"[settings]\nschema = 1\ntheme.future = true\ninput.repeat_delay_ms = 700\n"
        );
    }
    #[test]
    fn load_recovers_only_style_and_next_save_cleans_it() {
        for bad in ["#36C8EC", "#10141C", "not-rgb"] {
            let mut input = [0; 512];
            let mut file = Output {
                bytes: &mut input,
                len: 0,
            };
            writeln!(file,"[settings]\nschema=1\ndisplay.scale=\"150%\"\ninput.repeat_delay_ms=700\ntheme.override.accent=\"{bad}\"\nfuture=true").unwrap();
            let old = &file.bytes[..file.len];
            let (mut v, recovered) = load(old, Scope::User).unwrap();
            assert!(recovered);
            v[Key::Language as usize] = parse(
                b"[settings]\nschema=1\nlocale.language=\"sv\"",
                Scope::System,
            )
            .unwrap()[Key::Language as usize];
            assert_eq!(
                v[Key::Language as usize],
                Value::Language(toren_settings::Language::Swedish)
            );
            assert_eq!(
                v[Key::DisplayScale as usize],
                Key::DisplayScale.parse("150").unwrap()
            );
            assert_eq!(
                v[Key::RepeatDelay as usize],
                Key::RepeatDelay.parse("700").unwrap()
            );
            assert_eq!(
                toren_settings::Appearance::resolve(&v).unwrap().palette(),
                *toren_settings::Theme::Night.palette()
            );
            let mut out = [0; 512];
            let n = rewrite(
                old,
                &[Key::RepeatDelay.parse("800").unwrap()],
                recovered,
                &mut out,
            )
            .unwrap();
            let next = parse(&out[..n], Scope::User).unwrap();
            assert_eq!(
                next[Key::DisplayScale as usize],
                v[Key::DisplayScale as usize]
            );
            assert!(
                core::str::from_utf8(&out[..n])
                    .unwrap()
                    .contains("future=true")
            );
        }
    }

    #[test]
    fn dark_to_light_is_atomic() {
        use Key::*;
        let keys = [
            OverrideBackground,
            OverrideSurface,
            OverrideSurfaceRaised,
            OverrideText,
            OverrideTextBright,
            OverrideTextDim,
            OverrideAccent,
            OverrideOk,
            OverrideWarning,
            OverrideError,
        ];
        let palette = |bg, fg| {
            keys.map(|k| {
                k.parse(
                    if matches!(
                        k,
                        OverrideBackground | OverrideSurface | OverrideSurfaceRaised
                    ) {
                        bg
                    } else {
                        fg
                    },
                )
                .unwrap()
            })
        };
        let dark = palette("#000000", "#FFFFFF");
        let light = palette("#FFFFFF", "#000000");
        let mut old = [0; 1024];
        let n = rewrite(&[], &dark, false, &mut old).unwrap();
        let mut out = [0; 1024];
        for v in light {
            assert!(replace(&old[..n], v, &mut out).is_none());
        }
        let batch = toren_settings::Batch::new(&light).unwrap();
        let len = rewrite(&old[..n], batch.values(), false, &mut out).unwrap();
        let v = parse(&out[..len], Scope::User).unwrap();
        for value in light {
            assert_eq!(v[value.key() as usize], value);
        }
    }
    #[test]
    fn contrast_failure_rejected_on_write() {
        let mut out = [0; 512];
        assert!(replace(&[], Key::OverrideAccent.parse("#10141C").unwrap(), &mut out).is_none());
        for k in Key::ALL.into_iter().filter(|k| k.is_style()) {
            let text = match k {
                Key::GlassMode => "off",
                Key::GlassStrength => "light",
                Key::TerminalColors => "theme",
                Key::WindowShadow => "false",
                Key::GlassOpacity => "76",
                Key::CornerRadius => "12",
                Key::GlassSurfaces => "[]",
                Key::OverrideBackground
                | Key::OverrideSurface
                | Key::OverrideSurfaceRaised
                | Key::TerminalBackground => "#000000",
                _ => "#FFFFFF",
            };
            let value = k.parse(text).unwrap();
            let len = replace(&[], value, &mut out).unwrap();
            assert_eq!(parse(&out[..len], Scope::User).unwrap()[k as usize], value);
        }
    }
    #[test]
    fn menu_delay_round_trips_as_a_user_number() {
        let key = Key::MenuHoverDelay;
        assert_eq!(key.default_value(), Value::MenuHoverDelay(200));
        for n in ["149", "251", "-1"] {
            assert!(key.parse(n).is_none());
        }
        for n in ["150", "250"] {
            let value = key.parse(n).unwrap();
            let mut out = [0; 512];
            let len = replace(&[], value, &mut out).unwrap();
            let mut values = parse(&out[..len], Scope::User).unwrap();
            toren_settings::reset_theme(&mut values);
            assert_eq!(values[key as usize], value);
        }
    }
    #[test]
    fn missing_pin_stays_between_installed_ids_on_disk() {
        let old = b"[settings]\nschema=1\ndesktop.dock.pins = \"terminal,missing,calculator\"\n";
        let mut out = [0; 512];
        let len = replace(old, Value::Theme(toren_settings::Theme::Day), &mut out).unwrap();
        assert!(out[..len].starts_with(old));
        let values = parse(&out[..len], Scope::User).unwrap();
        assert_eq!(
            values[Key::DockPins as usize],
            Key::DockPins.parse("terminal,calculator").unwrap()
        );
    }

    #[test]
    fn unrelated_save_preserves_unreadable_pin_list() {
        let old = b"[settings]\nschema=1\ndesktop.dock.pins=\"terminal,terminal\"\n";
        let values = parse(old, Scope::User).unwrap();
        assert_eq!(
            values[Key::DockPins as usize],
            Value::DockPins(toren_settings::Pins::DEFAULT)
        );
        let delay = Key::RepeatDelay.parse("700").unwrap();
        let mut out = [0; 512];
        let len = replace(old, delay, &mut out).unwrap();
        assert!(out[..len].starts_with(old));
        assert_eq!(
            parse(&out[..len], Scope::User).unwrap()[Key::RepeatDelay as usize],
            delay
        );
    }

    #[test]
    fn pins_store_ids_and_survive_theme_reset_and_unavailable_apps() {
        let k = Key::DockPins;
        let ids = r#"calculator,terminal"#;
        let pins = k.parse(ids).unwrap();
        let mut out = [0; 512];
        let len = replace(&[], pins, &mut out).unwrap();
        assert!(core::str::from_utf8(&out[..len]).unwrap().contains(ids));
        let mut values = parse(&out[..len], Scope::User).unwrap();
        toren_settings::reset_theme(&mut values);
        assert_eq!(values[k as usize], pins);
        for bad in [r#"terminal,terminal"#, r#"/apps/foo"#, r#"unknown"#, "[1]"] {
            assert!(k.parse(bad).is_none());
        }
        assert_eq!(
            toren_settings::Pins::parse(r#"unknown,terminal"#, true),
            Some(toren_settings::Pins::DEFAULT)
        );
        assert_eq!(
            k.parse(""),
            Some(Value::DockPins(toren_settings::Pins::EMPTY))
        );
    }
}
