// SPDX-License-Identifier: MIT OR Apache-2.0
//! Toren's colours and font for Windows programs.
//!
//! Wine draws the controls of Windows programs with the colours, sizes and fonts in its registry, as Windows did
//! before it had themes. Each user's part of that is a text file, `user.reg`, which Wine reads when it starts.
//! [`apply`] writes Toren's look there while no Windows program runs. Nothing of Wine is changed or
//! copied, and nothing of Microsoft's is in it.
//!
//! What a look consists of is noted in the file too. So it is written once, and what the user changes
//! afterwards in Wine's own settings stays until Toren's theme changes. A few settings of programs come along
//! ([`FIRST_SETTINGS`]), and those are never written over.

#![no_std]
#![forbid(unsafe_code)]

extern crate alloc;

use alloc::borrow::ToOwned;
use alloc::format;
use alloc::string::String;
use alloc::vec::Vec;
use toren_settings::Palette;

/// The first line of the files that this was made for.
const HEADER: &str = "WINE REGISTRY Version 2";
/// To be raised when [`sections`] or [`FIRST_SETTINGS`] changes, so that it is written once more.
const VERSION: u32 = 2;
const NOTE: &str = r"Software\\Toren";
/// A larger file is left alone. Wine makes one of 30 KiB.
pub const LONGEST: u64 = 512 << 10;

/// The heights of text in pixels at 100 %.
const TEXT: i32 = 13;
/// Toren's own title bar has the title, so Wine's is as small as it can be.
const CAPTION: i32 = 1;

/// Settings of programs that begin with another value than the program's own: key, name and value. One that is there already is the
/// user's, who can change them in the program.
///
/// Steam's "Enable GPU accelerated rendering in web views". Wine has no graphics card in Toren, so all this does there is to draw
/// with the processor by a long way round, with 200 MB more memory, and the sign-in window stays black (DOS-335). Without it
/// Steam's web part draws with the processor itself.
const FIRST_SETTINGS: [(&str, &str, &str); 1] = [(
    r"Software\\Valve\\Steam",
    "\"GPUAccelWebViewsV3\"",
    "dword:00000000",
)];

/// A value as the file has it, after the `=`.
type Values = Vec<(String, String)>;

/// `user.reg` with Toren's look, which is `registry` with some values replaced. `registry` is empty if there is no file yet.
/// `None` if there is nothing to write: the file has this look already, or is not one that this knows.
///
/// `font` is the family name of a font that Wine can find.
pub fn apply(registry: &str, palette: &Palette, font: &str) -> Option<String> {
    let is_new = registry.is_empty();
    if registry.len() as u64 > LONGEST || !(is_new || registry.lines().next() == Some(HEADER)) {
        return None;
    }
    // Quotes and backslashes would need escapes, and no font has them. The face of a `LOGFONTW` has 31 characters.
    let is_plain = |c: char| c.is_ascii_alphanumeric() || c == ' ' || c == '-';
    if font.is_empty() || font.len() > 31 || !font.chars().all(is_plain) {
        return None;
    }
    let note = note(palette, font);
    if value(registry, NOTE, "\"Look\"") == Some(&note) {
        return None;
    }
    let mut text = if is_new {
        format!("{HEADER}\n\n")
    } else {
        registry.to_owned()
    };
    for (key, values) in sections(palette, font) {
        text = with(&text, key, &values);
    }
    for (key, name, first) in FIRST_SETTINGS {
        if value(&text, key, name).is_none() {
            text = with(&text, key, &[(name.to_owned(), first.to_owned())]);
        }
    }
    let note = [("\"Look\"".to_owned(), note)];
    Some(with(&text, NOTE, &note))
}

fn note(palette: &Palette, font: &str) -> String {
    let Palette {
        background,
        surface,
        surface_raised,
        text,
        text_bright: _,
        text_dim,
        accent,
        ok: _,
        warning: _,
        error: _,
    } = palette;
    let mut note = format!("\"{VERSION} {font}");
    for [r, g, b] in [background, surface, surface_raised, text, text_dim, accent] {
        note += &format!(" {r:02x}{g:02x}{b:02x}");
    }
    note + "\""
}

