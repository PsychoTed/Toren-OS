// SPDX-License-Identifier: MIT OR Apache-2.0
//! How the desktop starts installed apps (ADR-0065): protocol 14 on the endpoint `installed-apps`, which the
//! kernel gives the desktop (send and grant) and a worker of its own (receive), the shell without a console.
//!
//! | Op | Request | Answer |
//! |---|---|---|
//! | 1 `APP` | the user's language in two letters (`sv`) and `u32` where to look: 0 for the first app | `u32` where to look for the next one, `u8` the id's length, the id and the name, in that language if the app has one; empty if there are no more |
//! | 2 `START` | the user's language in two letters (`sv`), `u8` the length of the keyboard layout's name, the name (`se`), the app's id, and before the language the theme's colours, with an endpoint for its windows ([`crate::windows`], send) | `u8` an [`Outcome`] |
//! | 4 `START_FILE` | the theme's colours, the user's language in two letters and the name of the keyboard layout, with the endpoint for its windows and then the file that the user chose, to read (`READ_AT` of the file service) | as `START` |
//! | 3 `ICON` | the app's id | nothing, with a memory object to read if it has an icon that can be shown: `u32` width, `u32` height, eight bytes of nothing, and four bytes (red, green, blue, opacity) for each pixel |
//!
//! The icon has [`EDGE`] pixels on each side. It is a stranger's picture, decoded by a process that gets nothing but the file.
//! The name is a stranger's. What the worker sends has been through [`Name::clean`], and the desktop does not rely on
//! that.

use libtoren::wire::{DecodeError, HEADER_SIZE, Packet, header};

pub const PROTOCOL: u16 = 14;
pub const VERSION: u16 = 2;
/// As long as a file's name can be.
pub const ID: usize = 255;
/// More than fits in a row of the menu.
pub const NAME: usize = 64;
/// The longest name of a keyboard layout.
pub const LAYOUT: usize = 8;
/// An icon's width and height.
pub const EDGE: usize = 64;
/// How long what comes before an icon's pixels is.
pub const ICON_HEAD: usize = 16;
/// An icon with that.
pub const ICON_BYTES: usize = ICON_HEAD + EDGE * EDGE * 4;
/// The longest message in either direction.
pub const MAX_ENCODED: usize = HEADER_SIZE + NEXT + 1 + ID + NAME;
/// The length of the number before an app.
const NEXT: usize = 4;

const APP: u32 = 1;
const START: u32 = 2;
const ICON: u32 = 3;
const START_FILE: u32 = 4;

/// The colours of the desktop's theme, as `toren_settings::Palette::to_bytes` has them. Neither the desktop nor the worker
/// looks at them here.
pub type Colours = [u8; 30];

/// A language's two letters, such as `sv`.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct Language([u8; 2]);

impl Language {
    pub fn new(code: &str) -> Option<Self> {
        let letters: [u8; 2] = code.as_bytes().try_into().ok()?;
        letters
            .iter()
            .all(u8::is_ascii_lowercase)
            .then_some(Self(letters))
    }

    pub fn as_str(&self) -> &str {
        core::str::from_utf8(&self.0).unwrap_or_default()
    }
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Request<'a> {
    App {
        language: Language,
        index: u32,
    },
    Start {
        colours: Colours,
        language: Language,
        layout: &'a str,
        id: &'a str,
    },
    Icon {
        id: &'a str,
    },
    /// A program that is not installed (ADR-0045 section 8).
    StartFile {
        colours: Colours,
        language: Language,
        layout: &'a str,
    },
}

/// An app's name for people.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct Name {
    bytes: [u8; NAME],
    len: u8,
}

/// Characters that show nothing, or that change how the ones around them are shown.
fn is_hidden(c: char) -> bool {
    c.is_control()
        || matches!(
            c,
            '\u{ad}' | '\u{34f}' | '\u{61c}' | '\u{180e}' | '\u{feff}' | '\u{fff9}'..='\u{fffb}'
        )
        || matches!(c, '\u{200b}'..='\u{200f}' | '\u{2028}'..='\u{202e}' | '\u{2060}'..='\u{206f}')
        || matches!(c, '\u{e0000}'..='\u{e0fff}')
}

impl Name {
    pub const EMPTY: Self = Self {
        bytes: [0; NAME],
        len: 0,
    };

    /// `text` without what cannot be seen, and with one space where it has several. One that is too long loses its
    /// end. `None` if nothing is left.
    pub fn clean(text: &str) -> Option<Self> {
        let mut name = Self::EMPTY;
        let mut len = 0;
        let mut space = false;
        for c in text.chars() {
            if c.is_whitespace() {
                space = len > 0;
                continue;
            }
            if is_hidden(c) {
                continue;
            }
            let end = len + usize::from(space) + c.len_utf8();
            if end > NAME {
                break;
            }
            if space {
                name.bytes[len] = b' ';
            }
            c.encode_utf8(&mut name.bytes[len + usize::from(space)..end]);
            (len, space) = (end, false);
        }
        name.len = len as u8;
        (len > 0).then_some(name)
    }

