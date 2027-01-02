// SPDX-License-Identifier: MIT OR Apache-2.0
//! How the desktop starts installed apps (ADR-0065): protocol 14 on the endpoint `installed-apps`, which the
//! kernel gives the desktop (send and grant) and a worker of its own (receive), the shell without a console.
//!
//! | Op | Request | Answer |
//! |---|---|---|
//! | 1 `APP` | the user's language in two letters (`sv`) and `u32` where to look: 0 for the first app | `u32` where to look for the next one, `u8` 1 if it opens files that the user chooses, else 0, `u8` the [`rights`] that it asks for and `u8` those that it has, with [`rights::SAID`], `u8` the [`Kind`] of the group it is in: what the user has chosen, or else what its maker says, `u8` 1 if its installer wants a shortcut on the desktop that has not been there ([`App::desktop`]), else 0, `u8` 1 if it is still to be fetched ([`App::waits`]), else 0, `u8` the id's length, the id and the name, in that language if the app has one; empty if there are no more |
//! | 2 `START` | the user's language in two letters (`sv`), `u8` the length of the keyboard layout's name, the name (`se`), the app's id, and before the language the theme's colours and after it `u8` what a Windows program runs in ([`Engine`], or 0 for what it says of itself), with an endpoint for its windows ([`crate::windows`], send) | `u8` an [`Outcome`], and with [`Outcome::NoProton`] the id to start it with |
//! | 4 `START_FILE` | the theme's colours, the user's language in two letters and the name of the keyboard layout, with the endpoint for its windows and then the file that the user chose, to read (`READ_AT` of the file service) | as `START` |
//! | 5 `OPEN` | as `START_FILE`, for a Windows program, and after the layout, with its length before it, the name of the file | as `START`, and then the id of the Windows program ([`own_id`]) |
//! | 6 `REMOVE` | the id of a Windows program ([`own_id`]) | as `START`: [`Outcome::Removed`], or why not |
//! | 7 `OPEN_WITH` | as `START` without the engine, and after the endpoint the file for it to open, to read and to write (`PICKED_FILE` of the file service). From now on it opens the files with that ending | as `START` |
//! | 8 `OPENER` | the user's language in two letters and the ending of a file's name ([`Ending`]) | as `APP`: the app that the user has chosen for such files, or empty |
//! | 9 `FORGET` | the ending: the user has chosen one of Toren's own apps | as `OPENER`, empty |
//! | 10 `RIGHTS` | `u8` 0 to look, or 1 and `u8` the [`rights`] that the app has from now on, also if it is open, of those that it asks for (and [`rights::SAID`]), and its id. One of Toren's own apps, whose id has no point, asks for the internet and sound here, and the desktop knows whether it really does (`RUNS` is for those that are open). For a Windows program they are those of all that is on its `C:` | `u8` 1 if that was done, else 0, `u8` the rights that it asks for and `u8` those that it has, with [`rights::SAID`] |
//! | 11 `RUNS` | about one of Toren's own apps that is open: `u64` the badge that the network service knows it by and `u64` the sound service's, each 0 if it has none, and `u8` the [`rights`] that it has from now on | as `RIGHTS`, where only whether it was done says anything |
//! | 12 `GROUP` | `u8` a [`Kind`] and an app's id ([`own_id`]), also one of Toren's own: the user wants it in that group of the menu from now on. 0: which group did the user choose? | `u8` the [`Kind`] that the user has chosen for it, 0 for none, also if it could not be saved |
//! | 13 `PINNED` | `u32` a place in the dock, from 0 | the id of the installed program that the user has pinned there, also if it is not installed any more; empty after the last |
//! | 14 `PIN` | `u8` 1 and the id of an installed program: pin it, last; or 0 and the id: not any more | `u8` 1 if that was done, else 0 |
//! | 15 `ON_DESKTOP` | the id of an installed program that got its shortcut on the desktop ([`App::desktop`]): do not ask for that again | `u8` 1 if that was written down, else 0 |
//! | 3 `ICON` | the app's id | nothing, with a memory object to read if it has an icon that can be shown: `u32` width, `u32` height, eight bytes of nothing, and four bytes (red, green, blue, opacity) for each pixel |
//!
//! The icon has [`EDGE`] pixels on each side. It is a stranger's picture, decoded by a process that gets nothing but the file.
//! The name is a stranger's. What the worker sends has been through [`Name::clean`], and the desktop does not rely on
//! that.

use libtoren::wire::{DecodeError, HEADER_SIZE, Packet, header};

pub const PROTOCOL: u16 = 14;
pub const VERSION: u16 = 18;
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
/// The longest message in either direction: `START`, or the answer to `APP`.
pub const MAX_ENCODED: usize = HEADER_SIZE + BEFORE + 1 + 1 + ID + NAME;
/// The colours, the language and the time zone.
const BEFORE: usize = 34;
/// The app that runs Windows programs, if it is installed. It is not in the list: they are.
pub const WINE: &str = "org.winehq.Wine";
/// Runs the Windows programs that draw with Direct3D (ADR-0072). It needs [`WINE`] beside it, and is not in the list either.
pub const PROTON: &str = "com.valvesoftware.Steam.CompatibilityTool.Proton-GE";
/// The browser that the installer offers.
pub const FIREFOX: &str = "org.mozilla.firefox";
/// How the id of a Windows program begins, which no app from Flathub has: those have at least two points. Then comes the
/// name of its folder, and in the list also `/` and one of its shortcuts in the Start menu, of which it can have several.
pub const WINDOWS: &str = "windows.";

