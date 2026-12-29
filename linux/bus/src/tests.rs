// SPDX-License-Identifier: MIT OR Apache-2.0
//! The bus beside `dbus-daemon`, which gets the same requests and has to give the same answers, and with real programs.

#![allow(clippy::arithmetic_side_effects, clippy::indexing_slicing)]

use super::*;
use proptest::prelude::*;
use proptest::test_runner::TestRunner;
use std::io::{ErrorKind, Read, Write};
use std::os::unix::fs::MetadataExt;
use std::os::unix::net::{UnixListener, UnixStream};
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};
use std::time::{Duration, Instant};
use wire::Reader;

fn user() -> u32 {
    std::fs::metadata("/proc/self").unwrap().uid()
}

/// Where the buses of this test process are.
fn folder() -> PathBuf {
    let folder = std::env::temp_dir().join(format!("toren-bus-{}", std::process::id()));
    std::fs::create_dir_all(&folder).unwrap();
    folder
}

/// This bus, at a path, until the test process ends. Each test has its own.
fn ours(test: &str) -> PathBuf {
    let path = folder().join(test);
    let listener = UnixListener::bind(&path).unwrap();
    listener.set_nonblocking(true).unwrap();
    std::thread::spawn(move || serve(&listener));
    path
}

fn serve(listener: &UnixListener) {
    let mut bus = Bus::new([0xab; 16], user());
    let mut programs: Vec<(Program, UnixStream)> = Vec::new();
    loop {
        if let Ok((stream, _)) = listener.accept() {
            stream.set_nonblocking(true).unwrap();
            programs.push((bus.connect(std::process::id()), stream));
        }
        let mut gone = Vec::new();
        for (program, stream) in &mut programs {
            let mut data = [0; 1000];
            match stream.read(&mut data) {
                Ok(0) => gone.push(*program),
                Ok(len) => bus.receive(*program, &data[..len]),
                Err(e) if e.kind() == ErrorKind::WouldBlock => {}
                Err(_) => gone.push(*program),
            }
        }
        for (program, stream) in &mut programs {
            if let Ok(len) = stream.write(bus.output(*program)) {
                bus.sent(*program, len);
            }
            if bus.has_ended(*program) {
                gone.push(*program);
            }
        }
        programs.retain(|(program, _)| !gone.contains(program));
        gone.dedup();
        gone.into_iter().for_each(|program| bus.disconnect(program));
        std::thread::sleep(Duration::from_micros(50));
    }
}

struct Daemon(Child);

impl Drop for Daemon {
    fn drop(&mut self) {
        let _ = self.0.kill();
        let _ = self.0.wait();
    }
}

/// `dbus-daemon`, without services of the machine.
fn theirs() -> (Daemon, PathBuf) {
    let folder = folder();
    let path = folder.join("theirs");
    let config = folder.join("config");
    let text = format!(
        r#"<!DOCTYPE busconfig PUBLIC "-//freedesktop//DTD D-Bus Bus Configuration 1.0//EN" "http://www.freedesktop.org/standards/dbus/1.0/busconfig.dtd">
<busconfig><type>session</type><listen>unix:path={}</listen><auth>EXTERNAL</auth>
<policy context="default"><allow send_destination="*" eavesdrop="true"/><allow eavesdrop="true"/><allow own="*"/></policy></busconfig>"#,
        path.display()
    );
    std::fs::write(&config, text).unwrap();
    let mut command = Command::new("dbus-daemon");
    command.arg(format!("--config-file={}", config.display()));
    let child = command.args(["--nofork", "--nopidfile"]).spawn();
    let child = child.expect("dbus-daemon (Ubuntu's package dbus-daemon)");
    let start = Instant::now();
    while !path.exists() {
        assert!(start.elapsed() < Duration::from_secs(10));
        std::thread::sleep(Duration::from_millis(5));
    }
    (Daemon(child), path)
}

