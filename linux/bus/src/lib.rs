// SPDX-License-Identifier: MIT OR Apache-2.0

//! The session bus (D-Bus) of an installed Linux app (ADR-0065, step 5): the programs of one app find each other on it by
//! name, call each other and hear each other's signals.
//!
//! It takes and gives bytes. Where the connections come from is up to the caller, so the same code runs on Toren and, for the
//! tests, with real programs on an ordinary Linux machine.
//!
//! Every app has a bus of its own, with its own programs and nobody else. So there are no rules for who may do what, and no
//! service is started by asking for it. Open files reach nobody: a message with one is refused, except to the [`portal`], which
//! hears where the file is ([`Bus::pass`]).
//!
//! What a program sends is untrusted. One that breaks the protocol loses its connection. The body of a message is passed on as
//! it came: the receiver has to check it, as with every bus that comes from another program.
//!
//! Written from the [D-Bus specification](https://dbus.freedesktop.org/doc/dbus-specification.html).

#![cfg_attr(not(test), no_std)]
#![forbid(unsafe_code)]
#![deny(clippy::arithmetic_side_effects, clippy::indexing_slicing)]

extern crate alloc;

pub mod ask;
pub mod portal;
mod rules;
#[cfg(test)]
mod tests;
mod wire;

use alloc::collections::VecDeque;
use alloc::format;
use alloc::string::String;
use alloc::vec::Vec;
use rules::Rule;
use wire::{CALL, ERROR, Header, MAX_MESSAGE, NO_REPLY, RETURN, SIGNAL, START, Writer};

const BUS: &str = "org.freedesktop.DBus";
const PATH: &str = "/org/freedesktop/DBus";
const PEER: &str = "org.freedesktop.DBus.Peer";
const PROPERTIES: &str = "org.freedesktop.DBus.Properties";
const INTROSPECTABLE: &str = "org.freedesktop.DBus.Introspectable";

/// Lines before the messages are far shorter.
const MAX_LINE: usize = 4096;
/// What waits for a program that does not read. Then it loses its connection.
const MAX_WAITING: usize = 2 * MAX_MESSAGE;
const MAX_RULES: usize = 2048;
const MAX_NAMES: usize = 256;
/// Files that came before the messages that they belong to.
const MAX_FILES: usize = 256;
/// Calls of one program without an answer yet.
const MAX_CALLS: usize = 4096;

const ALLOW_REPLACEMENT: u32 = 1;
const REPLACE_EXISTING: u32 = 2;
const DO_NOT_QUEUE: u32 = 4;

/// A connection, until [`Bus::disconnect`]. No later one gets the same number.
pub type Program = u32;

enum State {
    /// Before the first byte, which is 0.
    New,
    Lines {
        /// It said who it is.
        is_known: bool,
    },
    Messages {
        /// It has its name, after `Hello`.
        has_name: bool,
    },
    /// It broke the protocol.
    Ended,
}

struct Client {
    program: Program,
    /// The number of its process.
    process: u32,
    state: State,
    input: Vec<u8>,
    output: Vec<u8>,
    rules: Vec<Rule>,
    /// Where the files are that came with the input, each before the first byte of its message.
    files: VecDeque<Vec<u8>>,
}

/// Where the files of a message to the [`portal`] are.
struct Files {
    from: Program,
    serial: u32,
    paths: Vec<Vec<u8>>,
}

struct Name {
    name: String,
    /// The first has it, and the others wait for it. With what each asked for.
    owners: VecDeque<(Program, u32)>,
}

/// A call that is not answered yet.
struct Call {
    from: Program,
    serial: u32,
    to: Program,
}

pub struct Bus {
    /// Names this bus: 32 hexadecimal digits.
    id: String,
    user: u32,
    clients: Vec<Client>,
    names: Vec<Name>,
    calls: Vec<Call>,
    files: Vec<Files>,
    /// How many programs there have been.
    count: u32,
    /// The number of the bus's own last message.
    serial: u32,
}