const APP: u32 = 1;
const START: u32 = 2;
const ICON: u32 = 3;
const START_FILE: u32 = 4;
const OPEN: u32 = 5;
const REMOVE: u32 = 6;
const OPEN_WITH: u32 = 7;
const OPENER: u32 = 8;
const FORGET: u32 = 9;
const RIGHTS: u32 = 10;
const RUNS: u32 = 11;
const GROUP: u32 = 12;
const PINNED: u32 = 13;
const PIN: u32 = 14;
const ON_DESKTOP: u32 = 15;

/// The groups that the menu has its programs in. Where a program is says nothing about what it may do: its maker chooses what it is,
/// and the user can move it.
#[derive(Clone, Copy, Debug, Default, Eq, Ord, PartialEq, PartialOrd)]
#[repr(u8)]
pub enum Kind {
    #[default]
    Program = 1,
    Game = 2,
    Tool = 3,
}

impl Kind {
    pub const ALL: [Self; 3] = [Self::Program, Self::Game, Self::Tool];

    /// What a program is that has these categories of freedesktop.org's Desktop Menu Specification.
    pub fn of<'a>(categories: impl IntoIterator<Item = &'a str>) -> Self {
        categories.into_iter().fold(Self::Program, |kind, own| {
            match own {
                // Also one that is made with a tool for something else.
                "Game" => Self::Game,
                "System" | "Settings" | "Development" if kind != Self::Game => Self::Tool,
                _ => kind,
            }
        })
    }

    pub fn from_number(number: u8) -> Option<Self> {
        Self::ALL.into_iter().find(|kind| *kind as u8 == number)
    }

    fn encode(kind: Option<Self>) -> u8 {
        kind.map_or(0, |kind| kind as u8)
    }

    /// 0: none.
    fn decode(number: u8) -> Result<Option<Self>, DecodeError> {
        match Self::from_number(number) {
            None if number != 0 => Err(DecodeError::Value),
            kind => Ok(kind),
        }
    }
}

/// What the user can let an app do or not, as bits (ADR-0065, "What an app may do").
pub mod rights {
    /// Everything on the internet, but not on the home network.
    pub const INTERNET: u8 = 1;
    /// Other machines on the home network.
    pub const HOME: u8 = 2;
    /// Be heard.
    pub const SOUND: u8 = 4;
    /// All of the user's files, but for the settings and what other apps keep for themselves. Off at first.
    pub const FILES: u8 = 16;
    /// Draw with the graphics card, where there is one to lend. Unless the user has said so or not (`SAID_GRAPHICS`), Toren decides,
    /// and says here what it decides now.
    pub const GRAPHICS: u8 = 32;
    pub const ALL: u8 = INTERNET | HOME | SOUND | FILES | GRAPHICS;
    /// No right, but beside those that an app has: the user has said whether it may have `HOME`. Without it the user is asked when
    /// the app tries to reach the home network. The app does not ask for it.
    pub const SAID_HOME: u8 = 8;
    /// The same for `GRAPHICS`: always or never. Without it Toren decides.
    pub const SAID_GRAPHICS: u8 = 64;
    /// What the user has said, beside the rights.
    pub const SAID: u8 = SAID_HOME | SAID_GRAPHICS;
}

/// What the name of a file ends with, after its last point, in small letters: which kind of file it says that it is.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct Ending {
    bytes: [u8; Self::MOST],
    len: u8,
}

impl Ending {
    const MOST: usize = 16;

    /// `path`: the name, or a path that it is the last part of. `None` if it has no ending that can be remembered: only letters
    /// and digits of ASCII, which all known ones have.
    pub fn of(path: &str) -> Option<Self> {
        let name = path.rsplit('/').next()?;
        let (stem, ending) = name.rsplit_once('.')?;
        Self::new(ending).filter(|_| !stem.is_empty())
    }

    fn new(text: &str) -> Option<Self> {
        let mut bytes = [0; Self::MOST];
        bytes
            .get_mut(..text.len())?
            .copy_from_slice(text.as_bytes());
        bytes.make_ascii_lowercase();
        let is_good = !text.is_empty() && text.bytes().all(|b| b.is_ascii_alphanumeric());
        is_good.then_some(Self {
            bytes,
            len: text.len() as u8,
        })
    }

    pub fn as_str(&self) -> &str {
        core::str::from_utf8(&self.bytes[..usize::from(self.len)]).unwrap_or_default()
    }
}

/// What a Windows program runs in.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
#[repr(u8)]
pub enum Engine {
    Wine = 1,
    Proton = 2,
}

impl Engine {
    /// The app that it is.
    pub fn app(self) -> &'static str {
        match self {
            Self::Wine => WINE,
            Self::Proton => PROTON,
        }
    }

    fn decode(number: u8) -> Result<Option<Self>, DecodeError> {
        match number {
            0 => Ok(None),
            1 => Ok(Some(Self::Wine)),
            2 => Ok(Some(Self::Proton)),
            _ => Err(DecodeError::Value),
        }
    }
}

/// The id of the app itself, without which of its programs it is.
pub fn own_id(id: &str) -> &str {
    let end = id
        .strip_prefix(WINDOWS)
        .and_then(|rest| rest.find('/'))
        .map_or(id.len(), |at| WINDOWS.len() + at);
    &id[..end]
}