/// What Toren's look is in Wine's registry.
fn sections(palette: &Palette, font: &str) -> [(&'static str, Values); 5] {
    let p = palette;
    let colours = [
        ("ActiveBorder", p.surface_raised),
        ("ActiveTitle", p.surface),
        ("AppWorkSpace", p.background),
        ("Background", p.background),
        ("ButtonAlternateFace", p.surface_raised),
        ("ButtonDkShadow", p.surface),
        ("ButtonFace", p.surface),
        ("ButtonHilight", p.surface_raised),
        ("ButtonLight", p.surface),
        ("ButtonShadow", p.surface_raised),
        ("ButtonText", p.text),
        ("GradientActiveTitle", p.surface),
        ("GradientInactiveTitle", p.surface),
        ("GrayText", p.text_dim),
        ("Hilight", p.accent),
        ("HilightText", p.background),
        ("HotTrackingColor", p.accent),
        ("InactiveBorder", p.surface),
        ("InactiveTitle", p.surface),
        ("InactiveTitleText", p.text_dim),
        ("InfoText", p.text),
        ("InfoWindow", p.surface_raised),
        ("Menu", p.surface),
        ("MenuBar", p.surface),
        ("MenuHilight", p.accent),
        ("MenuText", p.text),
        ("Scrollbar", p.background),
        ("TitleText", p.text),
        ("Window", p.background),
        ("WindowFrame", p.surface_raised),
        ("WindowText", p.text),
    ];
    let colours = colours.map(|(name, [r, g, b])| (name, format!("\"{r} {g} {b}\"")));
    let text = log_font(TEXT, font);
    let caption = log_font(CAPTION, font);
    // Sizes are in twentieths of a point with a minus, and in pixels at 96 dpi without.
    let metrics = [
        ("BorderWidth", "\"0\""),
        ("CaptionFont", &caption),
        ("CaptionHeight", "\"-15\""),
        ("IconFont", &text),
        ("MenuFont", &text),
        ("MenuHeight", "\"24\""),
        ("MessageFont", &text),
        ("PaddedBorderWidth", "\"0\""),
        ("ScrollHeight", "\"12\""),
        ("ScrollWidth", "\"12\""),
        ("SmCaptionFont", &text),
        ("SmCaptionHeight", "\"-15\""),
        ("StatusFont", &text),
    ];
    // Smooth edges in grey: the colours of a screen's stripes are not known here.
    let desktop = [
        ("FontSmoothing", "\"2\""),
        ("FontSmoothingType", "dword:00000001"),
    ];
    let font = format!("\"{font}\"");
    // The names that programs ask for, and that no Linux system has fonts for.
    let fonts = [
        "Arial",
        "MS Sans Serif",
        "MS Shell Dlg",
        "MS Shell Dlg 2",
        "Microsoft Sans Serif",
        "Segoe UI",
        "System",
        "Tahoma",
    ];
    [
        (r"Control Panel\\Colors", values(colours)),
        (r"Control Panel\\Desktop", values(desktop)),
        (r"Control Panel\\Desktop\\WindowMetrics", values(metrics)),
        (
            // Else Wine draws its own theme over the colours.
            r"Software\\Microsoft\\Windows\\CurrentVersion\\ThemeManager",
            values([("ThemeActive", "\"0\"")]),
        ),
        (
            r"Software\\Wine\\Fonts\\Replacements",
            values(fonts.map(|name| (name, &font))),
        ),
    ]
}

fn values<const N: usize>(values: [(&str, impl AsRef<str>); N]) -> Values {
    let quoted =
        |(name, value): (&str, _)| (format!("\"{name}\""), str::to_owned(AsRef::as_ref(&value)));
    values.into_iter().map(quoted).collect()
}

/// A `LOGFONTW` as the registry has it: `height` pixels, of ordinary weight.
fn log_font(height: i32, face: &str) -> String {
    const WEIGHT: i32 = 400;
    const DEFAULT_CHARSET: u8 = 1;
    const CLEARTYPE_QUALITY: u8 = 5;
    let mut bytes = Vec::new();
    // Negative: the height of the letters without the space above them. Then width, two angles and weight.
    for number in [height.saturating_neg(), 0, 0, 0, WEIGHT] {
        bytes.extend(number.to_le_bytes());
    }
    // Italic, underlined, struck out, character set, two precisions, quality, pitch.
    bytes.extend([0, 0, 0, DEFAULT_CHARSET, 0, 0, CLEARTYPE_QUALITY, 0]);
    let units = face.encode_utf16().chain(core::iter::repeat(0));
    units
        .take(32)
        .for_each(|unit| bytes.extend(unit.to_le_bytes()));
    let bytes: Vec<String> = bytes.iter().map(|byte| format!("{byte:02x}")).collect();
    format!("hex:{}", bytes.join(","))
}

/// The key of a line that starts a section: `[key] time`.
fn key_of(line: &str) -> Option<&str> {
    // A `]` can be part of the key, and the time has none.
    line.strip_prefix('[')?.rsplit_once(']').map(|(key, _)| key)
}

/// The name of a line with a value, with its quotes, and what comes after the `=`. The value can go on in the next lines.
fn split_value(line: &str) -> Option<(&str, &str)> {
    let mut escaped = false;
    let inside = line.strip_prefix('"')?;
    for (at, byte) in inside.bytes().enumerate() {
        match byte {
            _ if escaped => escaped = false,
            b'\\' => escaped = true,
            b'"' => {
                let (name, rest) = line.split_at_checked(at.saturating_add(2))?;
                return Some((name, rest.strip_prefix('=')?));
            }
            _ => {}
        }
    }
    None
}

fn value<'a>(registry: &'a str, key: &str, name: &str) -> Option<&'a str> {
    let mut lines = registry.lines();
    lines.find(|line| key_of(line).is_some_and(|known| known.eq_ignore_ascii_case(key)))?;
    let mut inside = lines.take_while(|line| key_of(line).is_none());
    let same = |known: &str| known.eq_ignore_ascii_case(name);
    inside
        .find_map(|line| split_value(line).and_then(|(known, value)| same(known).then_some(value)))
}