    pub fn as_str(&self) -> &str {
        core::str::from_utf8(&self.bytes[..usize::from(self.len)]).unwrap_or_default()
    }
}

/// What came of `START` and `START_FILE`.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
#[repr(u8)]
pub enum Outcome {
    Started = 0,
    /// It runs since before. An app and its data are not made for two at a time.
    Running = 1,
    /// As many run as can.
    Full = 2,
    /// It or what it needs is not there any more.
    NotInstalled = 3,
    /// Its files cannot be read or its folder cannot be made.
    Files = 4,
    /// Anything else, such as too little memory.
    Failed = 5,
    /// The file is no program that can be started.
    NoProgram = 6,
    /// It needs libraries, which come with an app's runtime, and there is none.
    NoLibraries = 7,
}

impl Outcome {
    const ALL: [Self; 8] = [
        Self::Started,
        Self::Running,
        Self::Full,
        Self::NotInstalled,
        Self::Files,
        Self::Failed,
        Self::NoProgram,
        Self::NoLibraries,
    ];
}

fn payload(bytes: &[u8]) -> Result<(u32, &[u8]), DecodeError> {
    let packet = Packet::decode(bytes)?;
    if packet.protocol != PROTOCOL {
        return Err(DecodeError::Protocol);
    }
    if packet.version != VERSION {
        return Err(DecodeError::Version);
    }
    if packet.flags != 0 {
        return Err(DecodeError::Flags);
    }
    Ok((packet.op, packet.payload))
}

/// `before`, and two texts, the first with its length before it.
fn encode_two(
    op: u32,
    before: &[u8],
    (first, second): (&str, &str),
    out: &mut [u8],
) -> Result<usize, DecodeError> {
    let long = u8::try_from(first.len()).map_err(|_| DecodeError::Length)?;
    let len = header(
        out,
        PROTOCOL,
        VERSION,
        op,
        0,
        before.len() + 1 + first.len() + second.len(),
    )?;
    let (start, rest) = out[HEADER_SIZE..len].split_at_mut(before.len());
    start.copy_from_slice(before);
    let (one, rest) = rest.split_at_mut(1);
    one[0] = long;
    let (one, two) = rest.split_at_mut(first.len());
    one.copy_from_slice(first.as_bytes());
    two.copy_from_slice(second.as_bytes());
    Ok(len)
}

fn decode_two(payload: &[u8]) -> Result<(&str, &str), DecodeError> {
    let (&long, rest) = payload.split_first().ok_or(DecodeError::Length)?;
    let two = rest.split_at_checked(long.into());
    let (first, second) = two.ok_or(DecodeError::Length)?;
    let text = |bytes| core::str::from_utf8(bytes).map_err(|_| DecodeError::Value);
    Ok((text(first)?, text(second)?))
}

/// The language, and what comes after it.
fn decode_language(payload: &[u8]) -> Result<(Language, &[u8]), DecodeError> {
    let (language, rest) = payload.split_at_checked(2).ok_or(DecodeError::Length)?;
    let language = core::str::from_utf8(language).ok().and_then(Language::new);
    Ok((language.ok_or(DecodeError::Value)?, rest))
}

fn decode_colours(payload: &[u8]) -> Result<(Colours, &[u8]), DecodeError> {
    let (colours, rest) = payload.split_first_chunk().ok_or(DecodeError::Length)?;
    Ok((*colours, rest))
}

/// What a start has before its texts.
fn before(colours: Colours, language: Language) -> [u8; 32] {
    let mut before = [0; 32];
    let (first, last) = before.split_at_mut(colours.len());
    first.copy_from_slice(&colours);
    last.copy_from_slice(&language.0);
    before
}

fn check_id(id: &str) -> Result<(), DecodeError> {
    match id.len() {
        1..=ID => Ok(()),
        _ => Err(DecodeError::Value),
    }
}

fn check_layout(layout: &str) -> Result<(), DecodeError> {
    let is_good = layout.len() <= LAYOUT && layout.bytes().all(|b| b.is_ascii_alphanumeric());
    if is_good {
        Ok(())
    } else {
        Err(DecodeError::Value)
    }
}

impl<'a> Request<'a> {
    /// How many capabilities come with it.
    pub fn capabilities(self) -> usize {
        match self {
            Request::App { .. } | Request::Icon { .. } => 0,
            Request::Start { .. } => 1,
            Request::StartFile { .. } => 2,
        }
    }

