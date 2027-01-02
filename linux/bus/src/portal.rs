// SPDX-License-Identifier: MIT OR Apache-2.0

//! The part of the desktop portal (`org.freedesktop.portal.Desktop`) that asks the user for files (ADR-0065, step 9).
//!
//! An app sees none of the user's files. When it wants one, its toolkit asks the portal, and Toren's own file dialog opens:
//! what the user picks there, the app gets, and nothing else. This is the side of the bus. It turns the programs' calls into
//! [`Question`]s and the answers into theirs. Who draws the dialog, and how a file gets into the app, is up to the caller.
//!
//! It is a program on the bus like the others, only that it is here. So the bus needs no rules for it.
//!
//! Written from the documentation of the [file chooser](https://flatpak.github.io/xdg-desktop-portal/docs/doc-org.freedesktop.portal.FileChooser.html)
//! and of [requests](https://flatpak.github.io/xdg-desktop-portal/docs/doc-org.freedesktop.portal.Request.html).
//!
//! The programs can also ask how the desktop looks ([settings](https://flatpak.github.io/xdg-desktop-portal/docs/doc-org.freedesktop.portal.Settings.html)):
//! whether it is dark. That stays as it was when the app started.

use super::wire::{self, Reader};
use super::*;

pub(crate) const NAME: &str = "org.freedesktop.portal.Desktop";
pub(crate) const PLACE: &str = "/org/freedesktop/portal/desktop";
pub(crate) const CHOOSER: &str = "org.freedesktop.portal.FileChooser";
/// Where a running app hears of files to open, from the [desktop entry specification](https://specifications.freedesktop.org/desktop-entry-spec/latest/dbus.html).
pub(crate) const APPLICATION: &str = "org.freedesktop.Application";
pub(crate) const REQUEST: &str = "org.freedesktop.portal.Request";
/// Of the file chooser, as it is documented.
const VERSION: u32 = 4;
pub(crate) const SETTINGS: &str = "org.freedesktop.portal.Settings";
const SETTINGS_VERSION: u32 = 2;
/// To [show where a file is, or open it](https://flatpak.github.io/xdg-desktop-portal/docs/doc-org.freedesktop.portal.OpenURI.html), but no address.
pub(crate) const OPENER: &str = "org.freedesktop.portal.OpenURI";
const OPENER_VERSION: u32 = 3;
/// Where programs ask the file manager to show their files, from the [specification](https://www.freedesktop.org/wiki/Specifications/file-manager-interface/).
/// Also the name on the bus.
pub(crate) const MANAGER: &str = "org.freedesktop.FileManager1";
pub(crate) const MANAGER_PLACE: &str = "/org/freedesktop/FileManager1";
/// The name on the bus of what opens files of all kinds. GLib does not ask the portal outside Flatpak, but it finds a program that says
/// that it opens such files, and tells it of them here ([`APPLICATION`]). Who starts the apps has to say so in a desktop file.
pub const HANDLER: &str = "org.toren.Open";
pub(crate) const HANDLER_PLACE: &str = "/org/toren/Open";
/// The one group of settings that there is, and the setting in it.
pub(crate) const APPEARANCE: &str = "org.freedesktop.appearance";
pub(crate) const SCHEME: &str = "color-scheme";

/// Questions of one app without an answer. One dialog can be open at a time, so more make no sense.
const MAX_QUESTIONS: usize = 8;
const MAX_TOKEN: usize = 64;
/// As long as a file's name can be.
const MAX_NAME: usize = 255;

/// What a program wants the user to pick.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Wanted {
    File {
        multiple: bool,
    },
    Folder,
    /// A file to write to, which may be new.
    Save,
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct Question {
    /// No other question gets the same.
    pub number: u32,
    pub wanted: Wanted,
    /// What the program proposes to call the file, for [`Wanted::Save`]. Never a path.
    pub name: String,
    /// The endings of the files that the program can read, in small letters. Empty: any.
    pub endings: Vec<String>,
    /// What the program calls these files.
    pub label: String,
}

/// A program wants the user to see where files are, or to have one opened.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct Shown {
    /// The files, or the folders: whole paths, or what [`Bus::pass`] was told.
    pub paths: Vec<Vec<u8>>,
    /// In another program.
    pub opens: bool,
    from: String,
    /// Of the call, if it wants an answer.
    serial: Option<u32>,
    /// Where the portal tells how it went.
    handle: Option<String>,
}