/// One connection that says exactly what the test wants.
struct Raw {
    stream: UnixStream,
    input: Vec<u8>,
    serial: u32,
    name: String,
}

impl Raw {
    fn new(path: &Path) -> Raw {
        let mut stream = UnixStream::connect(path).unwrap();
        stream
            .set_read_timeout(Some(Duration::from_secs(10)))
            .unwrap();
        let digits: String = format!("{}", user())
            .bytes()
            .map(|b| format!("{b:02x}"))
            .collect();
        write!(stream, "\0AUTH EXTERNAL {digits}\r\n").unwrap();
        let mut line = [0; 37];
        stream.read_exact(&mut line).unwrap();
        assert!(line.starts_with(b"OK ") && line.ends_with(b"\r\n"));
        stream.write_all(b"BEGIN\r\n").unwrap();
        let mut raw = Raw {
            stream,
            input: Vec::new(),
            serial: 0,
            name: String::new(),
        };
        raw.ask("Hello", Values::default());
        let (header, body) = raw.receive().unwrap();
        raw.name = header.arguments(&body).next().unwrap().2.into();
        let (header, _) = raw.receive().unwrap();
        assert_eq!(header.member.as_deref(), Some("NameAcquired"));
        raw
    }

    fn send(&mut self, mut header: Header, body: &Values) -> u32 {
        self.serial += 1;
        header.serial = self.serial;
        header.signature.clone_from(&body.types);
        self.stream
            .write_all(&header.write(&body.values.data))
            .unwrap();
        self.serial
    }

    fn ask(&mut self, member: &str, values: Values) -> u32 {
        self.send(call(BUS, PATH, BUS, member), &values)
    }

    fn receive(&mut self) -> Option<(Header, Vec<u8>)> {
        loop {
            if let Some(start) = self.input.first_chunk() {
                let len = wire::message_len(start).unwrap();
                if self.input.len() >= len {
                    let message: Vec<u8> = self.input.drain(..len).collect();
                    let (header, body) = wire::read(&message).unwrap();
                    return Some((header, body.to_vec()));
                }
            }
            let mut data = [0; 4096];
            let len = self.stream.read(&mut data).unwrap();
            if len == 0 {
                return None;
            }
            self.input.extend(&data[..len]);
        }
    }

    /// Everything that came until now.
    fn all(&mut self) -> Vec<(Header, Vec<u8>)> {
        let ping = self.send(call(BUS, PATH, PEER, "Ping"), &Values::default());
        let mut all = Vec::new();
        loop {
            let message = self.receive().unwrap();
            if message.0.reply_to == Some(ping) {
                return all;
            }
            all.push(message);
        }
    }
}

fn call(to: &str, path: &str, interface: &str, member: &str) -> Header {
    Header {
        kind: CALL,
        path: Some(path.into()),
        interface: Some(interface.into()),
        member: Some(member.into()),
        destination: Some(to.into()),
        ..Header::default()
    }
}

const NAMES: [&str; 3] = ["org.example.A", "org.example.A.b", "org.example.C"];
const PLACES: [&str; 4] = ["/", "/a", "/a/b", "/ab"];
const RULES: [&str; 14] = [
    "",
    "type='signal'",
    "type='method_call'",
    "sender='org.example.A'",
    "sender='org.freedesktop.DBus',member='NameOwnerChanged'",
    "arg0namespace='org.example.A',type='signal'",
    "path_namespace='/a'",
    "path='/a/b',interface='org.example.I'",
    "arg0='org.example.C'",
    "arg1path='/a/'",
    "member=Changed,arg1='/a'",
    "type='signal',type='signal'",
    "arg64='x'",
    "path='/a',path_namespace='/a'",
];

#[derive(Clone, Debug)]
enum Op {
    Request(usize, u32),
    Release(usize),
    AddRule(usize),
    RemoveRule(usize),
    /// One of [`NAMES`] and one of [`PLACES`], as arguments; the path is another place.
    Signal(usize, usize, usize, Option<usize>),
    Call(usize, bool),
    /// To the oldest call that has no answer.
    Answer,
    Ask(usize, usize),
    Leave,
}