/// An error for the caller: its name, and what a person can read.
struct Refusal(&'static str, String);

fn refusal(name: &'static str, text: impl Into<String>) -> Refusal {
    Refusal(name, text.into())
}

/// The values of an answer and their types.
#[derive(Default)]
struct Values {
    types: String,
    values: Writer,
}

impl Values {
    fn text(text: &str) -> Values {
        let mut values = Values::default();
        values.add_text(text);
        values
    }

    fn add_text(&mut self, text: &str) {
        self.types.push('s');
        self.values.string(text);
    }

    fn number(number: u32) -> Values {
        let mut values = Values {
            types: "u".into(),
            ..Values::default()
        };
        values.values.u32(number);
        values
    }

    fn yes(yes: bool) -> Values {
        Values {
            types: "b".into(),
            ..Values::number(yes.into())
        }
    }

    fn list<'a>(texts: impl Iterator<Item = &'a str>) -> Values {
        let mut values = Values {
            types: "as".into(),
            ..Values::default()
        };
        values
            .values
            .array(4, |list| texts.for_each(|t| list.string(t)));
        values
    }

    /// Names with values of any type, which `write` writes with [`property`].
    fn properties(write: impl FnOnce(&mut Writer)) -> Values {
        let mut values = Values {
            types: "a{sv}".into(),
            ..Values::default()
        };
        values.values.array(8, write);
        values
    }
}

/// One name in [`Values::properties`], before its value.
fn property(list: &mut Writer, name: &str, kind: &str) {
    list.align(8);
    list.string(name);
    list.signature(kind);
}

/// A program's own name, which begins with a colon.
fn unique(program: Program) -> String {
    format!(":1.{program}")
}

/// Whether a program can ask for this name.
fn is_name(name: &str) -> bool {
    let is_element = |element: &str| {
        let fits = |c: u8| c.is_ascii_alphanumeric() || c == b'_' || c == b'-';
        !element.is_empty()
            && element.bytes().all(fits)
            && !element.starts_with(|c: char| c.is_ascii_digit())
    };
    name.len() <= 255 && name.contains('.') && name.split('.').all(is_element)
}

impl Bus {
    /// `random` makes it different from every other bus. `user` is whose programs they are.
    pub fn new(random: [u8; 16], user: u32) -> Bus {
        Bus {
            id: random.iter().map(|byte| format!("{byte:02x}")).collect(),
            user,
            clients: Vec::new(),
            names: Vec::new(),
            calls: Vec::new(),
            files: Vec::new(),
            count: 0,
            serial: 0,
        }
    }

    pub fn connect(&mut self, process: u32) -> Program {
        self.count = self.count.saturating_add(1);
        self.clients.push(Client {
            program: self.count,
            process,
            state: State::New,
            input: Vec::new(),
            output: Vec::new(),
            rules: Vec::new(),
            files: VecDeque::new(),
        });
        self.count
    }

    /// An open file came from `program`, with what [`Self::receive`] gets next. `path`: where it is, for the [`portal`]. Empty if
    /// that does not matter.
    pub fn pass(&mut self, program: Program, path: &[u8]) {
        if let Some(client) = self.client(program) {
            if client.files.len() >= MAX_FILES {
                client.state = State::Ended;
                return;
            }
            client.files.push_back(path.into());
        }
    }

    /// Where the files of this message to the portal are.
    fn files_of(&mut self, from: &str, serial: u32) -> Vec<Vec<u8>> {
        let is_it = |files: &Files| unique(files.from) == from && files.serial == serial;
        let place = self.files.iter().position(is_it);
        place.map_or_else(Vec::new, |place| self.files.swap_remove(place).paths)
    }

    /// What `program` sent. There can be output for every program after it.
    pub fn receive(&mut self, program: Program, data: &[u8]) {
        if let Some(client) = self.client(program) {
            client.input.extend_from_slice(data);
        }
        while let Some(piece) = self.client(program).and_then(Client::next) {
            match piece {
                Piece::Line(line) => {
                    let (id, user) = (self.id.clone(), self.user);
                    if let Some(client) = self.client(program) {
                        client.line(&line, &id, user);
                    }
                }
                Piece::Message(message) => {
                    if self.message(program, &message).is_none() {
                        self.end(program);
                    }
                }
            }
        }
    }