    pub fn encode(self, out: &mut [u8]) -> Result<usize, DecodeError> {
        match self {
            Request::App { language, index } => {
                let len = header(out, PROTOCOL, VERSION, APP, 0, 6)?;
                let (letters, number) = out[HEADER_SIZE..len].split_at_mut(2);
                letters.copy_from_slice(&language.0);
                number.copy_from_slice(&index.to_le_bytes());
                Ok(len)
            }
            Request::Start {
                colours,
                language,
                layout,
                id,
            } => encode_two(START, &before(colours, language), (layout, id), out),
            Request::Icon { id } => {
                let len = header(out, PROTOCOL, VERSION, ICON, 0, id.len())?;
                out[HEADER_SIZE..len].copy_from_slice(id.as_bytes());
                Ok(len)
            }
            Request::StartFile {
                colours,
                language,
                layout,
            } => {
                let before = before(colours, language);
                let len = before.len() + layout.len();
                let len = header(out, PROTOCOL, VERSION, START_FILE, 0, len)?;
                let (start, name) = out[HEADER_SIZE..len].split_at_mut(before.len());
                start.copy_from_slice(&before);
                name.copy_from_slice(layout.as_bytes());
                Ok(len)
            }
        }
    }

    pub fn decode(bytes: &'a [u8]) -> Result<Self, DecodeError> {
        match payload(bytes)? {
            (APP, rest) => {
                let (language, index) = decode_language(rest)?;
                let index = index.try_into().map_err(|_| DecodeError::Length)?;
                let index = u32::from_le_bytes(index);
                Ok(Request::App { language, index })
            }
            (START, rest) => {
                let (colours, rest) = decode_colours(rest)?;
                let (language, rest) = decode_language(rest)?;
                let (layout, id) = decode_two(rest)?;
                check_id(id)?;
                check_layout(layout)?;
                Ok(Request::Start {
                    colours,
                    language,
                    layout,
                    id,
                })
            }
            (ICON, id) => {
                let id = core::str::from_utf8(id).map_err(|_| DecodeError::Value)?;
                check_id(id)?;
                Ok(Request::Icon { id })
            }
            (START_FILE, rest) => {
                let (colours, rest) = decode_colours(rest)?;
                let (language, layout) = decode_language(rest)?;
                let layout = core::str::from_utf8(layout).map_err(|_| DecodeError::Value)?;
                check_layout(layout)?;
                Ok(Request::StartFile {
                    colours,
                    language,
                    layout,
                })
            }
            _ => Err(DecodeError::Operation),
        }
    }
}

/// The answer to `APP`: an app's id and name, and where to look for the next.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct App<'a> {
    pub next: u32,
    pub id: &'a str,
    pub name: Name,
}

/// `None`: there are no more.
pub fn encode_app(app: Option<App<'_>>, out: &mut [u8]) -> Result<usize, DecodeError> {
    match app {
        Some(App { next, id, name }) => {
            encode_two(APP, &next.to_le_bytes(), (id, name.as_str()), out)
        }
        None => header(out, PROTOCOL, VERSION, APP, 0, 0),
    }
}

pub fn decode_app(bytes: &[u8]) -> Result<Option<App<'_>>, DecodeError> {
    match payload(bytes)? {
        (APP, []) => Ok(None),
        (APP, rest) => {
            let (next, rest) = rest.split_first_chunk().ok_or(DecodeError::Length)?;
            let next = u32::from_le_bytes(*next);
            let (id, name) = decode_two(rest)?;
            check_id(id)?;
            let name = Name::clean(name).ok_or(DecodeError::Value)?;
            Ok(Some(App { next, id, name }))
        }
        _ => Err(DecodeError::Operation),
    }
}

pub fn encode_outcome(outcome: Outcome, out: &mut [u8]) -> Result<usize, DecodeError> {
    let len = header(out, PROTOCOL, VERSION, START, 0, 1)?;
    out[HEADER_SIZE] = outcome as u8;
    Ok(len)
}

pub fn decode_outcome(bytes: &[u8]) -> Result<Outcome, DecodeError> {
    match payload(bytes)? {
        (START, [number]) => {
            let mut all = Outcome::ALL.into_iter();
            let outcome = all.find(|outcome| *outcome as u8 == *number);
            outcome.ok_or(DecodeError::Value)
        }
        (START, _) => Err(DecodeError::Length),
        _ => Err(DecodeError::Operation),
    }
}

/// The answer to `ICON`, whose capability says the rest.
pub fn encode_icon(out: &mut [u8]) -> Result<usize, DecodeError> {
    header(out, PROTOCOL, VERSION, ICON, 0, 0)
}