/// `registry` with these values in the section `key`, in place of any that it had with their names.
fn with(registry: &str, key: &str, values: &[(String, String)]) -> String {
    let mut out = String::with_capacity(registry.len().saturating_add(8 << 10));
    let write = |out: &mut String| {
        for (name, value) in values {
            *out += &format!("{name}={value}\n");
        }
    };
    let is_ours = |name: &str| {
        values
            .iter()
            .any(|(ours, _)| ours.eq_ignore_ascii_case(name))
    };
    let mut inside = false;
    let mut written = false;
    let mut goes_on = false;
    let mut drops = false;
    for line in registry.lines() {
        // Only hexadecimal values go on after a backslash at the end of the line, and then with spaces.
        if goes_on && line.starts_with(' ') {
            goes_on = line.ends_with('\\');
        } else if let Some(known) = key_of(line) {
            if inside && !written {
                write(&mut out);
                written = true;
            }
            inside = known.eq_ignore_ascii_case(key);
            drops = false;
        } else {
            let value = split_value(line);
            goes_on =
                value.is_some_and(|(_, value)| value.starts_with("hex") && value.ends_with('\\'));
            drops = inside && value.is_some_and(|(name, _)| is_ours(name));
            // The lines about the section itself come first.
            if inside && !written && !line.starts_with('#') {
                write(&mut out);
                written = true;
            }
        }
        if !drops {
            out += line;
            out.push('\n');
        }
    }
    if !written {
        if !inside {
            out += &format!("\n[{key}]\n");
        }
        write(&mut out);
    }
    out
}

#[cfg(test)]
mod tests;