/// Whether the file is for [`WINE`] to start, by the end of its name, which is what its icon and the question about it go by
/// too. The worker looks into the file.
pub fn is_windows_program(name: &str) -> bool {
    let kind = name.rsplit_once('.').map_or("", |(_, kind)| kind);
    ["exe", "msi"]
        .iter()
        .any(|own| kind.eq_ignore_ascii_case(own))
}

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
        zone: u16,
        /// From now on this Windows program runs in it.
        engine: Option<Engine>,
        layout: &'a str,
        id: &'a str,
    },
    /// Start a Windows program from a file, in the `C:` that it has or gets.
    Open {
        colours: Colours,
        language: Language,
        zone: u16,
        layout: &'a str,
        name: Name,
    },
    Icon {
        id: &'a str,
    },
    /// Have an app open a file of the user's, now and from now on files with that ending.
    OpenWith {
        colours: Colours,
        language: Language,
        zone: u16,
        layout: &'a str,
        id: &'a str,
    },
    /// Which app opens files with this ending.
    Opener {
        language: Language,
        ending: Ending,
    },
    /// No installed app does any more.
    Forget {
        ending: Ending,
    },
    /// Remove a Windows program, with all that is on its `C:`.
    Remove {
        id: &'a str,
    },
    /// What the user lets the app do. `has`: from now on these of the [`rights`] that it asks for.
    Rights {
        id: &'a str,
        has: Option<u8>,
    },
    /// One of Toren's own apps that is open has these [`rights`] from now on. The badges are the numbers by which the
    /// network and the sound service know it, or 0.
    Runs {
        badges: [u64; 2],
        has: u8,
    },
    /// In which group of the menu the user wants this app. `kind`: from now on in this one.
    Group {
        id: &'a str,
        kind: Option<Kind>,
    },
    /// Which installed program the user has pinned to the dock at this place.
    Pinned {
        place: u32,
    },
    /// Pin this installed program to the dock, or not any more.
    Pin {
        id: &'a str,
        on: bool,
    },
    /// This installed program gets its shortcut on the desktop now, and not again ([`App::desktop`]).
    OnDesktop {
        id: &'a str,
    },
    /// A program that is not installed (ADR-0045 section 8).
    StartFile {
        colours: Colours,
        language: Language,
        zone: u16,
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

/// What came of `START`, `START_FILE`, `OPEN` and `REMOVE`.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
#[repr(u8)]
pub enum Outcome {
    Started = 0,
    /// It runs since before. An app and its data are not made for two at a time.
    Running = 1,
    /// There is no memory for one more.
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
    /// The app that opens the file is not installed.
    NoOpener = 8,
    /// The app runs since before, and opens it.
    Passed = 9,
    /// It starts when there is a `C:` for the first Windows program, which takes a minute or so.
    Preparing = 10,
    /// It is gone, with its `C:`.
    Removed = 11,
    /// A Windows program that draws with Direct3D, and [`PROTON`] is not installed.
    NoProton = 12,
    /// It is open, and runs in the other [`Engine`] than the user chose now. Nothing was changed.
    OtherEngine = 13,
}

impl Outcome {
    const ALL: [Self; 14] = [
        Self::Started,
        Self::Running,
        Self::Full,
        Self::NotInstalled,
        Self::Files,
        Self::Failed,
        Self::NoProgram,
        Self::NoLibraries,
        Self::NoOpener,
        Self::Passed,
        Self::Preparing,
        Self::Removed,
        Self::NoProton,
        Self::OtherEngine,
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
    let (first, second) = (first.as_bytes(), second.as_bytes());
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
    one.copy_from_slice(first);
    two.copy_from_slice(second);
    Ok(len)
}

fn encode_text(op: u32, text: &str, out: &mut [u8]) -> Result<usize, DecodeError> {
    let len = header(out, PROTOCOL, VERSION, op, 0, text.len())?;
    out[HEADER_SIZE..len].copy_from_slice(text.as_bytes());
    Ok(len)
}

fn decode_two(payload: &[u8]) -> Result<(&str, &str), DecodeError> {
    let (&long, rest) = payload.split_first().ok_or(DecodeError::Length)?;
    let (first, second) = rest
        .split_at_checked(long.into())
        .ok_or(DecodeError::Length)?;
    let text = |bytes| core::str::from_utf8(bytes).map_err(|_| DecodeError::Value);
    Ok((text(first)?, text(second)?))
}

/// The language, and what comes after it.
fn decode_language(payload: &[u8]) -> Result<(Language, &[u8]), DecodeError> {
    let (language, rest) = payload.split_at_checked(2).ok_or(DecodeError::Length)?;
    let language = core::str::from_utf8(language).ok().and_then(Language::new);
    Ok((language.ok_or(DecodeError::Value)?, rest))
}

/// The number of the user's time zone (`toren_time::Zone::raw`), and what comes after it. Who reads it looks whether there is such a zone.
fn decode_zone(payload: &[u8]) -> Result<(u16, &[u8]), DecodeError> {
    let (zone, rest) = payload.split_first_chunk().ok_or(DecodeError::Length)?;
    Ok((u16::from_le_bytes(*zone), rest))
}

fn decode_ending(ending: &[u8]) -> Result<Ending, DecodeError> {
    let ending = core::str::from_utf8(ending).ok().and_then(Ending::new);
    ending.ok_or(DecodeError::Value)
}

fn decode_colours(payload: &[u8]) -> Result<(Colours, &[u8]), DecodeError> {
    let (colours, rest) = payload.split_first_chunk().ok_or(DecodeError::Length)?;
    Ok((*colours, rest))
}

/// What a start has before its texts.
fn before(colours: Colours, language: Language, zone: u16) -> [u8; BEFORE] {
    let mut before = [0; BEFORE];
    let (first, last) = before.split_at_mut(colours.len());
    first.copy_from_slice(&colours);
    let (letters, number) = last.split_at_mut(language.0.len());
    letters.copy_from_slice(&language.0);
    number.copy_from_slice(&zone.to_le_bytes());
    before
}

fn check_id(id: &str) -> Result<(), DecodeError> {
    match id.len() {
        1..=ID => Ok(()),
        _ => Err(DecodeError::Value),
    }
}

fn check_rights(rights: u8) -> Result<(), DecodeError> {
    match rights {
        has if has & !(rights::ALL | rights::SAID) == 0 => Ok(()),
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
            Request::App { .. }
            | Request::Icon { .. }
            | Request::Remove { .. }
            | Request::Rights { .. }
            | Request::Runs { .. }
            | Request::Opener { .. }
            | Request::Group { .. }
            | Request::Pinned { .. }
            | Request::Pin { .. }
            | Request::OnDesktop { .. }
            | Request::Forget { .. } => 0,
            Request::Start { .. } => 1,
            Request::StartFile { .. } | Request::Open { .. } | Request::OpenWith { .. } => 2,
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
                zone,
                engine,
                layout,
                id,
            } => {
                let mut start = [0; BEFORE + 1];
                start[..BEFORE].copy_from_slice(&before(colours, language, zone));
                start[BEFORE] = engine.map_or(0, |engine| engine as u8);
                encode_two(START, &start, (layout, id), out)
            }
            Request::OpenWith {
                colours,
                language,
                zone,
                layout,
                id,
            } => encode_two(
                OPEN_WITH,
                &before(colours, language, zone),
                (layout, id),
                out,
            ),
            Request::Opener { language, ending } => {
                let ending = ending.as_str().as_bytes();
                let len = header(out, PROTOCOL, VERSION, OPENER, 0, 2 + ending.len())?;
                let (letters, rest) = out[HEADER_SIZE..len].split_at_mut(2);
                letters.copy_from_slice(&language.0);
                rest.copy_from_slice(ending);
                Ok(len)
            }
            Request::Forget { ending } => encode_text(FORGET, ending.as_str(), out),
            Request::Open {
                colours,
                language,
                zone,
                layout,
                name,
            } => {
                let texts = (layout, name.as_str());
                encode_two(OPEN, &before(colours, language, zone), texts, out)
            }
            Request::Icon { id } => encode_text(ICON, id, out),
            Request::Remove { id } => encode_text(REMOVE, id, out),
            Request::OnDesktop { id } => encode_text(ON_DESKTOP, id, out),
            Request::Rights { id, has } => {
                let len = header(out, PROTOCOL, VERSION, RIGHTS, 0, 2 + id.len())?;
                let (first, rest) = out[HEADER_SIZE..len].split_at_mut(2);
                first.copy_from_slice(&[has.is_some().into(), has.unwrap_or(0)]);
                rest.copy_from_slice(id.as_bytes());
                Ok(len)
            }
            Request::Group { id, kind } => {
                let len = header(out, PROTOCOL, VERSION, GROUP, 0, 1 + id.len())?;
                let (first, rest) = out[HEADER_SIZE..len].split_at_mut(1);
                first[0] = Kind::encode(kind);
                rest.copy_from_slice(id.as_bytes());
                Ok(len)
            }
            Request::Pinned { place } => {
                let len = header(out, PROTOCOL, VERSION, PINNED, 0, 4)?;
                out[HEADER_SIZE..len].copy_from_slice(&place.to_le_bytes());
                Ok(len)
            }
            Request::Pin { id, on } => {
                let len = header(out, PROTOCOL, VERSION, PIN, 0, 1 + id.len())?;
                out[HEADER_SIZE] = on.into();
                out[HEADER_SIZE + 1..len].copy_from_slice(id.as_bytes());
                Ok(len)
            }
            Request::Runs { badges, has } => {
                let len = header(out, PROTOCOL, VERSION, RUNS, 0, 17)?;
                let (known, last) = out[HEADER_SIZE..len].split_at_mut(16);
                known.copy_from_slice(badges.map(u64::to_le_bytes).as_flattened());
                last.copy_from_slice(&[has]);
                Ok(len)
            }
            Request::StartFile {
                colours,
                language,
                zone,
                layout,
            } => {
                let before = before(colours, language, zone);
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
            (op @ (START | OPEN_WITH), rest) => {
                let (colours, rest) = decode_colours(rest)?;
                let (language, rest) = decode_language(rest)?;
                let (zone, mut rest) = decode_zone(rest)?;
                let mut engine = None;
                if op == START {
                    let (number, more) = rest.split_first().ok_or(DecodeError::Length)?;
                    (engine, rest) = (Engine::decode(*number)?, more);
                }
                let (layout, id) = decode_two(rest)?;
                check_id(id)?;
                check_layout(layout)?;
                Ok(match op {
                    START => Request::Start {
                        colours,
                        language,
                        zone,
                        engine,
                        layout,
                        id,
                    },
                    _ => Request::OpenWith {
                        colours,
                        language,
                        zone,
                        layout,
                        id,
                    },
                })
            }
            (OPENER, rest) => {
                let (language, ending) = decode_language(rest)?;
                let ending = decode_ending(ending)?;
                Ok(Request::Opener { language, ending })
            }
            (FORGET, ending) => decode_ending(ending).map(|ending| Request::Forget { ending }),
            (RIGHTS, rest) => {
                let (&[changes, has], id) = rest.split_first_chunk().ok_or(DecodeError::Length)?;
                let id = core::str::from_utf8(id).map_err(|_| DecodeError::Value)?;
                check_id(id)?;
                check_rights(has)?;
                let has = match changes {
                    0 => None,
                    1 => Some(has),
                    _ => return Err(DecodeError::Value),
                };
                Ok(Request::Rights { id, has })
            }
            (RUNS, rest) => {
                let (net, rest) = rest.split_first_chunk().ok_or(DecodeError::Length)?;
                let (sound, rest) = rest.split_first_chunk().ok_or(DecodeError::Length)?;
                let &[has] = rest else {
                    return Err(DecodeError::Length);
                };
                check_rights(has)?;
                let badges = [net, sound].map(|badge| u64::from_le_bytes(*badge));
                Ok(Request::Runs { badges, has })
            }
            (GROUP, rest) => {
                let (kind, id) = rest.split_first().ok_or(DecodeError::Length)?;
                let id = core::str::from_utf8(id).map_err(|_| DecodeError::Value)?;
                check_id(id)?;
                let kind = Kind::decode(*kind)?;
                Ok(Request::Group { id, kind })
            }
            (PINNED, place) => {
                let place = place.try_into().map_err(|_| DecodeError::Length)?;
                let place = u32::from_le_bytes(place);
                Ok(Request::Pinned { place })
            }
            (PIN, rest) => {
                let (on, id) = rest.split_first().ok_or(DecodeError::Length)?;
                let id = core::str::from_utf8(id).map_err(|_| DecodeError::Value)?;
                check_id(id)?;
                let on = decode_bool(*on)?;
                Ok(Request::Pin { id, on })
            }
            (op @ (ICON | REMOVE | ON_DESKTOP), id) => {
                let id = core::str::from_utf8(id).map_err(|_| DecodeError::Value)?;
                check_id(id)?;
                Ok(match op {
                    REMOVE => Request::Remove { id },
                    ON_DESKTOP => Request::OnDesktop { id },
                    _ => Request::Icon { id },
                })
            }
            (OPEN, rest) => {
                let (colours, rest) = decode_colours(rest)?;
                let (language, rest) = decode_language(rest)?;
                let (zone, rest) = decode_zone(rest)?;
                let (layout, name) = decode_two(rest)?;
                check_layout(layout)?;
                Ok(Request::Open {
                    colours,
                    language,
                    zone,
                    layout,
                    name: Name::clean(name).ok_or(DecodeError::Value)?,
                })
            }
            (START_FILE, rest) => {
                let (colours, rest) = decode_colours(rest)?;
                let (language, rest) = decode_language(rest)?;
                let (zone, layout) = decode_zone(rest)?;
                let layout = core::str::from_utf8(layout).map_err(|_| DecodeError::Value)?;
                check_layout(layout)?;
                Ok(Request::StartFile {
                    colours,
                    language,
                    zone,
                    layout,
                })
            }
            _ => Err(DecodeError::Operation),
        }
    }
}

/// The answer to `APP`, and to `OPENER` and `FORGET`, where `next`, `asks` and `has` say nothing: an app's id and name, and where to look for the next.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct App<'a> {
    pub next: u32,
    pub id: &'a str,
    pub name: Name,
    /// It opens files that the user chooses.
    pub opens: bool,
    /// The [`rights`] that it asks for, and what it has of that.
    pub asks: u8,
    pub has: u8,
    /// The group that it is in: what the user has chosen, or else what its maker says that it is.
    pub kind: Kind,
    /// Its installer has put a shortcut on the desktop of its `C:`, and Toren's has not had it yet (ADR-0083).
    pub desktop: bool,
    /// It is not here yet: the user chose it when Toren was installed, and the package service fetches it. It cannot be started.
    pub waits: bool,
}

