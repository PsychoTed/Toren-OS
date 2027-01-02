// SPDX-License-Identifier: MIT OR Apache-2.0

#![allow(clippy::arithmetic_side_effects, clippy::indexing_slicing)]

use super::*;
use proptest::prelude::*;

struct App {
    program: Program,
    serial: u32,
}

impl App {
    fn new(bus: &mut Bus) -> App {
        let program = bus.connect(2);
        bus.receive(program, b"\0AUTH EXTERNAL 30\r\nBEGIN\r\n");
        let mut app = App { program, serial: 0 };
        app.call(bus, BUS, (PATH, BUS, "Hello"), &Values::default());
        bus.sent(program, bus.output(program).len());
        app
    }

    fn call(&mut self, bus: &mut Bus, to: &str, what: (&str, &str, &str), values: &Values) {
        self.serial += 1;
        let header = Header {
            kind: CALL,
            serial: self.serial,
            path: Some(what.0.into()),
            interface: Some(what.1.into()),
            member: Some(what.2.into()),
            destination: Some(to.into()),
            signature: values.types.clone(),
            ..Header::default()
        };
        bus.receive(self.program, &header.write(&values.values.data));
    }

    fn choose(&mut self, bus: &mut Bus, member: &str, options: impl FnOnce(&mut Writer)) {
        let mut values = Values::text("wayland:1");
        values.add_text("Open");
        values.types.push_str("a{sv}");
        values.values.array(8, options);
        self.call(bus, NAME, (PLACE, CHOOSER, member), &values);
    }

    fn messages(&self, bus: &mut Bus) -> Vec<(Header, Vec<u8>)> {
        let data = bus.output(self.program).to_vec();
        bus.sent(self.program, data.len());
        let (mut rest, mut all) = (&data[..], Vec::new());
        while !rest.is_empty() {
            let len = wire::message_len(rest.first_chunk().unwrap()).unwrap();
            let (header, body) = wire::read(&rest[..len]).unwrap();
            all.push((header, body.to_vec()));
            rest = &rest[len..];
        }
        all
    }

    /// The only message, which is an answer with one text.
    fn text(&self, bus: &mut Bus) -> (u8, String) {
        let messages = self.messages(bus);
        assert_eq!(messages.len(), 1, "{messages:?}");
        let (header, body) = &messages[0];
        assert_eq!(header.reply_to, Some(self.serial));
        let text = header.arguments(body).next().unwrap().2.to_string();
        (header.kind, text)
    }
}

fn start() -> (Bus, Portal, App) {
    let mut bus = Bus::new([1; 16], 0);
    let portal = Portal::start(&mut bus, Scheme::Dark);
    let app = App::new(&mut bus);
    (bus, portal, app)
}

fn filter(list: &mut Writer, label: &str, patterns: &[(u32, &str)]) {
    list.align(8);
    list.string(label);
    list.array(8, |list| {
        for (kind, pattern) in patterns {
            list.align(8);
            list.u32(*kind);
            list.string(pattern);
        }
    });
}

fn text(list: &mut Writer, name: &str, value: &str) {
    property(list, name, "s");
    list.string(value);
}

/// Ask the file manager. The answer, if there is one now.
fn show(
    bus: &mut Bus,
    portal: &mut Portal,
    app: &mut App,
    what: &str,
    uris: &[&str],
) -> Option<u8> {
    let mut values = Values {
        types: "ass".into(),
        ..Values::default()
    };
    let write = |list: &mut Writer| uris.iter().for_each(|uri| list.string(uri));
    values.values.array(4, write);
    values.values.string("");
    app.call(bus, MANAGER, (MANAGER_PLACE, MANAGER, what), &values);
    portal.serve(bus);
    answered(bus, app)
}

fn answered(bus: &mut Bus, app: &App) -> Option<u8> {
    let messages = app.messages(bus);
    let (header, _) = messages.first()?;
    assert_eq!(header.reply_to, Some(app.serial));
    Some(header.kind)
}

