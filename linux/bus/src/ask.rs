// SPDX-License-Identifier: MIT OR Apache-2.0

//! The other side of [`portal`](super::portal): a program that asks for a file. It takes and gives bytes, like the bus.

use super::portal::{Answer, CHOOSER, NAME, PLACE, Question, REQUEST, Wanted};
use super::wire::{self, CALL, ERROR, Header, MAX_MESSAGE, RETURN, SIGNAL, Writer};
use super::{BUS, PATH};
use alloc::format;
use alloc::string::String;
use alloc::vec::Vec;

/// The number of the call that asks. The two before it are to the bus.
const ASKS: u32 = 3;

/// How the user answered, as [`Answer`].
#[derive(Clone, Debug, Eq, PartialEq)]
pub enum Reply {
    /// Whole paths.
    Files(Vec<Vec<u8>>),
    Cancelled,
    /// It could not be asked.
    Failed,
}

/// One question, on a connection of its own.
pub struct Asking {
    has_begun: bool,
    /// Where the answer will be told.
    handle: Option<String>,
    input: Vec<u8>,
}

impl Asking {
    /// What to send. All of it can go at once.
    pub fn new(question: &Question, user: u32) -> (Asking, Vec<u8>) {
        let digits = format!("{user}");
        let digits: String = digits.bytes().map(|b| format!("{b:02x}")).collect();
        let mut out = format!("\0AUTH EXTERNAL {digits}\r\nBEGIN\r\n").into_bytes();
        out.extend(to_bus("Hello", 1, None));
        let rule = format!("type='signal',interface='{REQUEST}',member='Response'");
        out.extend(to_bus("AddMatch", 2, Some(&rule)));
        out.extend(ask(question));
        let asking = Asking {
            has_begun: false,
            handle: None,
            input: Vec::new(),
        };
        (asking, out)
    }

    /// `None`: no answer yet.
    pub fn receive(&mut self, data: &[u8]) -> Option<Reply> {
        self.input.extend(data);
        if !self.has_begun {
            // It says OK, or that it does not know this user.
            let end = self.input.windows(2).position(|two| two == b"\r\n");
            let Some(end) = end else {
                return (self.input.len() > MAX_MESSAGE).then_some(Reply::Failed);
            };
            if !self.input.starts_with(b"OK") {
                return Some(Reply::Failed);
            }
            self.input.drain(..end.saturating_add(2));
            self.has_begun = true;
        }
        while let Some(start) = self.input.first_chunk() {
            let Some(len) = wire::message_len(start) else {
                return Some(Reply::Failed);
            };
            if self.input.len() < len {
                return None;
            }
            let message: Vec<u8> = self.input.drain(..len).collect();
            let (header, body) = wire::read(&message)?;
            if let Some(reply) = self.message(&header, body) {
                return Some(reply);
            }
        }
        None
    }

    fn message(&mut self, header: &Header, body: &[u8]) -> Option<Reply> {
        match header.kind {
            RETURN if header.reply_to == Some(ASKS) => {
                self.handle = header
                    .arguments(body)
                    .next()
                    .map(|(_, _, text)| text.into());
                self.handle.is_none().then_some(Reply::Failed)
            }
            ERROR if header.reply_to == Some(ASKS) => Some(Reply::Failed),
            SIGNAL if header.path.is_some() && header.path == self.handle => {
                Some(answer(header, body).unwrap_or(Reply::Failed))
            }
            _ => None,
        }
    }
}

fn to_bus(member: &str, serial: u32, text: Option<&str>) -> Vec<u8> {
    let mut values = Writer::default();
    let mut header = Header {
        kind: CALL,
        serial,
        path: Some(PATH.into()),
        interface: Some(BUS.into()),
        member: Some(member.into()),
        destination: Some(BUS.into()),
        ..Header::default()
    };
    if let Some(text) = text {
        header.signature = "s".into();
        values.string(text);
    }
    header.write(&values.data)
}

fn ask(question: &Question) -> Vec<u8> {
    let mut values = Writer::default();
    // No window, and no title: Toren's dialog has its own.
    values.string("");
    values.string("");
    values.array(8, |list| {
        let mut property = |name: &str, kind: &str, write: &dyn Fn(&mut Writer)| {
            list.align(8);
            list.string(name);
            list.signature(kind);
            write(list);
        };
        match question.wanted {
            Wanted::File { multiple } => {
                property("multiple", "b", &|v| v.u32(multiple.into()));
            }
            Wanted::Folder => property("directory", "b", &|v| v.u32(1)),
            Wanted::Save => property("current_name", "s", &|v| v.string(&question.name)),
        }
        if !question.endings.is_empty() {
            property("filters", "a(sa(us))", &|v| {
                v.array(8, |v| {
                    v.align(8);
                    v.string(&question.label);
                    v.array(8, |v| {
                        for ending in &question.endings {
                            v.align(8);
                            // A pattern, and not a type.
                            v.u32(0);
                            v.string(&format!("*.{ending}"));
                        }
                    });
                });
            });
        }
    });
    let saves = question.wanted == Wanted::Save;
    let header = Header {
        kind: CALL,
        serial: ASKS,
        path: Some(PLACE.into()),
        interface: Some(CHOOSER.into()),
        member: Some(if saves { "SaveFile" } else { "OpenFile" }.into()),
        destination: Some(NAME.into()),
        signature: "ssa{sv}".into(),
        ..Header::default()
    };
    header.write(&values.data)
}