    /// What `program` has to get. [`Bus::sent`] says how much of it went.
    pub fn output(&self, program: Program) -> &[u8] {
        let client = self.clients.iter().find(|c| c.program == program);
        client.map_or(&[], |client| &client.output)
    }

    pub fn sent(&mut self, program: Program, len: usize) {
        if let Some(client) = self.client(program) {
            client.output.drain(..len.min(client.output.len()));
        }
    }

    /// The connection has to end. What is left of the output still goes, if the program reads it.
    pub fn has_ended(&self, program: Program) -> bool {
        let client = self.clients.iter().find(|c| c.program == program);
        client.is_none_or(|client| matches!(client.state, State::Ended))
    }

    /// Its names go to those who wait for them, and those who wait for its answers are told.
    pub fn disconnect(&mut self, program: Program) {
        let has_name = self.has_name(program);
        self.clients.retain(|client| client.program != program);
        let calls = core::mem::take(&mut self.calls);
        for call in calls {
            if call.from == program {
                continue;
            }
            if call.to == program {
                let text = "the program ended before it answered";
                let why = refusal("org.freedesktop.DBus.Error.NoReply", text);
                self.refuse(call.from, call.serial, why);
            } else {
                self.calls.push(call);
            }
        }
        let has = |name: &Name| name.owners.iter().any(|(owner, _)| *owner == program);
        let names = self.names.iter().filter(|name| has(name));
        for name in names.map(|name| name.name.clone()).collect::<Vec<_>>() {
            self.leave(program, &name);
        }
        if has_name {
            let own = unique(program);
            self.owner_changed(&own, &own, "");
        }
    }

    fn client(&mut self, program: Program) -> Option<&mut Client> {
        self.clients.iter_mut().find(|c| c.program == program)
    }

    /// Its connection is broken. [`Bus::disconnect`] has to follow.
    pub fn end(&mut self, program: Program) {
        if let Some(client) = self.client(program) {
            client.state = State::Ended;
        }
    }

    fn has_name(&self, program: Program) -> bool {
        let is_it = |c: &&Client| c.program == program;
        let client = self.clients.iter().find(is_it);
        client.is_some_and(|c| matches!(c.state, State::Messages { has_name: true }))
    }

    /// Who has a name of either kind.
    fn owner(&self, name: &str) -> Option<Program> {
        if name.starts_with(':') {
            let named = self.clients.iter().map(|c| c.program);
            return named
                .filter(|p| self.has_name(*p))
                .find(|p| unique(*p) == name);
        }
        let known = self.names.iter().find(|known| known.name == name)?;
        known.owners.front().map(|(owner, _)| *owner)
    }

    fn deliver(&mut self, program: Program, message: &[u8]) {
        let Some(client) = self.client(program) else {
            return;
        };
        if client.output.len().saturating_add(message.len()) > MAX_WAITING {
            client.state = State::Ended;
            client.output.clear();
        }
        if matches!(client.state, State::Messages { .. }) {
            client.output.extend_from_slice(message);
        }
    }