fn arb_op() -> impl Strategy<Value = Op> {
    let (name, place) = (0..NAMES.len(), 0..PLACES.len());
    prop_oneof![
        8 => (name.clone(), 0..8u32).prop_map(|(n, f)| Op::Request(n, f)),
        3 => name.clone().prop_map(Op::Release),
        3 => (0..RULES.len()).prop_map(Op::AddRule),
        1 => (0..RULES.len()).prop_map(Op::RemoveRule),
        4 => (name.clone(), place.clone(), place, prop::option::of(name.clone()))
            .prop_map(|(n, a, p, to)| Op::Signal(n, a, p, to)),
        2 => (name.clone(), any::<bool>()).prop_map(|(n, reply)| Op::Call(n, reply)),
        2 => Just(Op::Answer),
        3 => (0..5usize, name).prop_map(|(what, n)| Op::Ask(what, n)),
        1 => Just(Op::Leave),
    ]
}

const PROGRAMS: usize = 3;

/// Three programs on one bus, and what they heard, with names that are the same on both buses.
struct World {
    path: PathBuf,
    programs: Vec<Raw>,
    /// Every name that a program had, in the order in which they came.
    names: Vec<String>,
    /// For each program, who called it and with which number.
    calls: Vec<Vec<(String, u32)>>,
}

impl World {
    fn new(path: &Path) -> World {
        let mut world = World {
            path: path.into(),
            programs: Vec::new(),
            names: Vec::new(),
            calls: vec![Vec::new(); PROGRAMS],
        };
        for _ in 0..PROGRAMS {
            let raw = Raw::new(path);
            world.names.push(raw.name.clone());
            world.programs.push(raw);
        }
        world
    }

    fn apply(&mut self, who: usize, op: &Op) {
        let text = |text: &str| Values::text(text);
        let raw = &mut self.programs[who];
        match op {
            Op::Request(name, flags) => {
                let mut values = text(NAMES[*name]);
                values.types.push('u');
                values.values.u32(*flags);
                raw.ask("RequestName", values);
            }
            Op::Release(name) => {
                raw.ask("ReleaseName", text(NAMES[*name]));
            }
            Op::AddRule(rule) => {
                raw.ask("AddMatch", text(RULES[*rule]));
            }
            Op::RemoveRule(rule) => {
                raw.ask("RemoveMatch", text(RULES[*rule]));
            }
            Op::Signal(name, argument, place, to) => {
                let mut values = text(NAMES[*name]);
                values.add_text(PLACES[*argument]);
                let to = to.map(|to| NAMES[to].into());
                let header = Header {
                    kind: SIGNAL,
                    destination: to,
                    ..call("", PLACES[*place], "org.example.I", "Changed")
                };
                raw.send(header, &values);
            }
            Op::Call(name, reply) => {
                let mut header = call(NAMES[*name], "/a", "org.example.I", "Do");
                header.flags = if *reply { 0 } else { NO_REPLY };
                raw.send(header, &text("what"));
            }
            Op::Answer => {
                if self.calls[who].is_empty() {
                    return;
                }
                let (to, number) = self.calls[who].remove(0);
                let header = Header {
                    kind: RETURN,
                    destination: Some(to),
                    reply_to: Some(number),
                    ..Header::default()
                };
                self.programs[who].send(header, &text("done"));
            }
            Op::Ask(what, name) => {
                let members = [
                    "GetNameOwner",
                    "NameHasOwner",
                    "ListQueuedOwners",
                    "GetConnectionUnixUser",
                    "NoSuchThing",
                ];
                raw.ask(members[*what], text(NAMES[*name]));
            }
            Op::Leave => {
                self.programs[who] = Raw::new(&self.path);
                self.names.push(self.programs[who].name.clone());
                self.calls[who].clear();
            }
        }
    }