/// How the user answered.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Answer<'a> {
    /// Where the program finds the files: whole paths.
    Files(&'a [&'a [u8]]),
    Cancelled,
    /// It could not be asked.
    Failed,
}

impl Answer<'_> {
    pub(crate) const DONE: u32 = 0;
    pub(crate) const CANCELLED: u32 = 1;
    const OTHER: u32 = 2;
}

/// What programs should look like, with the numbers of the documentation.
#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub enum Scheme {
    /// The program decides.
    #[default]
    Any = 0,
    Dark = 1,
    Light = 2,
}

struct Open {
    number: u32,
    /// Who asked, by its own name.
    from: String,
    /// Where the answer is told.
    handle: String,
}

pub struct Portal {
    program: Program,
    scheme: Scheme,
    serial: u32,
    count: u32,
    open: Vec<Open>,
    /// Those that the caller has not seen yet.
    new: VecDeque<Question>,
    /// The same for these.
    shown: VecDeque<Shown>,
    /// The number of the last call that gave the app a file, until there is an answer, and then whether it took it.
    given: Option<(u32, Option<bool>)>,
}

impl Portal {
    /// Has to come before the programs, so that none can take its name.
    pub fn start(bus: &mut Bus, scheme: Scheme) -> Portal {
        let program = bus.connect(1);
        let mut portal = Portal {
            program,
            scheme,
            serial: 0,
            count: 0,
            open: Vec::new(),
            new: VecDeque::new(),
            shown: VecDeque::new(),
            given: None,
        };
        let digits = format!("{}", bus.user);
        let digits: String = digits.bytes().map(|b| format!("{b:02x}")).collect();
        bus.receive(
            program,
            format!("\0AUTH EXTERNAL {digits}\r\nBEGIN\r\n").as_bytes(),
        );
        bus.sent(program, bus.output(program).len());
        portal.ask_bus(bus, "Hello", Values::default());
        for name in [NAME, MANAGER, HANDLER] {
            let mut name = Values::text(name);
            name.types.push('u');
            name.values.u32(DO_NOT_QUEUE);
            portal.ask_bus(bus, "RequestName", name);
        }
        // Programs that end. Their questions go with them.
        let rule = "type='signal',member='NameOwnerChanged',arg2=''";
        portal.ask_bus(bus, "AddMatch", Values::text(rule));
        portal
    }

    fn ask_bus(&mut self, bus: &mut Bus, member: &str, values: Values) {
        let header = Header {
            kind: CALL,
            path: Some(PATH.into()),
            interface: Some(BUS.into()),
            member: Some(member.into()),
            destination: Some(BUS.into()),
            ..Header::default()
        };
        self.send(bus, header, values);
    }

    fn send(&mut self, bus: &mut Bus, mut header: Header, values: Values) {
        self.serial = self.serial.checked_add(1).unwrap_or(1);
        header.serial = self.serial;
        header.signature = values.types;
        bus.receive(self.program, &header.write(&values.values.data));
    }

    /// Read what programs asked, after every [`Bus::receive`] and [`Bus::disconnect`].
    pub fn serve(&mut self, bus: &mut Bus) {
        loop {
            // Only whole messages are put there, and all of it is read at once.
            let data = bus.output(self.program).to_vec();
            if data.is_empty() {
                return;
            }
            bus.sent(self.program, data.len());
            let mut rest = &data[..];
            while let Some(len) = rest.first_chunk().and_then(wire::message_len) {
                let Some((message, after)) = rest.split_at_checked(len) else {
                    break;
                };
                rest = after;
                if let Some((header, body)) = wire::read(message) {
                    self.message(bus, &header, body);
                }
            }
        }
    }