#[test]
fn a_program_shows_its_files() {
    let (mut bus, mut portal, mut app) = start();
    for (does, kind) in [(true, RETURN), (false, ERROR)] {
        let uris = ["file:///home/a%20b%C3%a5", "file://toren/downloads/x"];
        let answer = show(&mut bus, &mut portal, &mut app, "ShowItems", &uris);
        assert_eq!((answer, portal.wants_to_show()), (None, true));
        let shown = portal.shown().unwrap();
        assert_eq!(
            shown.paths,
            ["/home/a bå", "/downloads/x"].map(str::as_bytes)
        );
        assert!(!portal.wants_to_show());
        portal.has_shown(&mut bus, shown, does);
        assert_eq!(answered(&mut bus, &app), Some(kind));
    }
    // What is no file here.
    for uri in [
        "http://a/b",
        "file://a",
        "file:///a%2",
        "file:///a%zz",
        "file:///%00",
        "/a",
    ] {
        let answer = show(&mut bus, &mut portal, &mut app, "ShowFolders", &[uri]);
        assert_eq!(answer, Some(ERROR), "{uri}");
    }
    let one = ["file:///a"];
    let answer = show(&mut bus, &mut portal, &mut app, "ShowItemProperties", &one);
    assert_eq!(answer, Some(ERROR));
    // Only so many wait, and none for a program that is gone.
    for at in 0..=MAX_QUESTIONS {
        let answer = show(&mut bus, &mut portal, &mut app, "ShowItems", &one);
        assert_eq!(answer.is_some(), at == MAX_QUESTIONS);
    }
    bus.disconnect(app.program);
    portal.serve(&mut bus);
    assert!(!portal.wants_to_show());
}

/// As [`show`], at the portal. `path`: of the file that comes with it.
fn open(bus: &mut Bus, portal: &mut Portal, app: &mut App, path: Option<&[u8]>, index: u32) {
    open_by(bus, portal, app, "OpenDirectory", path, index);
}

fn open_by(
    bus: &mut Bus,
    portal: &mut Portal,
    app: &mut App,
    member: &str,
    path: Option<&[u8]>,
    index: u32,
) {
    let mut values = Values::text("wayland:1");
    values.types.push_str("ha{sv}");
    values.values.u32(index);
    values
        .values
        .array(8, |list| text(list, "handle_token", "mine"));
    app.serial += 1;
    let header = Header {
        kind: CALL,
        serial: app.serial,
        path: Some(PLACE.into()),
        interface: Some(OPENER.into()),
        member: Some(member.into()),
        destination: Some(NAME.into()),
        signature: values.types.clone(),
        ..Header::default()
    };
    let body = &values.values.data;
    let message = match path {
        Some(path) => {
            bus.pass(app.program, path);
            crate::tests::with_a_file(&header, body)
        }
        None => header.write(body),
    };
    bus.receive(app.program, &message);
    portal.serve(bus);
}

#[test]
fn a_program_shows_an_open_file() {
    let (mut bus, mut portal, mut app) = start();
    for (path, index) in [(None, 0), (Some(&b"/a"[..]), 1)] {
        open(&mut bus, &mut portal, &mut app, path, index);
        assert_eq!(answered(&mut bus, &app), Some(ERROR));
    }
    open(&mut bus, &mut portal, &mut app, Some(b"/a"), 0);
    let shown = portal.shown().unwrap();
    assert_eq!(shown.paths, [b"/a"]);
    portal.has_shown(&mut bus, shown, false);
    assert_eq!(answered(&mut bus, &app), Some(ERROR));
    open(&mut bus, &mut portal, &mut app, Some(b"/b"), 0);
    let shown = portal.shown().unwrap();
    assert_eq!(shown.paths, [b"/b"]);
    portal.has_shown(&mut bus, shown, true);
    // Where it is told, and then that it is done.
    let messages = app.messages(&mut bus);
    let [(returned, handle), (told, how)] = &messages[..] else {
        panic!("{messages:?}");
    };
    let handle = returned.arguments(handle).next().unwrap().2;
    assert!(handle.ends_with("/mine"));
    assert_eq!(
        (returned.kind, returned.reply_to),
        (RETURN, Some(app.serial))
    );
    assert_eq!((told.kind, told.path.as_deref()), (SIGNAL, Some(handle)));
    let mut how = Reader::new(how, told.big);
    assert_eq!(how.u32(), Some(Answer::DONE));
    assert!(how.array(8).unwrap().is_empty());
}

