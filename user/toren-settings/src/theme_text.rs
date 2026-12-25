// SPDX-License-Identifier: MIT OR Apache-2.0
//! The text of a theme file (docs/THEMES.md): one writer for the settings
//! service's own copies and for the file a user exports.
use super::{Key, ThemeId, Values};
use core::fmt::{self, Write};

/// The file extension an export suggests and the file dialog filters on.
pub const EXTENSION: &str = "toml";
/// Longest text value in a theme file, in bytes.
pub const MAX_STRING: usize = 128;

/// Where a theme key stands in the file: its section and its name there.
pub fn field(k: Key) -> (&'static str, &'static str) {
    let section = match k {
        Key::Theme => "theme",
        Key::CornerRadius | Key::WindowShadow => "shape",
        _ if k.name().starts_with("theme.glass.") => "glass",
        _ if k.name().starts_with("theme.terminal.") => "terminal",
        _ => "colors",
    };
    (
        section,
        if k == Key::Theme {
            "base"
        } else {
            k.name().rsplit('.').next().unwrap()
        },
    )
}

/// Whether a theme file can hold `text` as a name.
pub fn valid_string(text: &str) -> bool {
    text.len() <= MAX_STRING && !text.contains(['"', '\\']) && !text.chars().any(char::is_control)
}

/// Write the whole file. `after_name` goes in as it is after the name: full
/// lines, for comments. An error means that `out` is full or `name` cannot
/// be in a theme file.
pub fn write(
    out: &mut impl Write,
    id: ThemeId,
    name: &str,
    after_name: &str,
    v: &Values,
    height: Option<u8>,
) -> fmt::Result {
    if !valid_string(name) {
        return Err(fmt::Error);
    }
    writeln!(out, "[theme]\nid = \"{}\"\nname = \"{name}\"", id.name())?;
    out.write_str(after_name)?;
    let mut section = "theme";
    for k in Key::ALL.into_iter().filter(|k| k.is_theme()) {
        let (group, name) = field(k);
        if group != section {
            writeln!(out, "\n[{group}]")?;
            if group == "shape"
                && let Some(n) = height
            {
                writeln!(out, "panel_height = {n}")?;
            }
            section = group;
        }
        let value = v[k as usize];
        if k.quoted() {
            writeln!(out, "{name} = \"{value}\"")?;
        } else {
            writeln!(out, "{name} = {value}")?;
        }
    }
    Ok(())
}