/// `None`: there are no more.
pub fn encode_app(app: Option<App<'_>>, out: &mut [u8]) -> Result<usize, DecodeError> {
    match app {
        Some(app) => {
            let [a, b, c, d] = app.next.to_le_bytes();
            let before = [
                a,
                b,
                c,
                d,
                app.opens.into(),
                app.asks,
                app.has,
                app.kind as u8,
                app.desktop.into(),
                app.waits.into(),
            ];
            encode_two(APP, &before, (app.id, app.name.as_str()), out)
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
            let (opens, rest) = match rest {
                [opens @ (0 | 1), rest @ ..] => (*opens == 1, rest),
                [] => return Err(DecodeError::Length),
                _ => return Err(DecodeError::Value),
            };
            let (&[asks, has, kind, desktop, waits], rest) =
                rest.split_first_chunk().ok_or(DecodeError::Length)?;
            let (desktop, waits) = (decode_bool(desktop)?, decode_bool(waits)?);
            let kind = Kind::from_number(kind).ok_or(DecodeError::Value)?;
            if asks & !rights::ALL != 0 || has & !(asks | rights::SAID) != 0 {
                return Err(DecodeError::Value);
            }
            let (id, name) = decode_two(rest)?;
            check_id(id)?;
            let name = Name::clean(name).ok_or(DecodeError::Value)?;
            Ok(Some(App {
                next,
                id,
                name,
                opens,
                asks,
                has,
                kind,
                desktop,
                waits,
            }))
        }
        _ => Err(DecodeError::Operation),
    }
}