#[test]
fn a_program_has_a_file_opened() {
    let (mut bus, mut portal, mut app) = start();
    let file = Some(&b"/a"[..]);
    open_by(&mut bus, &mut portal, &mut app, "OpenFile", file, 0);
    let shown = portal.shown().unwrap();
    assert!(shown.opens && shown.paths == [b"/a"]);
    portal.has_shown(&mut bus, shown, true);
    assert_eq!(app.messages(&mut bus).len(), 2);
    open(&mut bus, &mut portal, &mut app, file, 0);
    assert!(!portal.shown().unwrap().opens);
    open_by(&mut bus, &mut portal, &mut app, "OpenURI", file, 0);
    assert!(portal.shown().is_none());
    app.messages(&mut bus);

    // GLib's way, for what a desktop file says that it opens.
    let place = (HANDLER_PLACE, APPLICATION, "Open");
    let mut values = Values::default();
    values.types.push_str("as");
    values
        .values
        .array(4, |list| list.string("file:///home/Downloads/a%20b.exe"));
    app.call(&mut bus, HANDLER, place, &values);
    portal.serve(&mut bus);
    assert_eq!(answered(&mut bus, &app), Some(ERROR));
    values.types.push_str("a{sv}");
    values.values.array(8, |_| {});
    for does in [true, false] {
        app.call(&mut bus, HANDLER, place, &values);
        portal.serve(&mut bus);
        let shown = portal.shown().unwrap();
        assert!(shown.opens && shown.paths == [b"/home/Downloads/a b.exe"]);
        assert_eq!(answered(&mut bus, &app), None);
        portal.has_shown(&mut bus, shown, does);
        let answer = if does { RETURN } else { ERROR };
        assert_eq!(answered(&mut bus, &app), Some(answer));
    }
}

#[test]
fn a_running_app_opens_a_file() {
    let (mut bus, mut portal, mut app) = start();
    let id = "org.a-b.Edit";
    assert!(!portal.open_file(&mut bus, id, b"/picked/1/a"));
    assert!(!portal.open_file(&mut bus, "no name", b"/picked/1/a"));
    let mut name = Values::text(id);
    name.types.push('u');
    name.values.u32(0);
    app.call(&mut bus, BUS, (PATH, BUS, "RequestName"), &name);
    app.messages(&mut bus);
    for kind in [RETURN, ERROR] {
        assert!(portal.open_file(&mut bus, id, b"/picked/1/a b"));
        portal.serve(&mut bus);
        assert_eq!(portal.has_taken(), None);
        let messages = app.messages(&mut bus);
        let (header, body) = &messages[0];
        assert_eq!(header.path.as_deref(), Some("/org/a_b/Edit"));
        assert_eq!(header.interface.as_deref(), Some(APPLICATION));
        assert_eq!(
            (header.member.as_deref(), &header.signature[..]),
            (Some("Open"), "asa{sv}")
        );
        let mut files = Reader::new(body, header.big);
        let mut list = files.array(4).unwrap();
        assert_eq!(list.string(), Some("file:///picked/1/a%20b"));
        assert!(list.is_empty() && files.array(8).unwrap().is_empty());
        app.serial += 1;
        let answer = Header {
            kind,
            serial: app.serial,
            destination: header.sender.clone(),
            reply_to: Some(header.serial),
            error: (kind == ERROR).then(|| "a.b.No".into()),
            ..Header::default()
        };
        bus.receive(app.program, &answer.write(&[]));
        portal.serve(&mut bus);
        assert_eq!(portal.has_taken(), Some(kind == RETURN));
    }
}

