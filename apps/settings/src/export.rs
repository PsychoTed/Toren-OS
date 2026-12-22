// SPDX-License-Identifier: MIT OR Apache-2.0
//! The look in use as a theme file. Pure: the caller reads the settings and
//! holds the file the user picked.

use alloc::string::String;
use toren_settings::theme_text::{self, EXTENSION, MAX_STRING};
use toren_settings::{Key, ThemeId, Value, Values, defaults};

/// The name the save dialog starts with, without the extension.
pub const SUGGESTED: &str = "my-theme";
/// Times to start again when the settings change between two reads.
const TRIES: usize = 4;

/// In the exported file under the name: the import keeps neither yet, and
/// the toolkit has no text field to ask in, so the author fills them in.
const CREDITS: &str = "# author = \"Your name\"\n# license = \"CC0-1.0\"\n";

/// Every theme setting from one revision, so the file never mixes the look
/// before and after a change. `None`: the service does not answer, or the
/// settings never stood still.
pub fn snapshot(mut get: impl FnMut(Key) -> Option<(Value, u64)>) -> Option<Values> {
    'again: for _ in 0..TRIES {
        let mut values = defaults();
        let mut first = None;
        for key in Key::ALL.into_iter().filter(|key| key.is_theme()) {
            let (value, revision) = get(key)?;
            if *first.get_or_insert(revision) != revision {
                continue 'again;
            }
            values[key as usize] = value;
        }
        return Some(values);
    }
    None
}

/// The theme file for `values`, named after the file the user picked.
pub fn theme_file(file: &str, values: &Values) -> Option<String> {
    let stem = file
        .rsplit_once('.')
        .filter(|(stem, extension)| !stem.is_empty() && extension.eq_ignore_ascii_case(EXTENSION))
        .map_or(file, |(stem, _)| stem);
    let mut text = String::new();
    theme_text::write(&mut text, id(stem)?, &name(stem), CREDITS, values, None).ok()?;
    Some(text)
}

/// The theme's ID from the file name: `Höst 2.toml` gives `host-2`. A name
/// that leaves nothing, or a bundled theme's, gives the suggested one.
fn id(stem: &str) -> Option<ThemeId> {
    let mut id = String::new();
    for c in stem.chars().flat_map(char::to_lowercase) {
        let c = match c {
            'å' | 'ä' | 'á' | 'à' | 'â' => 'a',
            'é' | 'è' | 'ê' | 'ë' => 'e',
            'ö' | 'ø' | 'ó' | 'ô' => 'o',
            'ü' | 'ú' | 'û' => 'u',
            c if c.is_ascii_alphanumeric() => c,
            _ => '-',
        };
        if id.len() < 32 && !(c == '-' && (id.is_empty() || id.ends_with('-'))) {
            id.push(c);
        }
    }
    ThemeId::new(id.trim_end_matches('-')).or_else(|| ThemeId::new(SUGGESTED))
}

/// The theme's name: the file name without what a theme file cannot hold.
fn name(stem: &str) -> String {
    let mut name = String::new();
    for c in stem.chars() {
        if name.len() + c.len_utf8() > MAX_STRING {
            break;
        }
        if !c.is_control() && !matches!(c, '"' | '\\') {
            name.push(c);
        }
    }
    name
}