    /// `None` if it is no message that a program may send.
    fn message(&mut self, from: Program, message: &[u8]) -> Option<()> {
        let (mut header, body) = wire::read(message)?;
        let files = &mut self.client(from)?.files;
        let count = files.len().min(header.files as usize);
        let paths: Vec<_> = files.drain(..count).collect();
        let to = header.destination.clone();
        let is_for_bus = match &to {
            Some(name) => name == BUS,
            None => header.kind == CALL,
        };
        if !self.has_name(from) {
            let is_hello = is_for_bus && header.member.as_deref() == Some("Hello");
            (header.kind == CALL && is_hello).then_some(())?;
        }
        header.sender = Some(unique(from));
        if is_for_bus {
            if header.kind == CALL {
                self.call(from, &header, body);
            }
            return Some(());
        }
        let Some(name) = to else {
            if header.kind == SIGNAL {
                self.broadcast(Some(from), &header, body);
            }
            return Some(());
        };
        let wants_reply = header.kind == CALL && header.flags & NO_REPLY == 0;
        let Some(to) = self.owner(&name) else {
            // `dbus-daemon` says this whatever the message was, and also when no reply is expected.
            let text = format!("nobody here is called {name}");
            let why = refusal("org.freedesktop.DBus.Error.ServiceUnknown", text);
            self.refuse(from, header.serial, why);
            return Some(());
        };
        if header.files != 0 && self.owner(portal::NAME) != Some(to) {
            let why = refusal(
                "org.freedesktop.DBus.Error.NotSupported",
                "this bus passes no files on",
            );
            self.refuse(from, header.serial, why);
            return Some(());
        }
        match header.kind {
            CALL if wants_reply => {
                if self.calls.iter().filter(|c| c.from == from).count() >= MAX_CALLS {
                    let why = limit("too many calls without an answer");
                    self.refuse(from, header.serial, why);
                    return Some(());
                }
                self.calls.push(Call {
                    from,
                    serial: header.serial,
                    to,
                });
            }
            RETURN | ERROR => {
                // Only to those who asked.
                let is_it = |call: &Call| {
                    call.from == to && call.to == from && Some(call.serial) == header.reply_to
                };
                let Some(place) = self.calls.iter().position(is_it) else {
                    return Some(());
                };
                self.calls.swap_remove(place);
            }
            _ => {}
        }
        if !paths.is_empty() {
            self.files.push(Files {
                from,
                serial: header.serial,
                paths,
            });
        }
        self.deliver(to, &header.write(body));
        Some(())
    }

    /// To everybody who wants it. `None`: from the bus itself.
    fn broadcast(&mut self, from: Option<Program>, header: &Header, body: &[u8]) {
        let sent_by = |wanted: &str| match from {
            None => wanted == BUS,
            Some(from) => self.owner(wanted) == Some(from),
        };
        let wants = |client: &&Client| {
            client
                .rules
                .iter()
                .any(|rule| rule.sender.as_deref().is_none_or(sent_by) && rule.fits(header, body))
        };
        let hearers: Vec<Program> = self
            .clients
            .iter()
            .filter(wants)
            .map(|c| c.program)
            .collect();
        if hearers.is_empty() {
            return;
        }
        let message = header.write(body);
        for hearer in hearers {
            self.deliver(hearer, &message);
        }
    }

    fn own_header(&mut self, kind: u8, to: Option<Program>, types: String) -> Header {
        self.serial = self.serial.checked_add(1).unwrap_or(1);
        Header {
            kind,
            flags: NO_REPLY,
            serial: self.serial,
            destination: to.map(unique),
            sender: Some(BUS.into()),
            signature: types,
            ..Header::default()
        }
    }

    fn refuse(&mut self, program: Program, serial: u32, why: Refusal) {
        let Refusal(name, text) = why;
        let values = Values::text(&text);
        let mut header = self.own_header(ERROR, Some(program), values.types);
        header.error = Some(name.into());
        header.reply_to = Some(serial);
        self.deliver(program, &header.write(&values.values.data));
    }

    fn signal(&mut self, to: Option<Program>, member: &str, texts: &[&str]) {
        let mut values = Values::default();
        texts.iter().for_each(|text| values.add_text(text));
        let mut header = self.own_header(SIGNAL, to, values.types);
        header.path = Some(PATH.into());
        header.interface = Some(BUS.into());
        header.member = Some(member.into());
        let body = &values.values.data;
        match to {
            Some(program) => self.deliver(program, &header.write(body)),
            None => self.broadcast(None, &header, body),
        }
    }

    fn owner_changed(&mut self, name: &str, old: &str, new: &str) {
        self.signal(None, "NameOwnerChanged", &[name, old, new]);
    }

    /// `name` went from one program to the other.
    fn passed_on(&mut self, name: &str, from: Option<Program>, to: Option<Program>) {
        if let Some(from) = from {
            self.signal(Some(from), "NameLost", &[name]);
        }
        let [old, new] = [from, to].map(|program| program.map(unique).unwrap_or_default());
        self.owner_changed(name, &old, &new);
        if let Some(to) = to {
            self.signal(Some(to), "NameAcquired", &[name]);
        }
    }