    /// Have the running app `id` open the file at `path`. `false`: none of its programs has that name now.
    pub fn open_file(&mut self, bus: &mut Bus, id: &str, path: &[u8]) -> bool {
        if !is_name(id) || bus.owner(id).is_none() {
            return false;
        }
        let mut values = Values {
            types: "asa{sv}".into(),
            ..Values::default()
        };
        values.values.array(4, |list| list.string(&uri(path)));
        values.values.array(8, |_| {});
        let header = Header {
            kind: CALL,
            path: Some(format!("/{}", id.replace('.', "/").replace('-', "_"))),
            interface: Some(APPLICATION.into()),
            member: Some("Open".into()),
            destination: Some(id.into()),
            ..Header::default()
        };
        self.send(bus, header, values);
        self.given = Some((self.serial, None));
        true
    }

    /// Whether the app took the last file, once it has said so.
    pub fn has_taken(&self) -> Option<bool> {
        self.given?.1
    }

    /// Files that a program wants to show. It waits for [`Self::has_shown`].
    pub fn shown(&mut self) -> Option<Shown> {
        self.shown.pop_front()
    }

    /// Whether there are some that the caller has not seen.
    pub fn wants_to_show(&self) -> bool {
        !self.shown.is_empty()
    }

    /// Tell the program whether the user sees the files.
    pub fn has_shown(&mut self, bus: &mut Bus, shown: Shown, does: bool) {
        if !does {
            let why = refusal(
                "org.freedesktop.DBus.Error.Failed",
                "these files cannot be shown or opened",
            );
            return self.reply(bus, shown.from, shown.serial, Err(why));
        }
        let Some(handle) = shown.handle else {
            return self.reply(bus, shown.from, shown.serial, Ok(Values::default()));
        };
        let object = Values {
            types: "o".into(),
            ..Values::text(&handle)
        };
        self.reply(bus, shown.from.clone(), shown.serial, Ok(object));
        self.respond(bus, shown.from, handle, Answer::DONE, &[]);
    }

    /// Whether there is one that the caller has not seen.
    pub fn has_question(&self) -> bool {
        !self.new.is_empty()
    }

    /// The next question for the user.
    pub fn question(&mut self) -> Option<Question> {
        self.new.pop_front()
    }

    /// Whether somebody waits for the answer. If not, the dialog can close.
    pub fn is_open(&self, number: u32) -> bool {
        self.open.iter().any(|open| open.number == number)
    }

    pub fn answer(&mut self, bus: &mut Bus, number: u32, answer: Answer) {
        let Some(open) = self.close(|open| open.number == number) else {
            return;
        };
        let (how, files) = match answer {
            Answer::Files(files) => (Answer::DONE, files),
            Answer::Cancelled => (Answer::CANCELLED, &[][..]),
            Answer::Failed => (Answer::OTHER, &[][..]),
        };
        self.respond(bus, open.from, open.handle, how, files);
    }

    fn respond(&mut self, bus: &mut Bus, to: String, handle: String, how: u32, files: &[&[u8]]) {
        let mut values = Values::number(how);
        values.types.push_str("a{sv}");
        values.values.array(8, |list| {
            if !files.is_empty() {
                property(list, "uris", "as");
                list.array(4, |list| files.iter().for_each(|f| list.string(&uri(f))));
            }
        });
        let header = Header {
            kind: SIGNAL,
            flags: NO_REPLY,
            path: Some(handle),
            interface: Some(REQUEST.into()),
            member: Some("Response".into()),
            destination: Some(to),
            ..Header::default()
        };
        self.send(bus, header, values);
    }

    fn close(&mut self, is_it: impl Fn(&Open) -> bool) -> Option<Open> {
        let place = self.open.iter().position(is_it)?;
        let open = self.open.swap_remove(place);
        self.new.retain(|question| question.number != open.number);
        Some(open)
    }

    fn message(&mut self, bus: &mut Bus, header: &Header, body: &[u8]) {
        let from = header.sender.as_deref().unwrap_or_default();
        if header.kind == SIGNAL && from == BUS {
            if header.member.as_deref() == Some("NameOwnerChanged")
                && let Some((_, _, gone)) = header.arguments(body).next()
            {
                while self.close(|open| open.from == gone).is_some() {}
                self.shown.retain(|shown| shown.from != gone);
            }
            return;
        }
        if header.kind != CALL {
            if let Some((serial, taken)) = &mut self.given
                && header.reply_to == Some(*serial)
            {
                *taken = Some(header.kind == RETURN);
            }
            return;
        }
        let serial = (header.flags & NO_REPLY == 0).then_some(header.serial);
        let files = bus.files_of(from, header.serial);
        if let Some(shown) = shows(header, body).or_else(|| self.opens(header, body, &files)) {
            match shown {
                Ok(shown) if self.shown.len() < MAX_QUESTIONS => self.shown.push_back(shown),
                Ok(_) => {
                    let why = limit("too many questions without an answer");
                    self.reply(bus, from.into(), serial, Err(why));
                }
                Err(why) => self.reply(bus, from.into(), serial, Err(why)),
            }
            return;
        }
        let answer = self.call(from, header, body);
        self.reply(bus, from.into(), serial, answer);
    }