    /// What everybody heard since the last time.
    fn heard(&mut self) -> Vec<Vec<String>> {
        // A connection that was closed is noticed some time after it.
        if self.names.len() > PROGRAMS {
            std::thread::sleep(Duration::from_millis(3));
        }
        // Everything that was sent has reached the bus after the first round, and those who hear it after the second.
        let first: Vec<_> = self.programs.iter_mut().map(Raw::all).collect();
        let mut heard = Vec::new();
        for (who, mut messages) in first.into_iter().enumerate() {
            messages.extend(self.programs[who].all());
            for (header, _) in &messages {
                let is_do = header.member.as_deref() == Some("Do");
                if header.kind == CALL && header.flags & NO_REPLY == 0 && is_do {
                    let from = header.sender.clone().unwrap();
                    self.calls[who].push((from, header.serial));
                }
            }
            let mut told: Vec<String> = messages.iter().map(|m| self.describe(m)).collect();
            // Which of the bus's own messages about one change comes first is not said anywhere.
            told.sort();
            heard.push(told);
        }
        heard
    }

    fn describe(&self, (header, body): &(Header, Vec<u8>)) -> String {
        let plain = |text: &str| match self.names.iter().position(|name| name == text) {
            Some(at) => format!("program {at}"),
            None => text.into(),
        };
        let name = |name: &Option<String>| plain(name.as_deref().unwrap_or("-"));
        let mut texts: Vec<String> = header.arguments(body).map(|(_, _, t)| plain(t)).collect();
        // What a person reads is each bus's own.
        if header.kind == ERROR {
            texts.clear();
        }
        let number = match header.signature.as_str() {
            "u" | "b" => Reader::new(body, header.big).u32(),
            _ => None,
        };
        format!(
            "{} from {} to {}: {:?} {:?} {:?} {:?} reply to {:?}, {} {texts:?} {number:?}",
            header.kind,
            name(&header.sender),
            name(&header.destination),
            header.path,
            header.interface,
            header.member,
            header.error,
            header.reply_to,
            header.signature,
        )
    }
}

#[test]
fn the_same_as_dbus_daemon() {
    let (_daemon, theirs) = theirs();
    let ours = ours("compared");
    let ops = prop::collection::vec((0..PROGRAMS, arb_op()), 1..25);
    let mut runner = TestRunner::new(ProptestConfig {
        cases: 300,
        failure_persistence: None,
        ..ProptestConfig::default()
    });
    let result = runner.run(&ops, |ops| {
        let mut worlds = [World::new(&ours), World::new(&theirs)];
        for (who, op) in &ops {
            let [ours, theirs] = &mut worlds;
            ours.apply(*who, op);
            theirs.apply(*who, op);
            prop_assert_eq!(ours.heard(), theirs.heard(), "after {} did {:?}", who, op);
        }
        Ok(())
    });
    result.unwrap_or_else(|e| panic!("{e}"));
}

proptest! {
    #[test]
    fn any_bytes(data in prop::collection::vec(any::<u8>(), 0..200), at in 0..400usize, short in 1..50usize) {
        let mut bus = Bus::new([1; 16], 0);
        let program = bus.connect(1);
        bus.receive(program, b"\0AUTH EXTERNAL 30\r\nBEGIN\r\n");
        let mut hello = Header { serial: 1, ..call(BUS, PATH, BUS, "Hello") }.write(&[]);
        hello.extend(Header { serial: 2, ..call(BUS, PATH, BUS, "Hello") }.write(&[]));
        for (place, byte) in hello.iter_mut().skip(at).zip(&data) {
            *place = *byte;
        }
        hello.extend(&data);
        for piece in hello.chunks(short) {
            bus.receive(program, piece);
        }
        bus.disconnect(program);
        prop_assert!(bus.has_ended(program));
    }

    #[test]
    fn any_rule(text in "[a-z0-9_=',.\\\\ /]{0,40}") {
        let _ = Rule::read(&text);
    }
}