#[test]
fn programs_hear_that_the_desktop_is_dark() {
    let (mut bus, mut portal, mut app) = start();
    let mut ask = |member, values: Values| {
        app.call(&mut bus, NAME, (PLACE, SETTINGS, member), &values);
        portal.serve(&mut bus);
        let messages = app.messages(&mut bus);
        assert_eq!(messages.len(), 1, "{messages:?}");
        messages.into_iter().next().unwrap()
    };
    let groups = |names: &[&str]| {
        let mut values = Values {
            types: "as".into(),
            ..Values::default()
        };
        values
            .values
            .array(4, |list| names.iter().for_each(|name| list.string(name)));
        values
    };
    for (names, is_there) in [
        (&[][..], true),
        (&[""], true),
        (&["org.gnome.desktop.interface", APPEARANCE], true),
        (&["org.freedesktop.*"], true),
        (&["org.gnome.*", "org.freedesktop"], false),
    ] {
        let (header, body) = ask("ReadAll", groups(names));
        assert_eq!(
            (header.kind, &header.signature[..]),
            (RETURN, "a{sa{sv}}"),
            "{names:?}"
        );
        let mut list = Reader::new(&body, header.big).array(8).unwrap();
        assert_eq!(list.is_empty(), !is_there, "{names:?}");
        if is_there {
            assert_eq!(list.string(), Some(APPEARANCE));
            let mut own = list.array(8).unwrap();
            assert_eq!((own.string(), own.signature()), (Some(SCHEME), Some("u")));
            assert_eq!((own.u32(), own.is_empty()), (Some(1), true));
            assert!(list.is_empty());
        }
    }
    let setting = |group: &str, name: &str| {
        let mut values = Values::text(group);
        values.add_text(name);
        values
    };
    for (member, depth) in [("Read", 2), ("ReadOne", 1)] {
        let (header, body) = ask(member, setting(APPEARANCE, SCHEME));
        assert_eq!((header.kind, &header.signature[..]), (RETURN, "v"));
        let mut value = Reader::new(&body, header.big);
        for _ in 1..depth {
            assert_eq!(value.signature(), Some("v"));
        }
        assert_eq!((value.signature(), value.u32()), (Some("u"), Some(1)));
        for (group, name) in [(APPEARANCE, "contrast"), ("a.b", SCHEME)] {
            assert_eq!(ask(member, setting(group, name)).0.kind, ERROR);
        }
        assert_eq!(ask(member, Values::text(APPEARANCE)).0.kind, ERROR);
    }
    assert_eq!(ask("ReadAll", Values::text(APPEARANCE)).0.kind, ERROR);
}

#[test]
fn a_program_gets_what_the_user_picks() {
    let (mut bus, mut portal, mut app) = start();
    app.choose(&mut bus, "OpenFile", |list| {
        text(list, "handle_token", "abc_1");
        text(list, "accept_label", "_Open");
        property(list, "modal", "b");
        list.u32(1);
        property(list, "multiple", "b");
        list.u32(1);
        property(list, "filters", "a(sa(us))");
        list.array(8, |list| {
            filter(list, "Pictures", &[(0, "*.png"), (0, "*.[jJ][pP][gG]")]);
            filter(list, "All", &[(0, "*")]);
        });
    });
    portal.serve(&mut bus);
    let handle = "/org/freedesktop/portal/desktop/request/1_2/abc_1";
    assert_eq!(app.text(&mut bus), (RETURN, handle.into()));
    let question = portal.question().unwrap();
    assert_eq!(question.wanted, Wanted::File { multiple: true });
    assert_eq!(question.endings, ["png", "jpg"]);
    assert_eq!(question.label, "Pictures");
    assert!(portal.question().is_none() && portal.is_open(question.number));

    let files = ["/run/flatpak/doc/1/a b.png".as_bytes(), "/ö".as_bytes()];
    portal.answer(&mut bus, question.number, Answer::Files(&files));
    let messages = app.messages(&mut bus);
    let (header, body) = &messages[0];
    assert_eq!(header.member.as_deref(), Some("Response"));
    assert_eq!(header.interface.as_deref(), Some(REQUEST));
    assert_eq!(header.path.as_deref(), Some(handle));
    assert_eq!(header.sender.as_deref(), Some(":1.1"));
    let mut reader = Reader::new(body, false);
    assert_eq!(reader.u32(), Some(0));
    let mut list = reader.array(8).unwrap();
    assert_eq!(
        (list.string(), list.signature()),
        (Some("uris"), Some("as"))
    );
    let mut uris = list.array(4).unwrap();
    assert_eq!(uris.string(), Some("file:///run/flatpak/doc/1/a%20b.png"));
    assert_eq!(uris.string(), Some("file:///%C3%B6"));
    assert!(uris.is_empty() && list.is_empty() && reader.is_empty());
    // Once.
    portal.answer(&mut bus, question.number, Answer::Cancelled);
    assert!(app.messages(&mut bus).is_empty() && !portal.is_open(question.number));
}