/// Read `ua{sv}`: how it went, and the files.
fn answer(header: &Header, body: &[u8]) -> Option<Reply> {
    (header.signature == "ua{sv}").then_some(())?;
    let mut reader = wire::Reader::new(body, header.big);
    match reader.u32()? {
        Answer::DONE => {}
        Answer::CANCELLED => return Some(Reply::Cancelled),
        _ => return Some(Reply::Failed),
    }
    let mut list = reader.array(8)?;
    while !list.is_empty() {
        list.align(8)?;
        let name = list.string()?;
        let kind = list.signature()?;
        if (name, kind) == ("uris", "as") {
            let mut uris = list.array(4)?;
            let mut files = Vec::new();
            while !uris.is_empty() {
                files.push(path(uris.string()?)?);
            }
            return (!files.is_empty()).then_some(Reply::Files(files));
        }
        let mut types = kind.as_bytes();
        list.skip(&mut types)?;
    }
    None
}

/// The path that a file's address means.
fn path(uri: &str) -> Option<Vec<u8>> {
    let mut rest = uri.strip_prefix("file://")?.as_bytes();
    let mut path = Vec::new();
    while let Some((byte, after)) = rest.split_first() {
        rest = after;
        if *byte != b'%' {
            path.push(*byte);
            continue;
        }
        let (digits, after) = rest.split_first_chunk::<2>()?;
        rest = after;
        let digits = core::str::from_utf8(digits).ok()?;
        path.push(u8::from_str_radix(digits, 16).ok()?);
    }
    (path.starts_with(b"/") && !path.contains(&0)).then_some(path)
}

#[cfg(test)]
mod tests {
    use super::super::Bus;
    use super::super::portal::Portal;
    use super::*;

    /// The answer of our own bus and portal, a few bytes at a time.
    fn ask_portal(question: &Question, reply: Answer) -> (Question, Reply) {
        let mut bus = Bus::new([7; 16], 1000);
        let mut portal = Portal::start(&mut bus, Default::default());
        let program = bus.connect(2);
        let (mut asking, out) = Asking::new(question, 1000);
        for part in out.chunks(5) {
            bus.receive(program, part);
        }
        portal.serve(&mut bus);
        let asked = portal.question().expect("a question");
        portal.answer(&mut bus, asked.number, reply);
        portal.serve(&mut bus);
        let data = bus.output(program).to_vec();
        let mut parts = data.chunks(3);
        let reply = parts.find_map(|part| asking.receive(part));
        (asked, reply.expect("an answer"))
    }

    #[test]
    fn the_portal_understands_it() {
        for wanted in [
            Wanted::File { multiple: false },
            Wanted::File { multiple: true },
            Wanted::Folder,
            Wanted::Save,
        ] {
            let mut question = Question {
                number: 1,
                wanted,
                name: String::new(),
                endings: vec!["txt".into(), "log".into()],
                label: "Text å".into(),
            };
            if wanted == Wanted::Save {
                question.name = "brev 1.txt".into();
            }
            let files: [&[u8]; 2] = [b"/picked/258/a \xc3\xa5%.txt", b"/b"];
            let (asked, reply) = ask_portal(&question, Answer::Files(&files));
            assert_eq!(asked, question);
            assert_eq!(reply, Reply::Files(files.map(Vec::from).to_vec()));
            assert_eq!(ask_portal(&question, Answer::Cancelled).1, Reply::Cancelled);
            question.endings.clear();
            question.label.clear();
            let (asked, reply) = ask_portal(&question, Answer::Failed);
            assert_eq!((asked, reply), (question, Reply::Failed));
        }
    }

    #[test]
    fn a_bus_that_refuses() {
        let question = Question {
            number: 1,
            wanted: Wanted::Folder,
            name: String::new(),
            endings: Vec::new(),
            label: String::new(),
        };
        let receive = |data: &[u8]| Asking::new(&question, 1000).0.receive(data);
        assert_eq!(receive(b"REJECTED EXTERNAL\r\n"), Some(Reply::Failed));
        assert_eq!(receive(b"OK 123"), None);
        assert_eq!(
            receive(b"OK 1\r\nnot a message at all"),
            Some(Reply::Failed)
        );
        // Nobody has a portal here.
        let mut bus = Bus::new([7; 16], 1000);
        let program = bus.connect(2);
        let (mut asking, out) = Asking::new(&question, 1000);
        bus.receive(program, &out);
        assert_eq!(asking.receive(bus.output(program)), Some(Reply::Failed));
    }

    #[test]
    fn addresses() {
        assert_eq!(path("file:///a%20b%C3%A5"), Some("/a bå".into()));
        for bad in [
            "/a",
            "file://a",
            "file:///a%2",
            "file:///a%zz",
            "file:///%00",
        ] {
            assert_eq!(path(bad), None, "{bad}");
        }
    }
}