fn run(bus: &Path, program: &str, args: &[&str]) -> String {
    let address = format!("unix:path={}", bus.display());
    let mut command = Command::new(program);
    command
        .args(args)
        .env("DBUS_SESSION_BUS_ADDRESS", address)
        .stderr(Stdio::inherit());
    let output = command
        .output()
        .unwrap_or_else(|e| panic!("{program}: {e}"));
    assert!(output.status.success(), "{program} {args:?}");
    String::from_utf8(output.stdout).unwrap()
}

/// `dbus-daemon` passes this on, but nobody can use it for anything good.
#[test]
fn an_answer_that_nobody_asked_for() {
    let path = ours("answer");
    let [mut one, mut two] = [Raw::new(&path), Raw::new(&path)];
    let header = Header {
        kind: RETURN,
        destination: Some(two.name.clone()),
        reply_to: Some(1),
        ..Header::default()
    };
    one.send(header, &Values::text("done"));
    assert!(one.all().is_empty() && two.all().is_empty());
}

/// GLib's own implementation of the protocol, and libdbus.
#[test]
fn real_programs() {
    let path = ours("programs");
    let bus = ["--session", "--dest", BUS, "--object-path", PATH];
    let gdbus =
        |command: &str, rest: &[&str]| run(&path, "gdbus", &[&[command], &bus[..], rest].concat());
    let answer = gdbus(
        "call",
        &[
            "--method",
            "org.freedesktop.DBus.NameHasOwner",
            "org.example.Nobody",
        ],
    );
    assert_eq!(answer, "(false,)\n");
    let answer = gdbus(
        "call",
        &[
            "--method",
            "org.freedesktop.DBus.Properties.GetAll",
            "org.freedesktop.DBus",
        ],
    );
    assert_eq!(
        answer,
        "({'Features': <@as []>, 'Interfaces': <@as []>},)\n"
    );
    let answer = gdbus(
        "call",
        &[
            "--method",
            "org.freedesktop.DBus.GetConnectionCredentials",
            "org.freedesktop.DBus",
        ],
    );
    assert!(answer.contains("'ProcessID': <uint32 1>"), "{answer}");
    assert!(gdbus("introspect", &[]).contains("NameOwnerChanged(s arg_0,"));
    let id = "org.freedesktop.DBus.GetId";
    let answer = run(
        &path,
        "dbus-send",
        &[
            "--session",
            "--print-reply=literal",
            "--dest=org.freedesktop.DBus",
            "/",
            id,
        ],
    );
    assert_eq!(answer.trim(), "ab".repeat(16));
}

#[test]
fn who_breaks_the_protocol_goes() {
    let mut bus = Bus::new([1; 16], 1000);
    for bad in [
        &b"x"[..],
        b"\0BEGIN\r\n",
        b"\0AUTH EXTERNAL 3939\r\nBEGIN\r\n",
        &[0; 5000],
    ] {
        let program = bus.connect(1);
        bus.receive(program, bad);
        assert!(bus.has_ended(program), "{bad:?}");
        bus.disconnect(program);
    }
    // GLib asks like this. After a no it would end the program that wants to send a file.
    let program = bus.connect(1);
    bus.receive(
        program,
        b"\0AUTH\r\nAUTH EXTERNAL 31303030\r\nNEGOTIATE_UNIX_FD\r\nBEGIN\r\n",
    );
    let output = String::from_utf8(bus.output(program).to_vec()).unwrap();
    let id = "01".repeat(16);
    let wanted = format!("REJECTED EXTERNAL\r\nOK {id}\r\nAGREE_UNIX_FD\r\n");
    assert_eq!(output, wanted);
    bus.sent(program, output.len());
    // Before it has a name it can do nothing else.
    let signal = Header {
        serial: 1,
        kind: SIGNAL,
        ..call("", "/", "a.b", "C")
    };
    bus.receive(program, &signal.write(&[]));
    assert!(bus.has_ended(program));
}