    /// Answer a call to the bus itself.
    fn call(&mut self, from: Program, header: &Header, body: &[u8]) {
        let is_new = !self.has_name(from);
        // The signals that a change makes come before the answer, except for the first ones.
        let answer = self.answer(from, header, body);
        if header.flags & NO_REPLY == 0 {
            match answer {
                Ok(values) => {
                    let mut answer = self.own_header(RETURN, Some(from), values.types);
                    answer.reply_to = Some(header.serial);
                    self.deliver(from, &answer.write(&values.values.data));
                }
                Err(why) => self.refuse(from, header.serial, why),
            }
        }
        if is_new && self.has_name(from) {
            let own = unique(from);
            self.passed_on(&own, None, Some(from));
        }
    }

    fn answer(&mut self, from: Program, header: &Header, body: &[u8]) -> Result<Values, Refusal> {
        let member = header.member.as_deref().unwrap_or_default();
        let interface = header.interface.as_deref();
        let is_in = |name| interface.is_none_or(|interface| interface == name);
        let mut texts = header.arguments(body).map(|(_, _, text)| text);
        let mut text = || {
            let text = texts.next();
            text.ok_or_else(|| {
                refusal(
                    "org.freedesktop.DBus.Error.InvalidArgs",
                    "a text is missing",
                )
            })
        };
        let types = header.signature.as_str();
        match member {
            "Ping" if is_in(PEER) => return Ok(Values::default()),
            "GetMachineId" if is_in(PEER) => return Ok(Values::text(&self.id)),
            "Introspect" if is_in(INTROSPECTABLE) => return Ok(Values::text(INTROSPECTION)),
            "Get" if is_in(PROPERTIES) => {
                return match (text()?, text()?) {
                    (_, "Features" | "Interfaces") => {
                        let mut values = Values {
                            types: "v".into(),
                            ..Values::default()
                        };
                        values.values.signature("as");
                        values.values.u32(0);
                        Ok(values)
                    }
                    _ => Err(refusal(
                        "org.freedesktop.DBus.Error.UnknownProperty",
                        "no such property",
                    )),
                };
            }
            "GetAll" if is_in(PROPERTIES) => {
                return Ok(Values::properties(|list| {
                    for name in ["Features", "Interfaces"] {
                        property(list, name, "as");
                        list.u32(0);
                    }
                }));
            }
            _ if !is_in(BUS) => {}
            "Hello" => {
                if self.has_name(from) {
                    let why = "it has said so before";
                    return Err(refusal("org.freedesktop.DBus.Error.Failed", why));
                }
                if let Some(client) = self.client(from) {
                    client.state = State::Messages { has_name: true };
                }
                return Ok(Values::text(&unique(from)));
            }
            "RequestName" if types == "su" => {
                let name = text()?;
                let mut reader = wire::Reader::new(body, header.big);
                let _ = reader.string();
                let flags = reader.u32().unwrap_or(0);
                return self.request(from, name, flags).map(Values::number);
            }
            "ReleaseName" => {
                let name = text()?;
                check_name(name)?;
                return Ok(Values::number(self.leave(from, name)));
            }
            "StartServiceByName" => {
                let name = text()?;
                return match name == BUS || self.owner(name).is_some() {
                    // It runs already.
                    true => Ok(Values::number(2)),
                    false => Err(refusal(
                        "org.freedesktop.DBus.Error.ServiceUnknown",
                        format!("nobody here is called {name}, and nothing can be started for it"),
                    )),
                };
            }
            "NameHasOwner" => {
                let name = text()?;
                return Ok(Values::yes(name == BUS || self.owner(name).is_some()));
            }
            "GetNameOwner" => {
                let name = text()?;
                if name == BUS {
                    return Ok(Values::text(BUS));
                }
                return Ok(Values::text(&unique(self.known(name)?)));
            }
            "ListQueuedOwners" => {
                let name = text()?;
                let owner = self.known(name)?;
                let known = self.names.iter().find(|known| known.name == name);
                let owners: Vec<String> = match known {
                    Some(known) => known.owners.iter().map(|(p, _)| unique(*p)).collect(),
                    None => Vec::from([unique(owner)]),
                };
                return Ok(Values::list(owners.iter().map(String::as_str)));
            }
            "ListNames" => {
                let programs = self.clients.iter().map(|c| c.program);
                let programs = programs.filter(|p| self.has_name(*p)).map(unique);
                let names = self.names.iter().map(|known| known.name.clone());
                let all: Vec<String> = programs.chain(names).collect();
                let all = core::iter::once(BUS).chain(all.iter().map(String::as_str));
                return Ok(Values::list(all));
            }
            "ListActivatableNames" => return Ok(Values::list(core::iter::once(BUS))),
            "GetId" => return Ok(Values::text(&self.id)),
            "AddMatch" | "RemoveMatch" => {
                let text = text()?;
                let rule = Rule::read(text).ok_or_else(|| {
                    refusal(
                        "org.freedesktop.DBus.Error.MatchRuleInvalid",
                        format!("not a rule: {text}"),
                    )
                })?;
                let Some(client) = self.client(from) else {
                    return Ok(Values::default());
                };
                if member == "AddMatch" {
                    if client.rules.len() >= MAX_RULES {
                        return Err(limit("too many rules"));
                    }
                    client.rules.push(rule);
                } else {
                    let place = client.rules.iter().rposition(|known| *known == rule);
                    let place = place.ok_or_else(|| {
                        refusal(
                            "org.freedesktop.DBus.Error.MatchRuleNotFound",
                            "there is no such rule",
                        )
                    })?;
                    client.rules.remove(place);
                }
                return Ok(Values::default());
            }
            "GetConnectionUnixUser" => {
                self.process(text()?)?;
                return Ok(Values::number(self.user));
            }
            "GetConnectionUnixProcessID" => {
                return Ok(Values::number(self.process(text()?)?));
            }
            "GetConnectionCredentials" => {
                let numbers = [
                    ("UnixUserID", self.user),
                    ("ProcessID", self.process(text()?)?),
                ];
                return Ok(Values::properties(|list| {
                    for (name, number) in numbers {
                        property(list, name, "u");
                        list.u32(number);
                    }
                }));
            }
            // Nothing is ever started here that would see it.
            "UpdateActivationEnvironment" => return Ok(Values::default()),
            _ => {}
        }
        Err(refusal(
            "org.freedesktop.DBus.Error.UnknownMethod",
            format!("the bus has no {member}"),
        ))
    }