/// The answer to `GROUP`. `None`: the user has chosen none.
pub fn encode_group(kind: Option<Kind>, out: &mut [u8]) -> Result<usize, DecodeError> {
    let len = header(out, PROTOCOL, VERSION, GROUP, 0, 1)?;
    out[HEADER_SIZE] = Kind::encode(kind);
    Ok(len)
}

pub fn decode_group(bytes: &[u8]) -> Result<Option<Kind>, DecodeError> {
    match payload(bytes)? {
        (GROUP, &[kind]) => Kind::decode(kind),
        (GROUP, _) => Err(DecodeError::Length),
        _ => Err(DecodeError::Operation),
    }
}

fn decode_bool(byte: u8) -> Result<bool, DecodeError> {
    match byte {
        0 => Ok(false),
        1 => Ok(true),
        _ => Err(DecodeError::Value),
    }
}

/// The answer to `PINNED`. Empty: there are no more.
pub fn encode_pinned(id: &str, out: &mut [u8]) -> Result<usize, DecodeError> {
    let len = header(out, PROTOCOL, VERSION, PINNED, 0, id.len())?;
    out[HEADER_SIZE..len].copy_from_slice(id.as_bytes());
    Ok(len)
}

/// `None`: there are no more.
pub fn decode_pinned(bytes: &[u8]) -> Result<Option<&str>, DecodeError> {
    match payload(bytes)? {
        (PINNED, []) => Ok(None),
        (PINNED, id) => {
            let id = core::str::from_utf8(id).map_err(|_| DecodeError::Value)?;
            check_id(id)?;
            Ok(Some(id))
        }
        _ => Err(DecodeError::Operation),
    }
}

