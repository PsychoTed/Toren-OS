// SPDX-License-Identifier: MIT OR Apache-2.0

use core::fmt::{self, Write};
use toren_settings::{Key, SCHEMA, Scope, Value};

pub const MAX_FILE: usize = 64 * 1024;
const HEADER: &str = "[settings]";

pub fn defaults() -> [Value; Key::ALL.len()] {
    toren_settings::defaults()
}

pub fn parse(bytes: &[u8], scope: Scope) -> Option<[Value; Key::ALL.len()]> {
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
            let value = if key.quoted() { quoted(raw)? } else { raw };
            values[key as usize] = key.parse(value)?;
        } else if !valid_unknown(raw) {
            return None;
        }
    }
    toren_settings::Appearance::resolve(&values).ok()?;
    schema.then_some(values)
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

struct Output<'a> {
    bytes: &'a mut [u8],
    len: usize,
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
    rewrite(old, Some(value), bytes)
}

/// None resets all known theme keys in one file replacement.
pub fn rewrite(old: &[u8], change: Option<Value>, bytes: &mut [u8]) -> Option<usize> {
    let mut out = Output { bytes, len: 0 };
    let key = change.map_or(Key::Theme, Value::key);
    if old.is_empty() {
        writeln!(out, "{HEADER}\nschema = {SCHEMA}").ok()?;
    } else {
        for line in core::str::from_utf8(old).ok()?.lines() {
            if !entry(line.trim()).is_some_and(|(name, _)| {
                name == key.name()
                    || (change.is_none() && Key::from_name(name).is_some_and(Key::is_theme))
            }) {
                writeln!(out, "{line}").ok()?;
            }
        }
    }
    if let Some(value) = change
        && value != key.default_value()
    {
        if key.quoted() {
            writeln!(out, "{} = \"{value}\"", key.name())
        } else {
            writeln!(out, "{} = {value}", key.name())
        }
        .ok()?;
    }
    // Enforce the same schema and key-count limit on writes as on loads.
    parse(&out.bytes[..out.len], key.scope())?;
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
        let len = rewrite(old, None, &mut out).unwrap();
        assert_eq!(
            &out[..len],
            b"[settings]\nschema = 1\ntheme.future = true\ninput.repeat_delay_ms = 700\n"
        );
    }
    #[test]
    fn contrast_failure_rejected_on_disk_and_write() {
        let mut out = [0; 512];
        assert!(rewrite(&[], Key::OverrideAccent.parse("#10141C"), &mut out).is_none());
        for k in Key::ALL.into_iter().filter(|k| k.is_style()) {
            let text = match k {
                Key::GlassMode => "off",
                Key::GlassStrength => "light",
                Key::WindowShadow => "false",
                Key::GlassOpacity => "76",
                Key::CornerRadius => "12",
                Key::GlassSurfaces => "[]",
                Key::OverrideBackground | Key::OverrideSurface | Key::OverrideSurfaceRaised => {
                    "#000000"
                }
                _ => "#FFFFFF",
            };
            let value = k.parse(text).unwrap();
            let len = replace(&[], value, &mut out).unwrap();
            assert_eq!(parse(&out[..len], Scope::User).unwrap()[k as usize], value);
        }
    }
}