    fn known(&self, name: &str) -> Result<Program, Refusal> {
        self.owner(name).ok_or_else(|| {
            refusal(
                "org.freedesktop.DBus.Error.NameHasNoOwner",
                format!("nobody here is called {name}"),
            )
        })
    }

    /// Of the program with this name. The bus itself says that it is the first.
    fn process(&self, name: &str) -> Result<u32, Refusal> {
        if name == BUS {
            return Ok(1);
        }
        let program = self.known(name)?;
        let client = self.clients.iter().find(|c| c.program == program);
        Ok(client.map_or(1, |client| client.process))
    }

    /// `RequestName`.
    fn request(&mut self, from: Program, name: &str, flags: u32) -> Result<u32, Refusal> {
        const HAS_IT: u32 = 1;
        const WAITS: u32 = 2;
        const TAKEN: u32 = 3;
        const HAD_IT: u32 = 4;
        check_name(name)?;
        let Some(known) = self.names.iter_mut().find(|known| known.name == name) else {
            let has = |known: &&Name| known.owners.iter().any(|(owner, _)| *owner == from);
            if self.names.iter().filter(has).count() >= MAX_NAMES {
                return Err(limit("too many names"));
            }
            self.names.push(Name {
                name: name.into(),
                owners: [(from, flags)].into(),
            });
            self.passed_on(name, None, Some(from));
            return Ok(HAS_IT);
        };
        let Some((owner, allowed)) = known.owners.front().copied() else {
            return Err(limit("the name is being given back"));
        };
        if owner == from {
            known.owners.pop_front();
            known.owners.push_front((from, flags));
            return Ok(HAD_IT);
        }
        // Where it waited before does not count any more.
        let place = known.owners.iter().position(|(owner, _)| *owner == from);
        if flags & REPLACE_EXISTING != 0 && allowed & ALLOW_REPLACEMENT != 0 {
            known.owners.retain(|(owner, _)| *owner != from);
            if allowed & DO_NOT_QUEUE != 0 {
                known.owners.pop_front();
            }
            known.owners.push_front((from, flags));
            self.passed_on(name, Some(owner), Some(from));
            return Ok(HAS_IT);
        }
        if flags & DO_NOT_QUEUE != 0 {
            known.owners.retain(|(owner, _)| *owner != from);
            return Ok(TAKEN);
        }
        // Who asks to replace waits in front of the others.
        let place = match place {
            Some(place) if flags & REPLACE_EXISTING == 0 => place,
            None if flags & REPLACE_EXISTING == 0 => known.owners.len(),
            _ => 1,
        };
        known.owners.retain(|(owner, _)| *owner != from);
        known.owners.insert(place, (from, flags));
        Ok(WAITS)
    }