    /// `serial`: of the call, if it wants an answer.
    fn reply(
        &mut self,
        bus: &mut Bus,
        to: String,
        serial: Option<u32>,
        answer: Result<Values, Refusal>,
    ) {
        if serial.is_none() {
            return;
        }
        let mut reply = Header {
            kind: RETURN,
            flags: NO_REPLY,
            destination: Some(to),
            reply_to: serial,
            ..Header::default()
        };
        let values = answer.unwrap_or_else(|Refusal(name, text)| {
            reply.kind = ERROR;
            reply.error = Some(name.into());
            Values::text(&text)
        });
        self.send(bus, reply, values);
    }

    fn call(&mut self, from: &str, header: &Header, body: &[u8]) -> Result<Values, Refusal> {
        let member = header.member.as_deref().unwrap_or_default();
        let interface = header.interface.as_deref().unwrap_or_default();
        let place = header.path.as_deref().unwrap_or_default();
        let mut texts = header.arguments(body).map(|(_, _, text)| text);
        match (interface, member) {
            (PEER, "Ping") => return Ok(Values::default()),
            (INTROSPECTABLE, "Introspect") => {
                return Ok(Values::text(match place {
                    PLACE => INTROSPECTION,
                    _ => "<node/>",
                }));
            }
            (REQUEST, "Close") => {
                let is_it = |open: &Open| open.handle == place && open.from == from;
                return match self.close(is_it) {
                    Some(_) => Ok(Values::default()),
                    None => Err(refusal(
                        "org.freedesktop.DBus.Error.UnknownObject",
                        "there is no such request",
                    )),
                };
            }
            (PROPERTIES, "GetAll") if place == PLACE => {
                if let Some(version) = texts.next().and_then(version) {
                    return Ok(Values::properties(|list| {
                        property(list, "version", "u");
                        list.u32(version);
                    }));
                }
            }
            (PROPERTIES, "Get") if place == PLACE => {
                let version = texts.next().and_then(version);
                if let Some(version) = version.filter(|_| texts.next() == Some("version")) {
                    return Ok(variant(version, 1));
                }
            }
            (SETTINGS, "ReadAll") if place == PLACE => {
                if header.signature != "as" {
                    return Err(not_so());
                }
                let is_wanted = wants(Reader::new(body, header.big)).ok_or_else(not_so)?;
                return Ok(self.settings(is_wanted));
            }
            (SETTINGS, "Read" | "ReadOne") if place == PLACE => {
                if header.signature != "ss" {
                    return Err(not_so());
                }
                if (texts.next(), texts.next()) != (Some(APPEARANCE), Some(SCHEME)) {
                    return Err(refusal(
                        "org.freedesktop.portal.Error.NotFound",
                        "there is no such setting",
                    ));
                }
                // As it is documented: the older call has its value in one more variant.
                let depth = if member == "Read" { 2 } else { 1 };
                return Ok(variant(self.scheme as u32, depth));
            }
            (CHOOSER, "OpenFile" | "SaveFile") if place == PLACE => {
                if header.signature != "ssa{sv}" {
                    return Err(not_so());
                }
                let handle = self.ask(from, member == "SaveFile", Reader::new(body, header.big))?;
                return Ok(Values {
                    types: "o".into(),
                    ..Values::text(&handle)
                });
            }
            _ => {}
        }
        // Toolkits look for the portals that they know, and do without those that are not there.
        Err(refusal(
            "org.freedesktop.DBus.Error.UnknownMethod",
            format!("Toren's portal has no {interface}.{member}"),
        ))
    }