pub fn decode_icon(bytes: &[u8]) -> Result<(), DecodeError> {
    match payload(bytes)? {
        (ICON, []) => Ok(()),
        (ICON, _) => Err(DecodeError::Length),
        _ => Err(DecodeError::Operation),
    }
}

#[cfg(test)]
mod tests {
    extern crate std;

    use super::*;
    use std::format;
    use std::string::{String, ToString};

    const KMINES: &str = "org.kde.kmines";

    #[test]
    fn requests_there_and_back() {
        let mut bytes = [0; MAX_ENCODED];
        let long = "a".repeat(ID);
        let language = Language::new("sv").unwrap();
        let colours = core::array::from_fn(|at| at as u8);
        let start = |layout, id| Request::Start {
            colours,
            language,
            layout,
            id,
        };
        let icon = Request::Icon { id: KMINES };
        let app = Request::App { language, index: 7 };
        for request in [app, start("se", KMINES), start("", &long), icon] {
            let len = request.encode(&mut bytes).unwrap();
            assert_eq!(Request::decode(&bytes[..len]), Ok(request));
            assert!(Request::decode(&bytes[..len - 1]).is_err());
        }
        for layout in ["se", ""] {
            let request = Request::StartFile {
                colours,
                language,
                layout,
            };
            let len = request.encode(&mut bytes).unwrap();
            assert_eq!(Request::decode(&bytes[..len]), Ok(request));
        }
        let wrong = Request::StartFile {
            colours,
            language,
            layout: "s e",
        };
        let len = wrong.encode(&mut bytes).unwrap();
        assert_eq!(Request::decode(&bytes[..len]), Err(DecodeError::Value));
        let len = Request::Icon { id: "" }.encode(&mut bytes).unwrap();
        assert_eq!(Request::decode(&bytes[..len]), Err(DecodeError::Value));
        for wrong in [
            start("se", ""),
            start("se 1", KMINES),
            start("123456789", KMINES),
        ] {
            let len = wrong.encode(&mut bytes).unwrap();
            assert_eq!(Request::decode(&bytes[..len]), Err(DecodeError::Value));
        }
        // The first text is said to be longer than all there is.
        let len = start("se", KMINES).encode(&mut bytes).unwrap();
        bytes[HEADER_SIZE + 32] = 200;
        assert_eq!(Request::decode(&bytes[..len]), Err(DecodeError::Length));
        bytes[HEADER_SIZE + 30] = b'/';
        assert_eq!(Request::decode(&bytes[..len]), Err(DecodeError::Value));
        for wrong in ["", "s", "SV", "å", "swe"] {
            assert_eq!(Language::new(wrong), None);
        }
    }

    #[test]
    fn answers_there_and_back() {
        let mut bytes = [0; MAX_ENCODED];
        let name = Name::clean("KMines").unwrap();
        let app = App {
            next: 3,
            id: KMINES,
            name,
        };
        let len = encode_app(Some(app), &mut bytes).unwrap();
        assert_eq!(decode_app(&bytes[..len]), Ok(Some(app)));
        assert!(decode_outcome(&bytes[..len]).is_err());
        let len = encode_icon(&mut bytes).unwrap();
        assert_eq!(decode_icon(&bytes[..len]), Ok(()));
        assert!(decode_app(&bytes[..len]).is_err());
        let len = encode_app(None, &mut bytes).unwrap();
        assert_eq!(decode_app(&bytes[..len]), Ok(None));
        for outcome in Outcome::ALL {
            let len = encode_outcome(outcome, &mut bytes).unwrap();
            assert_eq!(decode_outcome(&bytes[..len]), Ok(outcome));
        }
        let len = encode_outcome(Outcome::Started, &mut bytes).unwrap();
        bytes[HEADER_SIZE] = 8;
        assert_eq!(decode_outcome(&bytes[..len]), Err(DecodeError::Value));
    }

    #[test]
    fn a_name_has_only_what_can_be_seen() {
        let clean = |text: &str| -> Option<String> {
            Name::clean(text).map(|name| name.as_str().to_string())
        };
        assert_eq!(clean("  Text\t\n Editor "), Some("Text Editor".into()));
        assert_eq!(
            clean("\u{202e}Files\x1b[2J\u{200b}"),
            Some("Files[2J".into())
        );
        assert_eq!(clean("Räknare"), Some("Räknare".into()));
        assert_eq!(clean(" \u{feff}\0 "), None);
        // Cut between two characters, and without a space at the end.
        assert_eq!(clean(&"å".repeat(40)), Some("å".repeat(32)));
        let words = format!("{} b", "a".repeat(NAME - 1));
        assert_eq!(clean(&words), Some("a".repeat(NAME - 1)));
    }
}