    /// `ReleaseName`, also for a program that is gone.
    fn leave(&mut self, program: Program, name: &str) -> u32 {
        const RELEASED: u32 = 1;
        const UNKNOWN: u32 = 2;
        const NOT_OWNER: u32 = 3;
        let Some(known) = self.names.iter_mut().find(|known| known.name == name) else {
            return UNKNOWN;
        };
        let Some(place) = known.owners.iter().position(|(owner, _)| *owner == program) else {
            return NOT_OWNER;
        };
        known.owners.remove(place);
        let next = known.owners.front().map(|(owner, _)| *owner);
        if next.is_none() {
            self.names.retain(|known| known.name != name);
        }
        if place == 0 {
            self.passed_on(name, Some(program), next);
        }
        RELEASED
    }
}

fn limit(text: &str) -> Refusal {
    refusal("org.freedesktop.DBus.Error.LimitsExceeded", text)
}

fn check_name(name: &str) -> Result<(), Refusal> {
    match is_name(name) && name != BUS {
        true => Ok(()),
        false => Err(refusal(
            "org.freedesktop.DBus.Error.InvalidArgs",
            format!("a program cannot be called {name}"),
        )),
    }
}

enum Piece {
    Line(Vec<u8>),
    Message(Vec<u8>),
}

impl Client {
    /// The next whole piece of what it sent.
    fn next(&mut self) -> Option<Piece> {
        if matches!(self.state, State::New) {
            if *self.input.first()? != 0 {
                self.state = State::Ended;
                return None;
            }
            self.input.remove(0);
            self.state = State::Lines { is_known: false };
        }
        match self.state {
            State::Lines { .. } => {
                let end = self.input.windows(2).position(|two| two == b"\r\n");
                let Some(end) = end.filter(|end| *end <= MAX_LINE) else {
                    if self.input.len() > MAX_LINE {
                        self.state = State::Ended;
                    }
                    return None;
                };
                let line = self.input.drain(..end).collect();
                self.input.drain(..2);
                Some(Piece::Line(line))
            }
            State::Messages { .. } => {
                let start = self.input.first_chunk::<START>()?;
                let Some(len) = wire::message_len(start) else {
                    self.state = State::Ended;
                    return None;
                };
                if self.input.len() < len {
                    return None;
                }
                Some(Piece::Message(self.input.drain(..len).collect()))
            }
            State::New | State::Ended => None,
        }
    }