    /// All settings, or none.
    fn settings(&self, is_wanted: bool) -> Values {
        let mut values = Values {
            types: "a{sa{sv}}".into(),
            ..Values::default()
        };
        values.values.array(8, |list| {
            if is_wanted {
                list.align(8);
                list.string(APPEARANCE);
                list.array(8, |list| {
                    property(list, SCHEME, "u");
                    list.u32(self.scheme as u32);
                });
            }
        });
        values
    }

    /// The number of a new request, and where its answer is told.
    fn handle(&mut self, from: &str, token: Option<&str>) -> Option<(u32, String)> {
        self.count = self.count.checked_add(1)?;
        let number = self.count;
        let caller = from.trim_start_matches(':').replace('.', "_");
        let handle = |token: &str| format!("{PLACE}/request/{caller}/{token}");
        let is_token = |token: &&str| {
            let fits = |c: u8| c.is_ascii_alphanumeric() || c == b'_';
            !token.is_empty() && token.len() <= MAX_TOKEN && token.bytes().all(fits)
        };
        let wanted = token.filter(is_token).map(handle);
        let is_free = |handle: &String| self.open.iter().all(|open| open.handle != *handle);
        let handle = wanted
            .filter(is_free)
            .unwrap_or_else(|| handle(&format!("toren{number}")));
        Some((number, handle))
    }

    /// As [`shows`], for the portal's way to ask: an open file, or folder.
    fn opens(
        &mut self,
        header: &Header,
        body: &[u8],
        files: &[Vec<u8>],
    ) -> Option<Result<Shown, Refusal>> {
        let is_it =
            header.interface.as_deref() == Some(OPENER) && header.path.as_deref() == Some(PLACE);
        let opens = match header.member.as_deref().filter(|_| is_it)? {
            "OpenFile" => true,
            "OpenDirectory" => false,
            _ => return None,
        };
        let mut read = || {
            (header.signature == "sha{sv}").then_some(())?;
            let mut reader = Reader::new(body, header.big);
            // Where the program's window is, as in `Options::read`.
            reader.string()?;
            let file = files.get(reader.u32()? as usize)?;
            let options = Options::list(&mut reader)?;
            let from = header.sender.clone()?;
            let (_, handle) = self.handle(&from, options.token)?;
            Some(Shown {
                paths: [file.clone()].into(),
                opens,
                serial: (header.flags & NO_REPLY == 0).then_some(header.serial),
                handle: Some(handle),
                from,
            })
        };
        Some(read().ok_or_else(not_so))
    }

    /// Note a question, and say where its answer is told.
    fn ask(&mut self, from: &str, saves: bool, reader: Reader) -> Result<String, Refusal> {
        let options = Options::read(reader).ok_or_else(not_so)?;
        if self.open.len() >= MAX_QUESTIONS {
            return Err(limit("too many questions without an answer"));
        }
        let (number, handle) = self.handle(from, options.token).ok_or_else(not_so)?;
        self.open.push(Open {
            number,
            from: from.into(),
            handle: handle.clone(),
        });
        self.new.push_back(Question {
            number,
            wanted: match (saves, options.folder) {
                (true, _) => Wanted::Save,
                (_, true) => Wanted::Folder,
                _ => Wanted::File {
                    multiple: options.multiple,
                },
            },
            name: options.name.map(file_name).unwrap_or_default().into(),
            endings: options.filter.endings,
            label: options.filter.label.into(),
        });
        Ok(handle)
    }
}

/// What a call wants to show. `None`: it is another call.
fn shows(header: &Header, body: &[u8]) -> Option<Result<Shown, Refusal>> {
    let at = (header.path.as_deref()?, header.interface.as_deref()?);
    let opens = match (at, header.member.as_deref()?) {
        ((MANAGER_PLACE, MANAGER), "ShowItems" | "ShowFolders") => false,
        ((HANDLER_PLACE, APPLICATION), "Open") => true,
        _ => return None,
    };
    let read = || {
        // What comes after the files is for the window's focus, which Toren decides.
        let is_so = match opens {
            true => header.signature == "asa{sv}",
            false => header.signature == "as" || header.signature == "ass",
        };
        is_so.then_some(())?;
        let mut list = Reader::new(body, header.big).array(4)?;
        let mut paths = Vec::new();
        while !list.is_empty() {
            paths.push(path(list.string()?)?);
        }
        Some(Shown {
            paths,
            opens,
            from: header.sender.clone()?,
            serial: (header.flags & NO_REPLY == 0).then_some(header.serial),
            handle: None,
        })
    };
    Some(read().ok_or_else(not_so))
}