/// The message, and that a file belongs to it.
pub(crate) fn with_a_file(header: &Header, body: &[u8]) -> Vec<u8> {
    let plain = header.write(body);
    // One more field, for the number of files: `y`, `v` with `u`.
    let fields = u32::from_le_bytes(plain[12..16].try_into().unwrap()) as usize;
    let mut message = plain[..16 + fields].to_vec();
    message.resize(message.len().next_multiple_of(8), 0);
    message.extend([9, 1, b'u', 0, 1, 0, 0, 0]);
    let fields = message.len() as u32 - 16;
    message[12..16].copy_from_slice(&fields.to_le_bytes());
    message.extend(body);
    assert_eq!(wire::read(&message).unwrap().0.files, 1);
    message
}

/// One that sends files without a message ends, and does not fill the memory.
#[test]
fn files_without_a_message() {
    let mut bus = Bus::new([1; 16], 0);
    let program = bus.connect(1);
    for _ in 0..MAX_FILES {
        assert!(!bus.has_ended(program));
        bus.pass(program, b"/a");
    }
    bus.pass(program, b"/a");
    assert!(bus.has_ended(program));
}

/// Of a message with a file nobody else gets anything, and only who sent it hears of it.
#[test]
fn files_go_nowhere() {
    let mut bus = Bus::new([1; 16], 0);
    let [reader, writer] = [1, 2].map(|process| {
        let program = bus.connect(process);
        bus.receive(program, b"\0AUTH EXTERNAL 30\r\nBEGIN\r\n");
        let hello = call(BUS, PATH, BUS, "Hello");
        bus.receive(program, &Header { serial: 1, ..hello }.write(&[]));
        bus.sent(program, bus.output(program).len());
        program
    });
    for (flags, serial) in [(0, 2), (NO_REPLY, 3)] {
        let mut call = call(&unique(reader), "/", "a.b", "C");
        (call.serial, call.flags) = (serial, flags);
        bus.pass(writer, b"/a");
        bus.receive(writer, &with_a_file(&call, &[]));
        assert!(bus.files.is_empty());
        assert!(bus.output(reader).is_empty());
        let (header, _) = wire::read(bus.output(writer)).unwrap();
        let name = "org.freedesktop.DBus.Error.NotSupported";
        assert_eq!(header.error.as_deref(), Some(name));
        assert_eq!(header.reply_to, Some(serial));
        bus.sent(writer, bus.output(writer).len());
        assert!(!bus.has_ended(writer));
    }
}

/// One that does not read cannot fill the memory.
#[test]
fn what_nobody_reads() {
    let mut bus = Bus::new([1; 16], 0);
    let [reader, writer] = [1, 2].map(|process| {
        let program = bus.connect(process);
        bus.receive(program, b"\0AUTH EXTERNAL 30\r\nBEGIN\r\n");
        let hello = call(BUS, PATH, BUS, "Hello");
        bus.receive(program, &Header { serial: 1, ..hello }.write(&[]));
        program
    });
    let mut signal = call(&unique(reader), "/", "a.b", "C");
    (signal.kind, signal.serial) = (SIGNAL, 2);
    let message = signal.write(&vec![0; MAX_MESSAGE / 2]);
    let mut sent = 0;
    while !bus.has_ended(reader) {
        bus.receive(writer, &message);
        sent += 1;
        assert!(sent < 6 && bus.output(reader).len() <= MAX_WAITING);
    }
    assert!(!bus.has_ended(writer) && bus.output(reader).is_empty());
    // And one message cannot be longer than the bus can take.
    let mut start = [0; START];
    start[..4].copy_from_slice(&[b'l', CALL, 0, 1]);
    start[4..8].copy_from_slice(&(MAX_MESSAGE as u32).to_le_bytes());
    bus.receive(writer, &start);
    assert!(bus.has_ended(writer));
}