    /// Before the messages the two sides agree who the program is: "Authentication Protocol" in the specification. Only
    /// programs of the one user can reach the bus, so everybody is believed who says that it is that one.
    fn line(&mut self, line: &[u8], id: &str, user: u32) {
        let line = core::str::from_utf8(line).unwrap_or_default();
        let mut words = line.split(' ').filter(|word| !word.is_empty());
        let (command, first, second) = (words.next(), words.next(), words.next());
        // In hexadecimal digits, each the code of a decimal one.
        let is_user = |text: &str| {
            let digits: String = format!("{user}")
                .bytes()
                .map(|b| format!("{b:02x}"))
                .collect();
            text.eq_ignore_ascii_case(&digits)
        };
        let ok = format!("OK {id}\r\n");
        let (answer, knows) = match (command, first) {
            (Some("AUTH"), Some("EXTERNAL")) => match second {
                Some(name) if is_user(name) => (ok.as_str(), true),
                None => ("DATA\r\n", false),
                Some(_) => ("REJECTED EXTERNAL\r\n", false),
            },
            // The answer to an empty question: it is who the connection says.
            (Some("DATA"), name) if name.is_none_or(is_user) => (ok.as_str(), true),
            (Some("AUTH" | "CANCEL" | "ERROR" | "DATA"), _) => ("REJECTED EXTERNAL\r\n", false),
            (Some("BEGIN"), _) => {
                self.state = match self.state {
                    State::Lines { is_known: true } => State::Messages { has_name: false },
                    _ => State::Ended,
                };
                return;
            }
            // The bus only throws files away, and says so when they are for somebody. But after a no here GLib breaks its
            // connection as soon as a program wants to send one, and ends the program with it.
            (Some("NEGOTIATE_UNIX_FD"), _) => {
                self.output.extend(b"AGREE_UNIX_FD\r\n");
                return;
            }
            _ => {
                self.output.extend(b"ERROR\r\n");
                return;
            }
        };
        self.output.extend(answer.as_bytes());
        self.state = State::Lines { is_known: knows };
    }
}

/// What the bus can do, for programs that ask.
const INTROSPECTION: &str = r#"<!DOCTYPE node PUBLIC "-//freedesktop//DTD D-BUS Object Introspection 1.0//EN" "http://www.freedesktop.org/standards/dbus/1.0/introspect.dtd">
<node>
  <interface name="org.freedesktop.DBus">
    <method name="Hello"><arg direction="out" type="s"/></method>
    <method name="RequestName"><arg direction="in" type="s"/><arg direction="in" type="u"/><arg direction="out" type="u"/></method>
    <method name="ReleaseName"><arg direction="in" type="s"/><arg direction="out" type="u"/></method>
    <method name="StartServiceByName"><arg direction="in" type="s"/><arg direction="in" type="u"/><arg direction="out" type="u"/></method>
    <method name="UpdateActivationEnvironment"><arg direction="in" type="a{ss}"/></method>
    <method name="NameHasOwner"><arg direction="in" type="s"/><arg direction="out" type="b"/></method>
    <method name="ListNames"><arg direction="out" type="as"/></method>
    <method name="ListActivatableNames"><arg direction="out" type="as"/></method>
    <method name="AddMatch"><arg direction="in" type="s"/></method>
    <method name="RemoveMatch"><arg direction="in" type="s"/></method>
    <method name="GetNameOwner"><arg direction="in" type="s"/><arg direction="out" type="s"/></method>
    <method name="ListQueuedOwners"><arg direction="in" type="s"/><arg direction="out" type="as"/></method>
    <method name="GetConnectionUnixUser"><arg direction="in" type="s"/><arg direction="out" type="u"/></method>
    <method name="GetConnectionUnixProcessID"><arg direction="in" type="s"/><arg direction="out" type="u"/></method>
    <method name="GetConnectionCredentials"><arg direction="in" type="s"/><arg direction="out" type="a{sv}"/></method>
    <method name="GetId"><arg direction="out" type="s"/></method>
    <property name="Features" type="as" access="read"/>
    <property name="Interfaces" type="as" access="read"/>
    <signal name="NameOwnerChanged"><arg type="s"/><arg type="s"/><arg type="s"/></signal>
    <signal name="NameLost"><arg type="s"/></signal>
    <signal name="NameAcquired"><arg type="s"/></signal>
  </interface>
  <interface name="org.freedesktop.DBus.Introspectable">
    <method name="Introspect"><arg direction="out" type="s"/></method>
  </interface>
  <interface name="org.freedesktop.DBus.Peer">
    <method name="GetMachineId"><arg direction="out" type="s"/></method>
    <method name="Ping"/>
  </interface>
  <interface name="org.freedesktop.DBus.Properties">
    <method name="Get"><arg direction="in" type="s"/><arg direction="in" type="s"/><arg direction="out" type="v"/></method>
    <method name="GetAll"><arg direction="in" type="s"/><arg direction="out" type="a{sv}"/></method>
  </interface>
</node>
"#;