#[test]
fn a_name_is_never_a_place() {
    let (mut bus, mut portal, mut app) = start();
    for (name, wanted) in [
        ("notes.txt", "notes.txt"),
        ("/etc/passwd", "passwd"),
        ("../..", ""),
        ("a\nb", ""),
        (&"x".repeat(256), ""),
    ] {
        app.choose(&mut bus, "SaveFile", |list| {
            text(list, "current_name", name);
            // Not known here.
            property(list, "current_folder", "ay");
            list.array(1, |list| list.u8(0));
        });
        portal.serve(&mut bus);
        let question = portal.question().unwrap();
        assert_eq!(
            (question.wanted, question.name.as_str()),
            (Wanted::Save, wanted)
        );
        portal.answer(&mut bus, question.number, Answer::Cancelled);
        let messages = app.messages(&mut bus);
        assert_eq!(messages.len(), 2);
        assert_eq!(messages[1].1, [1, 0, 0, 0, 0, 0, 0, 0]);
    }
}

#[test]
fn questions_end_with_who_asked() {
    let (mut bus, mut portal, mut app) = start();
    let mut other = App::new(&mut bus);
    let ask = |app: &mut App, bus: &mut Bus, portal: &mut Portal| {
        app.choose(bus, "OpenFile", |list| text(list, "handle_token", "a/b"));
        portal.serve(bus);
        (app.text(bus), portal.question().map(|q| q.number))
    };
    let ((_, handle), one) = ask(&mut app, &mut bus, &mut portal);
    assert!(handle.ends_with("/1_2/toren1"), "{handle}");
    let (_, two) = ask(&mut app, &mut bus, &mut portal);
    let [one, two] = [one, two].map(Option::unwrap);

    // Only the one who asked can take it back.
    let close = (handle.as_str(), REQUEST, "Close");
    other.call(&mut bus, NAME, close, &Values::default());
    portal.serve(&mut bus);
    assert_eq!(other.text(&mut bus).0, ERROR);
    assert!(portal.is_open(one));
    app.call(&mut bus, NAME, close, &Values::default());
    portal.serve(&mut bus);
    assert_eq!(app.messages(&mut bus)[0].0.kind, RETURN);
    assert!(!portal.is_open(one) && portal.is_open(two));

    bus.disconnect(app.program);
    portal.serve(&mut bus);
    assert!(!portal.is_open(two));

    for _ in 0..MAX_QUESTIONS {
        assert_eq!(ask(&mut other, &mut bus, &mut portal).0.0, RETURN);
    }
    assert_eq!(ask(&mut other, &mut bus, &mut portal).0.0, ERROR);
}

#[test]
fn a_program_cannot_be_the_portal() {
    let (mut bus, _, mut app) = start();
    let mut name = Values::text(NAME);
    name.types.push('u');
    name.values.u32(REPLACE_EXISTING | DO_NOT_QUEUE);
    app.call(&mut bus, BUS, (PATH, BUS, "RequestName"), &name);
    // It is taken.
    assert_eq!(app.messages(&mut bus)[0].1, [3, 0, 0, 0]);
}

#[test]
fn endings() {
    for (pattern, wanted) in [
        ("*.png", Some("png")),
        ("*.[pP][nN][gG]", Some("png")),
        ("*.Mp3", Some("mp3")),
        ("*", None),
        ("*.", None),
        ("*.*", None),
        ("*.tar.gz", None),
        ("*.[pq]", None),
        ("*.[p", None),
        ("*.[pPp]", None),
        ("a*.png", None),
    ] {
        assert_eq!(ending(pattern).as_deref(), wanted, "{pattern}");
    }
}

/// A kind of file that the dialog does not know: all files, and not none.
#[test]
fn a_filter_that_says_nothing() {
    let (mut bus, mut portal, mut app) = start();
    app.choose(&mut bus, "OpenFile", |list| {
        property(list, "filters", "a(sa(us))");
        list.array(8, |list| filter(list, "Text", &[(0, "*.txt")]));
        property(list, "current_filter", "(sa(us))");
        filter(list, "Pictures", &[(0, "*.png"), (1, "image/*")]);
    });
    portal.serve(&mut bus);
    let question = portal.question().unwrap();
    assert!(question.endings.is_empty() && question.label.is_empty());
}

proptest! {
    #[test]
    fn any_body(body in proptest::collection::vec(any::<u8>(), 0..200)) {
        let _ = Options::read(Reader::new(&body, false));
        let (mut bus, mut portal, mut app) = start();
        let mut values = Values { types: "ssa{sv}".into(), ..Values::default() };
        values.values.data = body;
        app.call(&mut bus, NAME, (PLACE, CHOOSER, "OpenFile"), &values);
        portal.serve(&mut bus);
        assert!(!bus.has_ended(app.program));
        assert_eq!(app.messages(&mut bus).len(), 1);
    }
}