/// The answer to `ON_DESKTOP`: whether it was written down.
pub fn encode_on_desktop(is_done: bool, out: &mut [u8]) -> Result<usize, DecodeError> {
    let len = header(out, PROTOCOL, VERSION, ON_DESKTOP, 0, 1)?;
    out[HEADER_SIZE] = is_done.into();
    Ok(len)
}

pub fn decode_on_desktop(bytes: &[u8]) -> Result<bool, DecodeError> {
    match payload(bytes)? {
        (ON_DESKTOP, &[is_done]) => decode_bool(is_done),
        (ON_DESKTOP, _) => Err(DecodeError::Length),
        _ => Err(DecodeError::Operation),
    }
}

/// The answer to `PIN`: whether it was done.
pub fn encode_pin(is_done: bool, out: &mut [u8]) -> Result<usize, DecodeError> {
    let len = header(out, PROTOCOL, VERSION, PIN, 0, 1)?;
    out[HEADER_SIZE] = is_done.into();
    Ok(len)
}

pub fn decode_pin(bytes: &[u8]) -> Result<bool, DecodeError> {
    match payload(bytes)? {
        (PIN, &[is_done]) => decode_bool(is_done),
        (PIN, _) => Err(DecodeError::Length),
        _ => Err(DecodeError::Operation),
    }
}

/// `id`: of the Windows program that a file became, or empty.
pub fn encode_outcome(outcome: Outcome, id: &str, out: &mut [u8]) -> Result<usize, DecodeError> {
    let len = header(out, PROTOCOL, VERSION, START, 0, 1 + id.len())?;
    let (number, rest) = out[HEADER_SIZE..len].split_at_mut(1);
    number[0] = outcome as u8;
    rest.copy_from_slice(id.as_bytes());
    Ok(len)
}

pub fn decode_outcome(bytes: &[u8]) -> Result<(Outcome, &str), DecodeError> {
    match payload(bytes)? {
        (START, [number, id @ ..]) if id.len() <= ID => {
            let mut all = Outcome::ALL.into_iter();
            let outcome = all.find(|outcome| *outcome as u8 == *number);
            let id = core::str::from_utf8(id).map_err(|_| DecodeError::Value)?;
            Ok((outcome.ok_or(DecodeError::Value)?, id))
        }
        (START, _) => Err(DecodeError::Length),
        _ => Err(DecodeError::Operation),
    }
}

/// The answer to `RIGHTS`.
#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub struct Rights {
    /// What the app asks for, and what it has of that.
    pub asks: u8,
    pub has: u8,
    /// It was changed, or there was nothing to change.
    pub is_done: bool,
}

pub fn encode_rights(rights: Rights, out: &mut [u8]) -> Result<usize, DecodeError> {
    let len = header(out, PROTOCOL, VERSION, RIGHTS, 0, 3)?;
    out[HEADER_SIZE..len].copy_from_slice(&[rights.is_done.into(), rights.asks, rights.has]);
    Ok(len)
}