/// The path in the address of a file on this computer.
fn path(uri: &str) -> Option<Vec<u8>> {
    let rest = uri.strip_prefix("file://")?;
    // Before it can be the computer's name.
    let mut rest = rest.get(rest.find('/')?..)?.bytes();
    let mut path = Vec::new();
    while let Some(byte) = rest.next() {
        let byte = match byte {
            b'%' => {
                let mut half = || char::from(rest.next()?).to_digit(16);
                let (high, low) = (half()?, half()?);
                u8::try_from(high << 4 | low).ok()?
            }
            _ => byte,
        };
        path.push(byte);
    }
    (!path.contains(&0)).then_some(path)
}

/// A number in so many variants.
fn variant(number: u32, depth: usize) -> Values {
    let mut values = Values {
        types: "v".into(),
        ..Values::default()
    };
    (1..depth).for_each(|_| values.values.signature("v"));
    values.values.signature("u");
    values.values.u32(number);
    values
}

/// Of this interface.
fn version(interface: &str) -> Option<u32> {
    match interface {
        CHOOSER => Some(VERSION),
        SETTINGS => Some(SETTINGS_VERSION),
        OPENER => Some(OPENER_VERSION),
        _ => None,
    }
}

/// Whether [`APPEARANCE`] is one of the groups that a program lists. It means all with an empty list, or an empty name in
/// it, and all that begin so with a star at the end. `None` if it is not written as it should be.
fn wants(mut reader: Reader) -> Option<bool> {
    let mut list = reader.array(4)?;
    let mut is_wanted = list.is_empty();
    while !list.is_empty() {
        let name = list.string()?;
        is_wanted |= match name.strip_suffix('*') {
            Some(start) => APPEARANCE.starts_with(start),
            None => name.is_empty() || name == APPEARANCE,
        };
    }
    Some(is_wanted)
}

fn not_so() -> Refusal {
    refusal(
        "org.freedesktop.DBus.Error.InvalidArgs",
        "it is not asked like this",
    )
}

/// The last part of what a program calls a file, if a file can be called so.
fn file_name(name: &str) -> &str {
    let name = name.rsplit('/').next().unwrap_or_default();
    match name {
        "." | ".." => "",
        _ if name.len() > MAX_NAME || name.contains(char::is_control) => "",
        _ => name,
    }
}

/// A path as the address that programs expect.
fn uri(path: &[u8]) -> String {
    let mut uri = String::from("file://");
    for byte in path {
        match byte {
            b'/' | b'-' | b'.' | b'_' | b'~' => uri.push(char::from(*byte)),
            _ if byte.is_ascii_alphanumeric() => uri.push(char::from(*byte)),
            _ => uri.push_str(&format!("%{byte:02X}")),
        }
    }
    uri
}

/// What a program says about its question. What is not here has no meaning in Toren's dialog.
#[derive(Default)]
struct Options<'a> {
    token: Option<&'a str>,
    multiple: bool,
    folder: bool,
    name: Option<&'a str>,
    filter: Filter<'a>,
}

#[derive(Default)]
struct Filter<'a> {
    label: &'a str,
    endings: Vec<String>,
}