pub fn decode_rights(bytes: &[u8]) -> Result<Rights, DecodeError> {
    match payload(bytes)? {
        (RIGHTS, &[done @ 0..=1, asks, has])
            if asks & !rights::ALL == 0 && has & !(asks | rights::SAID) == 0 =>
        {
            Ok(Rights {
                asks,
                has,
                is_done: done == 1,
            })
        }
        (RIGHTS, [_, _, _]) => Err(DecodeError::Value),
        (RIGHTS, _) => Err(DecodeError::Length),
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
    fn windows_programs_by_name() {
        for name in ["a.exe", "A b.Setup.EXE", "å.msi", ".exe"] {
            assert!(is_windows_program(name), "{name}");
        }
        for name in ["exe", "a.exe.txt", "a.ex", "a.exe ", "", "msi"] {
            assert!(!is_windows_program(name), "{name}");
        }
    }

    #[test]
    fn ids_of_windows_programs() {
        for (id, own) in [
            ("windows.npp/a/b.lnk", "windows.npp"),
            ("windows.npp", "windows.npp"),
            (KMINES, KMINES),
            ("windows.", "windows."),
            ("", ""),
        ] {
            assert_eq!(own_id(id), own);
        }
    }

    #[test]
    fn endings() {
        for (path, ending) in [
            ("a.txt", Some("txt")),
            ("/b.c/A.TAR.GZ", Some("gz")),
            ("a.1234567890abcdef", Some("1234567890abcdef")),
            ("a.1234567890abcdefg", None),
            ("a", None),
            (".txt", None),
            ("a.", None),
            ("a.b c", None),
            ("a.\u{e5}", None),
            ("b.c/a", None),
        ] {
            let found = Ending::of(path);
            assert_eq!(found.as_ref().map(Ending::as_str), ending, "{path}");
        }
    }

    #[test]
    fn requests_there_and_back() {
        let mut bytes = [0; MAX_ENCODED];
        let long = "a".repeat(ID);
        let language = Language::new("sv").unwrap();
        let zone = 0x1234;
        let colours = core::array::from_fn(|at| at as u8);
        let start = |layout, id| Request::Start {
            colours,
            language,
            zone,
            engine: Some(Engine::Proton),
            layout,
            id,
        };
        let open = |name| Request::Open {
            colours,
            language,
            zone,
            layout: "se",
            name: Name::clean(name).unwrap(),
        };
        let icon = Request::Icon { id: KMINES };
        let app = Request::App { language, index: 7 };
        let remove = Request::Remove { id: "windows.npp" };
        let on_desktop = Request::OnDesktop {
            id: "windows.npp/a.lnk",
        };
        let ending = Ending::of("a.md").unwrap();
        let opener = Request::Opener { language, ending };
        let forget = Request::Forget { ending };
        let with = Request::OpenWith {
            colours,
            language,
            zone,
            layout: "se",
            id: "windows.npp/a.lnk",
        };
        for request in [opener, forget, with, on_desktop] {
            let len = request.encode(&mut bytes).unwrap();
            assert_eq!(Request::decode(&bytes[..len]), Ok(request));
        }
        let len = opener.encode(&mut bytes).unwrap();
        bytes[len - 1] = b'/';
        assert_eq!(Request::decode(&bytes[..len]), Err(DecodeError::Value));
        let rights = |has| Request::Rights { id: KMINES, has };
        for request in [
            rights(None),
            rights(Some(0)),
            rights(Some(rights::ALL | rights::SAID)),
        ] {
            let len = request.encode(&mut bytes).unwrap();
            assert_eq!(Request::decode(&bytes[..len]), Ok(request));
        }
        let len = rights(Some(128)).encode(&mut bytes).unwrap();
        assert_eq!(Request::decode(&bytes[..len]), Err(DecodeError::Value));
        for request in [app, start("se", KMINES), start("", &long), icon, remove] {
            let len = request.encode(&mut bytes).unwrap();
            assert_eq!(Request::decode(&bytes[..len]), Ok(request));
            assert!(Request::decode(&bytes[..len - 1]).is_err());
        }
        for engine in [None, Some(Engine::Wine)] {
            let request = Request::Start {
                colours,
                language,
                zone,
                engine,
                layout: "se",
                id: KMINES,
            };
            let len = request.encode(&mut bytes).unwrap();
            assert_eq!(Request::decode(&bytes[..len]), Ok(request));
        }
        for request in [open("Räkna ut.exe"), open(&long[..NAME])] {
            let len = request.encode(&mut bytes).unwrap();
            assert_eq!(Request::decode(&bytes[..len]), Ok(request));
        }
        // A file without a name.
        let len = open("a").encode(&mut bytes).unwrap();
        bytes[len - 1] = b' ';
        assert_eq!(Request::decode(&bytes[..len]), Err(DecodeError::Value));
        for layout in ["se", ""] {
            let request = Request::StartFile {
                colours,
                language,
                zone,
                layout,
            };
            let len = request.encode(&mut bytes).unwrap();
            assert_eq!(Request::decode(&bytes[..len]), Ok(request));
        }
        let wrong = Request::StartFile {
            colours,
            language,
            zone,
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
        bytes[HEADER_SIZE + 35] = 200;
        assert_eq!(Request::decode(&bytes[..len]), Err(DecodeError::Length));
        bytes[HEADER_SIZE + 34] = 3;
        assert_eq!(Request::decode(&bytes[..len]), Err(DecodeError::Value));
        bytes[HEADER_SIZE + 30] = b'/';
        assert_eq!(Request::decode(&bytes[..len]), Err(DecodeError::Value));
        for wrong in ["", "s", "SV", "å", "swe"] {
            assert_eq!(Language::new(wrong), None);
        }
    }

    #[test]
    fn what_the_maker_says_chooses_the_group() {
        for (categories, kind) in [
            ("", Kind::Program),
            ("Office;Viewer;", Kind::Program),
            ("Game;ActionGame;", Kind::Game),
            ("System;Emulator;Game;", Kind::Game),
            ("Game;Development;", Kind::Game),
            ("GNOME;GTK;System;", Kind::Tool),
            ("Development;IDE;Utility", Kind::Tool),
            ("game", Kind::Program),
        ] {
            assert_eq!(Kind::of(categories.split(';')), kind, "{categories}");
        }
    }

    #[test]
    fn groups_there_and_back() {
        let mut bytes = [0; MAX_ENCODED];
        let long = "a".repeat(ID);
        for kind in Kind::ALL.into_iter().map(Some).chain([None]) {
            for id in ["files", KMINES, &long] {
                let request = Request::Group { id, kind };
                let len = request.encode(&mut bytes).unwrap();
                assert_eq!(Request::decode(&bytes[..len]), Ok(request));
                assert!(Request::decode(&bytes[..HEADER_SIZE]).is_err());
                bytes[HEADER_SIZE] = 4;
                assert_eq!(Request::decode(&bytes[..len]), Err(DecodeError::Value));
            }
            let len = encode_group(kind, &mut bytes).unwrap();
            assert_eq!(decode_group(&bytes[..len]), Ok(kind));
            bytes[HEADER_SIZE] = 4;
            assert_eq!(decode_group(&bytes[..len]), Err(DecodeError::Value));
        }
        let none = Request::Group { id: "", kind: None };
        let len = none.encode(&mut bytes).unwrap();
        assert_eq!(Request::decode(&bytes[..len]), Err(DecodeError::Value));
    }

    #[test]
    fn pins_there_and_back() {
        let mut bytes = [0; MAX_ENCODED];
        for on in [false, true] {
            let request = Request::Pin { id: KMINES, on };
            let len = request.encode(&mut bytes).unwrap();
            assert_eq!(Request::decode(&bytes[..len]), Ok(request));
            bytes[HEADER_SIZE] = 2;
            assert_eq!(Request::decode(&bytes[..len]), Err(DecodeError::Value));
            let len = encode_pin(on, &mut bytes).unwrap();
            assert_eq!(decode_pin(&bytes[..len]), Ok(on));
            bytes[HEADER_SIZE] = 2;
            assert_eq!(decode_pin(&bytes[..len]), Err(DecodeError::Value));
        }
        let none = Request::Pin { id: "", on: true };
        let len = none.encode(&mut bytes).unwrap();
        assert_eq!(Request::decode(&bytes[..len]), Err(DecodeError::Value));
        let request = Request::Pinned { place: 7 };
        let len = request.encode(&mut bytes).unwrap();
        assert_eq!(Request::decode(&bytes[..len]), Ok(request));
        for id in [Some(KMINES), None] {
            let len = encode_pinned(id.unwrap_or(""), &mut bytes).unwrap();
            assert_eq!(decode_pinned(&bytes[..len]), Ok(id));
        }
        assert!(decode_pin(&bytes[..HEADER_SIZE]).is_err());
        for is_done in [true, false] {
            let len = encode_on_desktop(is_done, &mut bytes).unwrap();
            assert_eq!(decode_on_desktop(&bytes[..len]), Ok(is_done));
            assert!(decode_pin(&bytes[..len]).is_err());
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
            opens: true,
            asks: rights::INTERNET | rights::HOME,
            has: rights::HOME | rights::SAID_HOME,
            kind: Kind::Game,
            desktop: true,
            waits: true,
        };
        for app in [
            App {
                opens: false,
                desktop: false,
                waits: false,
                ..app
            },
            app,
        ] {
            let len = encode_app(Some(app), &mut bytes).unwrap();
            assert_eq!(decode_app(&bytes[..len]), Ok(Some(app)));
            assert!(decode_outcome(&bytes[..len]).is_err());
        }
        bytes[HEADER_SIZE + 4] = 2;
        let len = encode_app(Some(app), &mut [0; MAX_ENCODED]).unwrap();
        assert_eq!(decode_app(&bytes[..len]), Err(DecodeError::Value));
        // It has something that it does not ask for, and asks for something that there is not.
        for (asks, has) in [(rights::INTERNET, rights::SOUND), (rights::SAID_HOME, 0)] {
            let len = encode_app(Some(App { asks, has, ..app }), &mut bytes).unwrap();
            assert_eq!(decode_app(&bytes[..len]), Err(DecodeError::Value));
        }
        let mut own = Rights {
            asks: rights::INTERNET | rights::SOUND,
            has: rights::SOUND | rights::SAID_HOME,
            is_done: true,
        };
        let len = encode_rights(own, &mut bytes).unwrap();
        assert_eq!(decode_rights(&bytes[..len]), Ok(own));
        // It has something that it does not ask for.
        own.has = rights::HOME;
        let len = encode_rights(own, &mut bytes).unwrap();
        assert_eq!(decode_rights(&bytes[..len]), Err(DecodeError::Value));
        let len = encode_icon(&mut bytes).unwrap();
        assert_eq!(decode_icon(&bytes[..len]), Ok(()));
        assert!(decode_app(&bytes[..len]).is_err());
        let len = encode_app(None, &mut bytes).unwrap();
        assert_eq!(decode_app(&bytes[..len]), Ok(None));
        for outcome in Outcome::ALL {
            for id in ["", "windows.npp", &"a".repeat(ID)] {
                let len = encode_outcome(outcome, id, &mut bytes).unwrap();
                assert_eq!(decode_outcome(&bytes[..len]), Ok((outcome, id)));
            }
        }
        let len = encode_outcome(Outcome::Started, "", &mut bytes).unwrap();
        bytes[HEADER_SIZE] = Outcome::ALL.len() as u8;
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