impl<'a> Options<'a> {
    /// `None` if it is not written as it should be.
    fn read(mut reader: Reader<'a>) -> Option<Options<'a>> {
        // Where the program's window is, which the caller knows, and a title that Toren's dialog does not show.
        reader.string()?;
        reader.string()?;
        Options::list(&mut reader)
    }

    fn list(reader: &mut Reader<'a>) -> Option<Options<'a>> {
        let mut options = Options::default();
        let (mut first, mut current) = (None, None);
        let mut list = reader.array(8)?;
        while !list.is_empty() {
            list.align(8)?;
            let name = list.string()?;
            let kind = list.signature()?;
            match (name, kind) {
                ("handle_token", "s") => options.token = Some(list.string()?),
                ("multiple", "b") => options.multiple = list.u32()? != 0,
                ("directory", "b") => options.folder = list.u32()? != 0,
                ("current_name", "s") => options.name = Some(list.string()?),
                ("filters", "a(sa(us))") => {
                    let mut filters = list.array(8)?;
                    if !filters.is_empty() {
                        first = Some(Filter::read(&mut filters)?);
                    }
                }
                ("current_filter", "(sa(us))") => current = Some(Filter::read(&mut list)?),
                _ => {
                    let mut types = kind.as_bytes();
                    list.skip(&mut types)?;
                    types.is_empty().then_some(())?;
                }
            }
        }
        options.filter = current.or(first).unwrap_or_default();
        Some(options)
    }
}

impl<'a> Filter<'a> {
    fn read(reader: &mut Reader<'a>) -> Option<Filter<'a>> {
        const PATTERN: u32 = 0;
        reader.align(8)?;
        let label = reader.string()?;
        let mut patterns = reader.array(8)?;
        let mut endings = Vec::new();
        // The dialog knows files by their endings only. One that shows too few files is worse than one that shows all.
        let mut is_known = true;
        while !patterns.is_empty() {
            patterns.align(8)?;
            let kind = patterns.u32()?;
            let pattern = patterns.string()?;
            match ending(pattern) {
                Some(ending) if kind == PATTERN => {
                    if !endings.contains(&ending) {
                        endings.push(ending);
                    }
                }
                _ => is_known = false,
            }
        }
        match is_known {
            true => Some(Filter { label, endings }),
            false => Some(Filter::default()),
        }
    }
}

/// `png` for `*.png`, and for `*.[pP][nN][gG]`, which is how a program says that the case does not matter.
fn ending(pattern: &str) -> Option<String> {
    let mut rest = pattern.strip_prefix("*.")?;
    let mut ending = String::new();
    while !rest.is_empty() {
        let (letter, after) = match rest.strip_prefix('[') {
            Some(inside) => {
                let (both, after) = inside.split_once(']')?;
                let mut both = both.chars();
                let (one, other) = (both.next()?, both.next()?);
                (both.next().is_none() && one.eq_ignore_ascii_case(&other)).then_some(())?;
                (one, after)
            }
            None => {
                let mut letters = rest.chars();
                (letters.next()?, letters.as_str())
            }
        };
        letter.is_ascii_alphanumeric().then_some(())?;
        ending.push(letter.to_ascii_lowercase());
        rest = after;
    }
    (!ending.is_empty()).then_some(ending)
}

const INTROSPECTION: &str = r#"<!DOCTYPE node PUBLIC "-//freedesktop//DTD D-BUS Object Introspection 1.0//EN" "http://www.freedesktop.org/standards/dbus/1.0/introspect.dtd">
<node>
  <interface name="org.freedesktop.portal.FileChooser">
    <method name="OpenFile"><arg direction="in" type="s"/><arg direction="in" type="s"/><arg direction="in" type="a{sv}"/><arg direction="out" type="o"/></method>
    <method name="SaveFile"><arg direction="in" type="s"/><arg direction="in" type="s"/><arg direction="in" type="a{sv}"/><arg direction="out" type="o"/></method>
    <property name="version" type="u" access="read"/>
  </interface>
  <interface name="org.freedesktop.portal.OpenURI">
    <method name="OpenFile"><arg direction="in" type="s"/><arg direction="in" type="h"/><arg direction="in" type="a{sv}"/><arg direction="out" type="o"/></method>
    <method name="OpenDirectory"><arg direction="in" type="s"/><arg direction="in" type="h"/><arg direction="in" type="a{sv}"/><arg direction="out" type="o"/></method>
    <property name="version" type="u" access="read"/>
  </interface>
  <interface name="org.freedesktop.portal.Settings">
    <method name="ReadAll"><arg direction="in" type="as"/><arg direction="out" type="a{sa{sv}}"/></method>
    <method name="Read"><arg direction="in" type="s"/><arg direction="in" type="s"/><arg direction="out" type="v"/></method>
    <method name="ReadOne"><arg direction="in" type="s"/><arg direction="in" type="s"/><arg direction="out" type="v"/></method>
    <property name="version" type="u" access="read"/>
  </interface>
</node>
"#;

#[cfg(test)]
#[path = "portal_tests.rs"]
mod tests;
