// SPDX-License-Identifier: MIT OR Apache-2.0
//! With the repository that Flatpak's own tools made for `toren-flatpak`, and a disk in memory.

use super::*;
use std::collections::{BTreeMap, VecDeque};
use std::fs;
use std::path::PathBuf;
use toren_shelf::{Wish, icons};

const HELLO: &str = "org.example.Hello";
const OTHER: &str = "org.example.Other";
const WORDS: &str = "org.example.Hello.Words";
const PLATFORM: &str = "org.example.Platform";
const NOW: u64 = 1_900_000_000;
const SPARE: u64 = 64 << 20;

fn fixture() -> PathBuf {
    [env!("CARGO_MANIFEST_DIR"), "../toren-flatpak/tests"]
        .iter()
        .collect()
}

fn keys() -> Keys {
    Keys::parse(&fs::read(fixture().join("key.gpg")).unwrap()).unwrap()
}

/// Sends the files in pieces, and counts them.
#[derive(Default)]
struct Files {
    asked: Vec<String>,
    /// Sent instead of the file.
    instead: BTreeMap<String, Vec<u8>>,
    /// Whether it has the newer version of the app.
    is_newer: bool,
    /// Hangs up after so many files.
    ends: Option<usize>,
    /// What is to be asked for next, and how often it was said.
    ahead: Option<(String, u64)>,
    said: usize,
}

impl Server for Files {
    fn get(
        &mut self,
        path: &str,
        most: u64,
        give: &mut dyn FnMut(&[u8]) -> Result<()>,
    ) -> Result<()> {
        if self.ends == Some(self.asked.len()) {
            return Err(Error::Server(1));
        }
        if let Some(ahead) = self.ahead.take() {
            assert_eq!(ahead, (path.into(), most));
        }
        self.asked.push(path.into());
        let data = match self.instead.get(path) {
            Some(data) => data.clone(),
            None => {
                let newer = self.is_newer.then_some("newer").into_iter();
                let mut places = newer.chain(["repository"]);
                let data = places.find_map(|place| fs::read(fixture().join(place).join(path)).ok());
                data.ok_or(Error::Server(404))?
            }
        };
        assert!(data.len() as u64 <= most, "{path}");
        data.chunks(1000).try_for_each(give)
    }

    fn ahead(&mut self, path: &str, most: u64) {
        let new = (path.into(), most);
        if self.ahead.as_ref() != Some(&new) {
            assert_eq!(self.ahead.replace(new), None);
            self.said += 1;
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
enum Thing {
    Folder(BTreeMap<String, Node>),
    File(bool, Vec<u8>),
    Link(String),
}

const NO_ROOM: Error = Error::Disk(7);
/// How many numbers the disk remembers.
const KNOWN: usize = 10;

/// Stricter than the file service: numbers that were not used for a short while are forgotten.
struct Memory {
    things: BTreeMap<Node, Thing>,
    next: Node,
    known: VecDeque<Node>,
    /// Changes that are left before the disk fails.
    changes: Option<usize>,
    free: u64,
    /// Given back, and not free yet.
    waits: u64,
    /// Files that a program has.
    used: Option<Node>,
    /// The user's.
    language: &'static str,
}

impl Memory {
    fn new() -> Self {
        Memory {
            things: BTreeMap::from([(0, Thing::Folder(BTreeMap::new()))]),
            next: 1,
            known: VecDeque::new(),
            changes: None,
            free: 1 << 40,
            waits: 0,
            used: None,
            language: "en",
        }
    }

    fn know(&mut self, node: Node) -> Node {
        self.known.retain(|n| *n != node);
        self.known.push_back(node);
        if self.known.len() > KNOWN {
            self.known.pop_front();
        }
        node
    }

    fn thing(&mut self, node: Node) -> &mut Thing {
        assert!(
            node == 0 || self.known.contains(&node),
            "a number that was forgotten"
        );
        if node != 0 {
            self.know(node);
        }
        self.things.get_mut(&node).unwrap()
    }

    fn folder(&mut self, node: Node) -> &mut BTreeMap<String, Node> {
        match self.thing(node) {
            Thing::Folder(names) => names,
            other => panic!("not a folder: {other:?}"),
        }
    }

    fn change(&mut self) -> Result<()> {
        if let Some(left) = &mut self.changes {
            *left = left.checked_sub(1).ok_or(NO_ROOM)?;
        }
        Ok(())
    }

    fn add(&mut self, folder: Node, name: &str, thing: Thing) -> Result<Node> {
        self.change()?;
        let node = self.next;
        if self.folder(folder).contains_key(name) {
            return Err(Error::Disk(3));
        }
        self.folder(folder).insert(name.into(), node);
        self.next += 1;
        self.things.insert(node, thing);
        Ok(self.know(node))
    }

    /// Everything, as `x path size`.
    fn show(&self) -> Vec<String> {
        fn into(disk: &Memory, node: Node, path: &str, out: &mut Vec<String>) {
            match &disk.things[&node] {
                Thing::Folder(names) => {
                    out.push(format!("d {path}"));
                    for (name, node) in names {
                        into(disk, *node, &format!("{path}/{name}"), out);
                    }
                }
                Thing::File(program, data) => {
                    let kind = if *program { 'x' } else { '-' };
                    out.push(format!("{kind} {path} {}", data.len()));
                }
                Thing::Link(to) => out.push(format!("l {path} -> {to}")),
            }
        }
        let mut out = Vec::new();
        into(self, 0, "", &mut out);
        out
    }
}

impl Disk for &mut Memory {
    fn root(&self) -> Node {
        0
    }

    fn lookup(&mut self, folder: Node, name: &str) -> Result<Option<Node>> {
        let found = self.folder(folder).get(name).copied();
        Ok(found.map(|node| self.know(node)))
    }

    fn list(&mut self, folder: Node) -> Result<Vec<(String, bool)>> {
        let names = self.folder(folder).clone();
        let is_folder = |node| matches!(self.things[&node], Thing::Folder(_));
        Ok(names
            .into_iter()
            .map(|(name, node)| (name, is_folder(node)))
            .collect())
    }

    fn create(&mut self, folder: Node, name: &str, kind: Kind) -> Result<Node> {
        let thing = match kind {
            Kind::Folder => Thing::Folder(BTreeMap::new()),
            Kind::File(program) => Thing::File(program, Vec::new()),
        };
        self.add(folder, name, thing)
    }

    fn create_link(&mut self, folder: Node, name: &str, target: &str) -> Result<()> {
        self.add(folder, name, Thing::Link(target.into())).map(drop)
    }

    fn write(&mut self, file: Node, offset: u64, data: &[u8]) -> Result<()> {
        self.change()?;
        let Thing::File(_, content) = self.thing(file) else {
            panic!("not a file");
        };
        let end = offset as usize + data.len();
        content.resize(content.len().max(end), 0);
        content[offset as usize..end].copy_from_slice(data);
        Ok(())
    }

    fn read(&mut self, file: Node, most: usize) -> Result<Vec<u8>> {
        let Thing::File(_, content) = self.thing(file) else {
            panic!("not a file");
        };
        assert!(content.len() <= most);
        Ok(content.clone())
    }

    fn make_program(&mut self, file: Node) -> Result<()> {
        self.change()?;
        if let Thing::File(program, _) = self.thing(file) {
            *program = true;
        }
        Ok(())
    }

    fn add_name(&mut self, file: Node, folder: Node, name: &str) -> Result<()> {
        self.change()?;
        self.thing(file);
        assert_eq!(self.folder(folder).insert(name.into(), file), None);
        Ok(())
    }

    fn rename(&mut self, from: Node, name: &str, to: Node, new: &str) -> Result<()> {
        self.change()?;
        let node = self.folder(from).remove(name).expect("something to move");
        assert_eq!(self.folder(to).insert(new.into(), node), None);
        Ok(())
    }

    fn remove(&mut self, folder: Node, name: &str) -> Result<()> {
        self.change()?;
        let node = self
            .folder(folder)
            .remove(name)
            .expect("something to remove");
        if let Thing::Folder(names) = &self.things[&node] {
            assert!(names.is_empty(), "{name} is not empty");
        }
        Ok(())
    }

    fn is_used(&mut self, folder: Node) -> Result<bool> {
        self.thing(folder);
        let mut ahead = vec![folder];
        while let Some(node) = ahead.pop() {
            if self.used == Some(node) {
                return Ok(true);
            }
            if let Thing::Folder(names) = &self.things[&node] {
                ahead.extend(names.values());
            }
        }
        Ok(false)
    }

    fn save(&mut self) -> Result<()> {
        self.change()
    }

    fn free(&mut self) -> Result<u64> {
        Ok(self.free)
    }

    fn make_room(&mut self) -> Result<bool> {
        let part = self.waits.min(SPARE);
        (self.free, self.waits) = (self.free + part, self.waits - part);
        Ok(self.waits > 0)
    }
}

/// Does something with the disk, and gives back what was asked of the server too.
fn with<R>(
    disk: &mut Memory,
    server: Files,
    work: impl FnOnce(&mut Packages<'_, Files, &mut Memory>) -> R,
) -> (R, Vec<String>) {
    let keys = keys();
    let disk_language = disk.language;
    let mut packages = Packages {
        server,
        disk,
        keys: &keys,
        now: NOW,
        spare: SPARE,
        language: disk_language,
    };
    let result = work(&mut packages);
    (result, packages.server.asked)
}

fn install(disk: &mut Memory, id: &str) -> Result<bool> {
    with(disk, Files::default(), |p| p.install(id, &mut |_| ())).0
}

fn remove(disk: &mut Memory, id: &str) -> Result<()> {
    with(disk, Files::default(), |p| p.remove(id)).0
}

fn installed(disk: &mut Memory) -> Vec<String> {
    let found = with(disk, Files::default(), |p| p.installed()).0.unwrap();
    found.into_iter().map(|app| app.id).collect()
}

/// The commit of each, as Flatpak's tools say, and its files as [`Memory::show`] has them.
fn expected(name: &str) -> (String, Vec<String>) {
    let text = fs::read_to_string(fixture().join("expected.txt")).unwrap();
    let mut lines = text.lines().skip_while(|line| !line.starts_with(name));
    let commit = lines.next().unwrap().split_once(' ').unwrap().1;
    let files = lines.take_while(|line| line.contains(" /")).map(|line| {
        let (columns, path) = line.split_once(" /").unwrap();
        let columns: Vec<_> = columns.split_whitespace().collect();
        let path = format!("/{path}").trim_end_matches('/').to_string();
        match (&columns[0][..1], columns[0].ends_with("755")) {
            ("d", _) => format!("d {path}"),
            ("l", _) => format!("l {path}"),
            (_, true) => format!("x {path} {}", columns[3]),
            _ => format!("- {path} {}", columns[3]),
        }
    });
    let mut files: Vec<_> = files.collect();
    files.sort();
    (commit[..16].into(), files)
}

/// The version of [`HELLO`], and its files with those of the part that comes apart.
fn expected_app() -> (String, Vec<String>) {
    let (version, mut files) = expected("app/org.example.Hello");
    let (of_part, part) = expected("runtime/org.example.Hello.Words");
    let kept = format!("/extensions/{WORDS}");
    files.extend([
        "d /extensions".into(),
        format!("d {kept}"),
        format!("d {kept}/{of_part}"),
    ]);
    for line in part {
        let (kind, path) = line.split_once(' ').unwrap();
        match path.strip_prefix("/files") {
            Some("") | None if kind == "d" => {}
            Some(path) => files.push(format!("{kind} /files/share/more/words{path}")),
            None => files.push(format!("{kind} {kept}/{of_part}{path}")),
        }
    }
    files.sort();
    (version, files)
}

fn below(disk: &Memory, place: &str) -> Vec<String> {
    let shown = disk.show().into_iter().filter_map(|line| {
        let (kind, path) = line.split_once(' ')?;
        let rest = path.strip_prefix(place)?;
        (rest.is_empty() || rest.starts_with('/')).then(|| format!("{kind} {rest}"))
    });
    let mut shown: Vec<_> = shown.collect();
    shown.sort();
    shown
}

#[test]
fn an_app_and_its_runtime_come_whole() {
    let mut disk = Memory::new();
    assert_eq!(install(&mut disk, HELLO), Ok(true));
    for ((version, files), place) in [
        (expected_app(), format!("/linux/{HELLO}")),
        (
            expected("runtime/org.example.Platform"),
            format!("/runtimes/{PLATFORM}/1"),
        ),
    ] {
        assert_eq!(below(&disk, &format!("{place}/{version}")), files);
    }
    assert_eq!(installed(&mut disk), [HELLO]);
    assert!(below(&disk, "/.new").is_empty());
    // Again: nothing is fetched but the index.
    let again = with(&mut disk, Files::default(), |p| {
        p.install(HELLO, &mut |_| ())
    });
    assert_eq!(again.0, Ok(false));
    assert_eq!(again.1, ["summary.idx", "summary.idx.sig"]);
}

/// It goes on while files are written, and never back.
#[test]
fn the_progress_goes_from_nothing_to_all() {
    let mut disk = Memory::new();
    let mut shown: Vec<(u64, Vec<u64>)> = Vec::new();
    let installed = with(&mut disk, Files::default(), |p| {
        p.install(HELLO, &mut |progress| match progress {
            Progress::Begins { bytes, .. } => shown.push((bytes, Vec::new())),
            Progress::Done(bytes) => shown.last_mut().unwrap().1.push(bytes),
            _ => {}
        })
    });
    assert_eq!(installed.0, Ok(true));
    assert!(shown.len() >= 2);
    for (all, done) in shown {
        assert!(done.is_sorted(), "{done:?}");
        assert_eq!(done.last(), Some(&all));
        assert!(done.iter().any(|d| (1..all).contains(d)), "{done:?}");
    }
}

#[test]
fn a_runtime_stays_as_long_as_it_is_needed() {
    let mut disk = Memory::new();
    assert_eq!(install(&mut disk, HELLO), Ok(true));
    let mut said = Vec::new();
    let (result, asked) = with(&mut disk, Files::default(), |p| {
        p.install(OTHER, &mut |progress| {
            if let Progress::EndOfLife { why, .. } = progress {
                said.push(why.to_string());
            }
        })
    });
    assert_eq!(result, Ok(true));
    assert_eq!(said, ["Nobody has time"]);
    // The index, and the app itself.
    assert_eq!(asked.len(), 4, "{asked:?}");
    assert_eq!(installed(&mut disk), [HELLO, OTHER]);
    assert_eq!(remove(&mut disk, HELLO), Ok(()));
    assert_eq!(remove(&mut disk, HELLO), Err(Error::NotInstalled));
    assert_eq!(installed(&mut disk), [OTHER]);
    assert_eq!(disk.folder_names("/runtimes"), [PLATFORM]);
    assert_eq!(remove(&mut disk, OTHER), Ok(()));
    assert!(disk.folder_names("/runtimes").is_empty());
    assert!(disk.folder_names("/linux").is_empty());
}

impl Memory {
    fn folder_names(&self, place: &str) -> Vec<String> {
        let lines = below(self, place).into_iter();
        let names = lines.filter_map(|line| line.strip_prefix("d /").map(String::from));
        names.filter(|name| !name.contains('/')).collect()
    }
}

#[test]
fn an_older_version_is_replaced() {
    let mut disk = Memory::new();
    assert_eq!(install(&mut disk, HELLO), Ok(true));
    let (version, _) = expected("app/org.example.Hello");
    let folder = with(&mut disk, Files::default(), |p| {
        p.find_folder(&[APPS], HELLO)
    })
    .0;
    let folder = folder.unwrap().unwrap();
    (&mut disk)
        .rename(folder, &version, folder, "0123456789abcdef")
        .unwrap();
    let outdated = |disk: &mut Memory| {
        // The window learns it without a question to the server.
        let (shelf, asked) = with(disk, Files::default(), |p| p.installed_shelf().unwrap());
        assert!(asked.is_empty());
        let app = toren_shelf::apps(&shelf).next().unwrap();
        assert!(!app.lacks_only_language());
        let bytes = app.outdated();
        let found = with(disk, Files::default(), |p| p.outdated()).0.unwrap();
        assert_eq!(found.is_empty(), bytes.is_none());
        bytes
    };
    let of_app = outdated(&mut disk).unwrap();
    assert!(of_app > 0);
    assert_eq!(install(&mut disk, HELLO), Ok(true));
    assert_eq!(disk.folder_names(&format!("/linux/{HELLO}")), [version]);
    assert_eq!(outdated(&mut disk), None);

    // A newer runtime alone is something newer too.
    let place = [RUNTIMES, PLATFORM];
    let (folder, _) = with(&mut disk, Files::default(), |p| p.find_folder(&place, "1"));
    let folder = folder.unwrap().unwrap();
    let (version, _) = expected("runtime/org.example.Platform");
    (&mut disk)
        .rename(folder, &version, folder, "0123456789abcdef")
        .unwrap();
    assert_ne!(outdated(&mut disk), None);
    assert_eq!(install(&mut disk, HELLO), Ok(true));
    assert_eq!(outdated(&mut disk), None);
}

#[test]
fn a_newer_version_is_fetched_and_never_an_older_one() {
    let newer = || Files {
        is_newer: true,
        ..Files::default()
    };
    let mut disk = Memory::new();
    assert_eq!(install(&mut disk, HELLO), Ok(true));
    assert_eq!(install(&mut disk, OTHER), Ok(true));
    let text = |disk: &mut Memory| {
        let names = disk.folder_names(&format!("/linux/{HELLO}"));
        let [version] = &names[..] else {
            panic!("{names:?}")
        };
        let share = [APPS, HELLO, version, "files", "share"];
        let file = with(disk, newer(), |p| p.find_folder(&share, "text")).0;
        let mut disk = disk;
        disk.read(file.unwrap().unwrap(), 100).unwrap()
    };
    assert_eq!(text(&mut disk), b"Hello, world\n");
    let outdated = with(&mut disk, newer(), |p| p.outdated()).0;
    assert_eq!(outdated, Ok(vec![HELLO.into()]));
    let (updated, asked) = with(&mut disk, newer(), |p| p.install(HELLO, &mut |_| ()));
    assert_eq!(updated, Ok(true));
    // Its runtime is the same, and is not fetched again.
    let deltas = asked.iter().filter(|path| path.ends_with("superblock"));
    // The app and its part, which is in the new version too.
    assert_eq!(deltas.count(), 2);
    assert_eq!(words(disk.show()), ["7"]);
    assert_eq!(text(&mut disk), b"Hello again, world\n");
    assert_eq!(with(&mut disk, newer(), |p| p.outdated()).0, Ok(vec![]));
    assert_eq!(install(&mut disk, HELLO), Err(Error::Old));
}

/// The sizes of the files of the part that comes apart, where the app looks for them.
fn words(shown: Vec<String>) -> Vec<String> {
    let words = shown.iter().filter_map(|line| {
        let (_, rest) = line.split_once("/files/share/more/words/short/list ")?;
        Some(rest.into())
    });
    words.collect()
}

/// Whether the app's folder says that the part is there.
fn has_part(files: &[String]) -> bool {
    let kept = format!("/extensions/{WORDS}/");
    files.iter().any(|line| line.contains(&kept))
}

#[test]
fn a_part_of_an_app_can_be_new_alone() {
    let mut disk = Memory::new();
    assert_eq!(install(&mut disk, HELLO), Ok(true));
    let (app, _) = expected_app();
    let place = [APPS, HELLO, &app, "extensions"];
    let folder = with(&mut disk, Files::default(), |p| {
        p.find_folder(&place, WORDS)
    });
    let folder = folder.0.unwrap().unwrap();
    let (version, _) = expected("runtime/org.example.Hello.Words");
    (&mut disk)
        .rename(folder, &version, folder, "0123456789abcdef")
        .unwrap();
    let shelf = with(&mut disk, Files::default(), |p| p.installed_shelf()).0;
    let shelf = shelf.unwrap();
    assert!(
        toren_shelf::apps(&shelf)
            .next()
            .unwrap()
            .outdated()
            .is_some()
    );
    let (updated, asked) = with(&mut disk, Files::default(), |p| {
        p.install(HELLO, &mut |_| ())
    });
    assert_eq!(updated, Ok(true));
    let deltas = asked.iter().filter(|path| path.ends_with("superblock"));
    assert_eq!(deltas.count(), 1);
    let mut new = Memory::new();
    assert_eq!(install(&mut new, HELLO), Ok(true));
    assert_eq!(disk.show(), new.show());
    assert_eq!(
        with(&mut disk, Files::default(), |p| p.outdated()).0,
        Ok(vec![])
    );
}

/// What the shell writes when the user lets an app draw with the graphics card, or no longer does.
fn let_draw(disk: &mut Memory, id: &str, may: &[u8]) {
    let mut disk = disk;
    let draw = match disk.lookup(0, DRAW).unwrap() {
        Some(draw) => draw,
        None => disk.create(0, DRAW, Kind::Folder).unwrap(),
    };
    let file = match disk.lookup(draw, id).unwrap() {
        Some(file) => file,
        None => disk.create(draw, id, Kind::File(false)).unwrap(),
    };
    disk.write(file, 0, may).unwrap();
}

#[test]
fn what_draws_comes_to_the_apps_that_are_to_have_it() {
    let (version, files) = expected("runtime/org.freedesktop.Platform.GL.default");
    let place = format!("/runtimes/{}/1/{version}", tool::DRIVERS);
    let outdated = |disk: &mut Memory| with(disk, Files::default(), |p| p.outdated()).0.unwrap();
    let mut disk = Memory::new();
    assert_eq!(install(&mut disk, HELLO), Ok(true));
    assert_eq!(install(&mut disk, OTHER), Ok(true));
    assert_eq!(disk.folder_names("/runtimes"), [PLATFORM]);

    let_draw(&mut disk, HELLO, b"1");
    assert_eq!(outdated(&mut disk), [HELLO]);
    let shelf = with(&mut disk, Files::default(), |p| p.installed_shelf()).0;
    let shelf = shelf.unwrap();
    let waits = toren_shelf::apps(&shelf).filter(|app| app.outdated().is_some());
    assert_eq!(waits.count(), 1);
    let (updated, asked) = with(&mut disk, Files::default(), |p| {
        p.install(HELLO, &mut |_| ())
    });
    assert_eq!(updated, Ok(true));
    let deltas = asked.iter().filter(|path| path.ends_with("superblock"));
    assert_eq!(deltas.count(), 1);
    assert_eq!(below(&disk, &place), files);
    assert!(outdated(&mut disk).is_empty());
    assert_eq!(install(&mut disk, HELLO), Ok(false));

    // Another app on the same runtime has the same, and nothing is fetched for it.
    let_draw(&mut disk, OTHER, b"1");
    assert!(outdated(&mut disk).is_empty());
    let_draw(&mut disk, HELLO, b"0");
    assert_eq!(remove(&mut disk, HELLO), Ok(()));
    assert!(below(&disk, &format!("/{DRAW}/{HELLO}")).is_empty());
    assert_eq!(below(&disk, &place), files);
    // With the last that is to have it, it goes.
    let_draw(&mut disk, OTHER, b"0");
    assert_eq!(install(&mut disk, HELLO), Ok(true));
    assert_eq!(disk.folder_names("/runtimes"), [PLATFORM]);

    // An app that is to have it already comes with it.
    assert_eq!(remove(&mut disk, HELLO), Ok(()));
    let_draw(&mut disk, HELLO, b"1");
    assert_eq!(install(&mut disk, HELLO), Ok(true));
    assert_eq!(below(&disk, &place), files);
}

#[test]
fn parts_that_an_app_always_has() {
    let names = |rest: &str| -> Vec<String> {
        let text = format!("[Application]\nname=x\n[Extension org.a.Part]\n{rest}\n[Build]\n");
        let found = extension::extensions(HELLO, Manifest::new(&text));
        found.map(|part| part.name).collect()
    };
    assert_eq!(names("directory=a/b"), ["runtime/org.a.Part/x86_64/stable"]);
    assert_eq!(
        names("directory=a\nversion=26.08\nno-autodownload=false"),
        ["runtime/org.a.Part/x86_64/26.08"]
    );
    for other in [
        "",
        "directory=",
        "directory=/a",
        "directory=a/../../b",
        "directory=a\nversion=../b",
        "directory=a\nno-autodownload=true",
        "directory=a\nsubdirectories=true",
        "directory=a\nadd-ld-path=lib",
        "directory=a\ndownload-if=have-intel-gpu",
    ] {
        assert_eq!(names(other), [""; 0], "{other}");
    }
}

/// Who has started an app keeps its files until it ends, whatever happens to the app meanwhile.
#[test]
fn an_app_that_runs_keeps_its_files() {
    let mut disk = Memory::new();
    assert_eq!(install(&mut disk, HELLO), Ok(true));
    let (version, files) = expected_app();
    let place = [APPS, HELLO];
    let (app, _) = with(&mut disk, Files::default(), |p| {
        p.find_folder(&place, &version)
    });
    let app = app.unwrap().unwrap();
    disk.used = (&mut disk).lookup(app, "files").unwrap();

    assert_eq!(remove(&mut disk, HELLO), Ok(()));
    assert!(installed(&mut disk).is_empty());
    let kept = format!("/.old/0/{version}");
    assert_eq!(below(&disk, &kept), files);
    // Its runtime has nobody. Something else can come and go.
    assert_eq!(install(&mut disk, HELLO), Ok(true));
    assert_eq!(remove(&mut disk, HELLO), Ok(()));
    assert_eq!(below(&disk, &kept), files);

    disk.used = None;
    with(&mut disk, Files::default(), |p| p.clean()).0.unwrap();
    assert!(below(&disk, "/.old").is_empty());
}

/// Whatever is interrupted, a folder at an app's place is whole, and the next command goes well.
#[test]
fn the_disk_can_fail_at_any_moment() {
    let mut whole = Memory::new();
    assert_eq!(install(&mut whole, HELLO), Ok(true));
    let (version, files) = expected_app();
    let place = format!("/linux/{HELLO}/{version}");
    let mut failures = 0;
    for changes in 0.. {
        let mut disk = Memory::new();
        disk.changes = Some(changes);
        let result = install(&mut disk, HELLO);
        let there = below(&disk, &place);
        // The app is whole. Its part is too, or is not said to be there.
        let has_app = there.iter().any(|line| line.contains("/files/bin/hello"));
        assert!(there.is_empty() || has_app, "after {changes}: {there:?}");
        assert_eq!(there == files, has_part(&there), "after {changes}");
        disk.changes = None;
        disk.known.clear();
        let _ = install(&mut disk, HELLO).unwrap();
        assert_eq!(disk.show(), whole.show(), "after {changes}");
        if result.is_ok() {
            break;
        }
        failures += 1;
    }
    assert!(failures > 30, "{failures}");
    for changes in 0.. {
        let mut disk = Memory::new();
        assert_eq!(install(&mut disk, HELLO), Ok(true));
        disk.changes = Some(changes);
        let result = remove(&mut disk, HELLO);
        let there = below(&disk, &place);
        assert!(there.is_empty() || there == files, "after {changes}");
        disk.changes = None;
        let again = remove(&mut disk, HELLO);
        assert!(matches!(again, Ok(()) | Err(Error::NotInstalled)));
        if result.is_ok() {
            break;
        }
    }
}

#[test]
fn the_server_can_hang_up_at_any_file() {
    for ends in 0.. {
        let mut disk = Memory::new();
        let server = Files {
            ends: Some(ends),
            ..Files::default()
        };
        let (result, _) = with(&mut disk, server, |p| p.install(HELLO, &mut |_| ()));
        if result.is_ok() {
            assert!(ends > 5);
            break;
        }
        assert_eq!(result, Err(Error::Server(1)));
        let outdated = with(&mut disk, Files::default(), |p| p.outdated()).0;
        let there = installed(&mut disk);
        // Whole, but for its part.
        assert_eq!(outdated, Ok(there.clone()));
        assert!(there.is_empty() || words(disk.show()).is_empty());
        assert_eq!(install(&mut disk, HELLO), Ok(true));
    }
}

/// Every file that an installation asks for after the lists.
fn fetched(asked: Vec<String>) -> Vec<String> {
    let is_list = |path: &String| path.starts_with("summary");
    asked.into_iter().filter(|path| !is_list(path)).collect()
}

/// Nothing that came whole is fetched again, except the file that says what there is.
#[test]
fn an_attempt_goes_on_where_the_last_one_ended() {
    let mut whole = Memory::new();
    let (_, all) = with(&mut whole, Files::default(), |p| {
        p.install(HELLO, &mut |_| ()).unwrap()
    });
    let all = fetched(all);
    let mut kept = 0;
    for ends in 0.. {
        let mut disk = Memory::new();
        let server = Files {
            ends: Some(ends),
            ..Files::default()
        };
        let (result, before) = with(&mut disk, server, |p| p.install(HELLO, &mut |_| ()));
        if result.is_ok() {
            break;
        }
        // The service does this after each failure.
        with(&mut disk, Files::default(), |p| p.clean()).0.unwrap();
        let (result, after) = with(&mut disk, Files::default(), |p| {
            p.install(HELLO, &mut |_| ())
        });
        assert_eq!(result, Ok(true));
        let (before, after) = (fetched(before), fetched(after));
        for path in &all {
            let times = before.iter().chain(&after).filter(|p| *p == path).count();
            assert!(
                times == 1 || times == 2 && path.ends_with("superblock"),
                "{path} after {ends}"
            );
        }
        kept += usize::from(before.len() + after.len() > all.len());
        assert_eq!(disk.show(), whole.show(), "after {ends}");
    }
    assert!(kept > 1, "{kept}");
}

/// What an interrupted attempt left, and the files that it had asked for.
fn interrupted() -> (Memory, Vec<String>) {
    let (_, all) = with(&mut Memory::new(), Files::default(), |p| {
        p.install(HELLO, &mut |_| ()).unwrap()
    });
    for ends in (0..all.len()).rev() {
        let mut disk = Memory::new();
        let server = Files {
            ends: Some(ends),
            ..Files::default()
        };
        let (result, asked) = with(&mut disk, server, |p| p.install(HELLO, &mut |_| ()));
        assert_eq!(result, Err(Error::Server(1)));
        if below(&disk, "/.new").iter().any(|l| l.ends_with("/came")) {
            return (disk, asked);
        }
    }
    panic!("nothing was kept");
}

#[test]
fn what_came_stays_three_days() {
    let day = 24 * 60 * 60;
    for (now, stays) in [
        (NOW + 2 * day, true),
        (0, true),
        (NOW + 4 * day, false),
        (NOW - 1, false),
    ] {
        let (mut disk, _) = interrupted();
        let cleaned = with(&mut disk, Files::default(), |p| {
            p.now = now;
            p.clean()
        });
        cleaned.0.unwrap();
        assert_eq!(!below(&disk, "/.new").is_empty(), stays, "{now}");
    }
    // At once if the user does not want it, or if something needs the room.
    let (mut disk, _) = interrupted();
    with(&mut disk, Files::default(), |p| p.forget()).0.unwrap();
    assert!(below(&disk, "/.new").is_empty());
    let (mut disk, _) = interrupted();
    disk.free = 0;
    let result = install(&mut disk, HELLO);
    assert!(matches!(result, Err(Error::NoSpace(1..))));
    assert!(below(&disk, "/.new").is_empty());
}

/// Another app can be installed in between. It goes on with what came of the runtime that they share.
#[test]
fn what_came_is_for_every_app() {
    let (mut disk, before) = interrupted();
    let (result, after) = with(&mut disk, Files::default(), |p| {
        p.install(OTHER, &mut |_| ())
    });
    assert_eq!(result, Ok(true));
    assert!(below(&disk, "/.new").is_empty());
    for path in fetched(after) {
        let is_new = path.ends_with("superblock") || !before.contains(&path);
        assert!(is_new, "{path}");
    }

    // What came of something that it does not need stays.
    let (mut disk, _) = interrupted();
    let new = (&mut disk).lookup(0, ".new").unwrap().unwrap();
    let name = (&mut disk).list(new).unwrap().remove(0).0;
    (&mut disk).rename(new, &name, new, "0123").unwrap();
    let left = below(&disk, "/.new");
    assert_eq!(install(&mut disk, OTHER), Ok(true));
    assert_eq!(below(&disk, "/.new"), left);
}

/// A record or a file that is not what it was is not gone on with.
#[test]
fn what_came_is_used_only_if_it_is_whole() {
    let mut whole = Memory::new();
    assert_eq!(install(&mut whole, HELLO), Ok(true));
    let (disk, _) = interrupted();
    let files: Vec<_> = below(&disk, "/.new")
        .into_iter()
        .filter(|line| !line.starts_with('d'))
        .map(|line| line.split(' ').nth(1).unwrap().to_string())
        .collect();
    assert!(files.len() > 1, "{files:?}");
    for file in files {
        for is_gone in [false, true] {
            let (mut disk, _) = interrupted();
            let (place, name) = file.rsplit_once('/').unwrap();
            let mut folder = (&mut disk).lookup(0, ".new").unwrap().unwrap();
            for part in place.split('/').skip(1) {
                folder = (&mut disk).lookup(folder, part).unwrap().unwrap();
            }
            if is_gone {
                (&mut disk).remove(folder, name).unwrap();
            } else if place.ends_with("/came") {
                let record = (&mut disk).lookup(folder, name).unwrap().unwrap();
                let Thing::File(_, data) = disk.thing(record) else {
                    panic!("not a file");
                };
                let middle = data.len() / 2;
                data[middle] ^= 4;
            } else {
                continue;
            }
            assert_eq!(install(&mut disk, HELLO), Ok(true), "{file}");
            assert_eq!(disk.show(), whole.show(), "{file}");
        }
    }
}

#[test]
fn nothing_that_was_changed_is_installed() {
    let (_, asked) = with(&mut Memory::new(), Files::default(), |p| {
        p.install(HELLO, &mut |_| ()).unwrap()
    });
    for path in asked {
        let mut data = fs::read(fixture().join("repository").join(&path)).unwrap();
        let middle = data.len() / 2;
        data[middle] ^= 4;
        let server = Files {
            instead: BTreeMap::from([(path.clone(), data)]),
            ..Files::default()
        };
        let mut disk = Memory::new();
        let (result, _) = with(&mut disk, server, |p| p.install(HELLO, &mut |_| ()));
        assert!(
            matches!(result, Err(Error::Repository(_))),
            "{path}: {result:?}"
        );
        // The app is whole without the part that comes last.
        let has_part = !words(disk.show()).is_empty();
        assert!(installed(&mut disk).is_empty() || !has_part, "{path}");
    }
}

/// The server can have packed a file again after it made the delta, which has the old size.
#[test]
fn a_file_that_is_packed_longer_than_the_delta_says_is_installed() {
    let mut disk = Memory::new();
    let (result, asked) = with(&mut disk, Files::default(), |p| {
        p.install(HELLO, &mut |_| ())
    });
    assert_eq!(result, Ok(true));
    let loose: Vec<_> = asked.iter().filter(|p| p.ends_with(".filez")).collect();
    assert!(!loose.is_empty());
    let longer = |path: &String| {
        let mut data = fs::read(fixture().join("repository").join(path)).unwrap();
        let header = u32::from_be_bytes(*data.first_chunk().unwrap()) as usize + 8;
        // Blocks with nothing in them, which is allowed, and not the last.
        let empty = [0, 0, 0, 0xff, 0xff].repeat(40);
        data.splice(header..header, empty);
        (path.clone(), data)
    };
    let server = Files {
        instead: loose.into_iter().map(longer).collect(),
        ..Files::default()
    };
    let mut other = Memory::new();
    let (result, _) = with(&mut other, server, |p| p.install(HELLO, &mut |_| ()));
    assert_eq!(result, Ok(true));
    assert_eq!(other.show(), disk.show());
}

#[test]
fn an_older_index_is_refused() {
    let mut disk = Memory::new();
    assert_eq!(install(&mut disk, HELLO), Ok(true));
    let file = (&mut disk).lookup(0, INDEX).unwrap().unwrap();
    (&mut disk)
        .write(file, 0, &(NOW - 1).to_le_bytes())
        .unwrap();
    assert_eq!(install(&mut disk, HELLO), Err(Error::Old));
}

/// [`Files`] checks that what is said comes next.
#[test]
fn the_server_hears_what_comes_next() {
    let (mut disk, keys) = (Memory::new(), keys());
    let mut packages = Packages {
        server: Files::default(),
        disk: &mut disk,
        keys: &keys,
        now: NOW,
        spare: SPARE,
        language: "en",
    };
    assert_eq!(packages.install(HELLO, &mut |_| ()), Ok(true));
    let Files { asked, said, .. } = packages.server;
    let loose = asked.iter().filter(|p| p.ends_with(".filez")).count();
    assert!(loose > 0 && said >= loose, "{said} of {asked:?}");
}

#[test]
fn a_full_disk_is_seen_before() {
    let mut disk = Memory::new();
    disk.free = SPARE;
    let (result, asked) = with(&mut disk, Files::default(), |p| {
        p.install(HELLO, &mut |_| ())
    });
    assert!(matches!(result, Err(Error::NoSpace(1..))));
    assert_eq!(asked.len(), 3);
}

/// Another app was removed a moment ago.
#[test]
fn room_that_was_just_given_back_is_used() {
    for (waits, fits) in [(SPARE / 1024, false), (3 * SPARE, true)] {
        let mut disk = Memory::new();
        (disk.free, disk.waits) = (0, waits);
        let result = install(&mut disk, HELLO);
        assert_eq!(result.is_ok(), fits, "{result:?}");
        assert_eq!(matches!(result, Err(Error::NoSpace(1..))), !fits);
    }
}

#[test]
fn unknown_names() {
    let mut disk = Memory::new();
    for id in [
        "org.example.Nothing",
        "",
        "..",
        "../linux",
        ".new",
        PLATFORM,
    ] {
        assert_eq!(install(&mut disk, id), Err(Error::Unknown), "{id}");
        assert_eq!(remove(&mut disk, id), Err(Error::NotInstalled), "{id}");
    }
}

fn find(disk: &mut Memory, text: &str) -> (Vec<(String, bool, bool)>, usize) {
    let (shelf, asked) = with(disk, Files::default(), |p| p.shelf());
    let shelf = shelf.unwrap();
    let found = toren_shelf::find(toren_shelf::apps(&shelf), text, "sv").into_iter();
    let found = found.map(|app| (app.id.into(), app.is_verified(), app.over().is_some()));
    (found.collect(), asked.len())
}

#[test]
fn a_list_says_who_is_known() {
    let mut disk = Memory::new();
    let both = [(HELLO.into(), true, false), (OTHER.into(), false, true)];
    assert_eq!(find(&mut disk, "EXAMPLE"), (both.to_vec(), 7));
    // Everything is on the disk now.
    assert_eq!(find(&mut disk, "hello"), (both[..1].to_vec(), 2));
    assert_eq!(find(&mut disk, "Platform"), (Vec::new(), 2));
    // One that was not written whole is fetched again.
    for (name, files) in [(".list-", 3), (".catalogue-", 5)] {
        let names = (&mut disk).list(0).unwrap().into_iter();
        let mut names = names.map(|n| n.0).filter(|n| n.starts_with(name));
        let name = names.next().unwrap();
        assert_eq!(names.next(), None);
        let file = (&mut disk).lookup(0, &name).unwrap().unwrap();
        (&mut disk).write(file, 20, &[0; 20]).unwrap();
        assert_eq!(find(&mut disk, ""), (both.to_vec(), files));
    }
}

#[test]
fn an_app_says_what_it_needs() {
    let mut disk = Memory::new();
    let shelf = with(&mut disk, Files::default(), |p| p.shelf()).0.unwrap();
    let apps: Vec<_> = toren_shelf::apps(&shelf).collect();
    let [hello, other] = apps[..] else {
        panic!("{shelf}");
    };
    assert_eq!(hello.name("sv"), Some("Hälsaren"));
    assert_eq!(hello.publisher(), Some(("example.org", None)));
    assert_eq!(other.name("sv"), None);
    assert_eq!(other.over(), Some("Nobody has time"));
    for app in apps {
        let asked = Wish::ALL.into_iter().filter(|wish| app.asks(*wish));
        assert!(asked.eq([Wish::Network, Wish::Files]));
        assert!(app.size() > 3000 && app.download() > 1000);
        let (name, size, download) = app.runtime().unwrap();
        assert_eq!(name, "org.example.Platform/x86_64/1");
        assert!(size > 3_000_000 && download > 1000);
    }
}

#[test]
fn the_shelf_is_kept() {
    let mut disk = Memory::new();
    let quiet = |disk: &mut Memory| {
        let (kept, asked) = with(disk, Files::default(), |p| p.kept_shelf());
        assert!(asked.is_empty());
        kept.unwrap()
    };
    assert_eq!(quiet(&mut disk), None);
    for _ in 0..2 {
        let shelf = with(&mut disk, Files::default(), |p| p.shelf()).0;
        assert_eq!(quiet(&mut disk), Some((NOW, shelf.unwrap())));
    }
    let file = (&mut disk).lookup(0, ".shelf-2").unwrap().unwrap();
    (&mut disk).write(file, 40, b"x").unwrap();
    assert_eq!(quiet(&mut disk), None);
}

#[test]
fn installed_apps_are_a_shelf_too() {
    let mut disk = Memory::new();
    assert_eq!(install(&mut disk, HELLO), Ok(true));
    let shelf = with(&mut disk, Files::default(), |p| p.installed_shelf());
    let shelf = shelf.0.unwrap();
    let app = toren_shelf::apps(&shelf).next().unwrap();
    assert_eq!(app.id, HELLO);
    assert_eq!(app.version(), Some(&*expected("app/org.example.Hello").0));
    let runtime = app.runtime().map(|(name, ..)| name);
    assert_eq!(runtime, Some("org.example.Platform/x86_64/1"));
}

#[test]
fn wishes_are_what_matters_to_the_user() {
    for (manifest, wanted) in [
        ("shared=network;ipc;", &[Wish::Network][..]),
        ("sockets=x11;pulseaudio;", &[Wish::X11]),
        ("sockets=fallback-x11;wayland;x11;", &[]),
        ("devices=dri;", &[]),
        ("devices=dri;all;", &[Wish::Devices]),
        (
            "filesystems=xdg-config/kdeglobals:ro;xdg-run/pipewire-0;/tmp;!home;",
            &[],
        ),
        ("filesystems=/tmp;xdg-download:ro;", &[Wish::Files]),
        ("filesystems=~/Games;", &[Wish::Files]),
        (
            "\n[System Bus Policy]\norg.freedesktop.UPower=talk",
            &[Wish::SystemBus],
        ),
        ("sockets=system-bus;", &[Wish::SystemBus]),
    ] {
        let text = format!("[Context]\n{manifest}\n");
        assert!(
            shelf::wishes(Manifest::new(&text)).eq(wanted.iter().copied()),
            "{manifest}"
        );
    }
}

#[test]
fn a_changed_catalogue_is_refused() {
    let (_, asked) = with(&mut Memory::new(), Files::default(), |p| {
        p.shelf().map(drop)
    });
    for path in asked {
        let mut data = fs::read(fixture().join("repository").join(&path)).unwrap();
        let middle = data.len() / 2;
        data[middle] ^= 4;
        let server = Files {
            instead: BTreeMap::from([(path.clone(), data)]),
            ..Files::default()
        };
        let mut disk = Memory::new();
        let (result, _) = with(&mut disk, server, |p| p.shelf().map(drop));
        assert!(
            matches!(result, Err(Error::Repository(_))),
            "{path}: {result:?}"
        );
    }
}

/// The app's picture in what [`Packages::icons`] gives.
fn picture<'a>(file: &'a [u8], id: &str) -> Option<&'a [u8]> {
    let end = icons::FRONT + icons::head(file)?;
    let all = icons::icons(&file[icons::FRONT..end], file.len())?;
    Some(&file[icons::icon(&all, id)?.place.clone()])
}

const PNG: &[u8] = b"\x89PNG";

#[test]
fn pictures_come_from_the_delta_or_alone_and_are_kept() {
    let mut files = Vec::new();
    for (few, asks) in [(0, "deltas/"), (1, "objects/")] {
        let mut disk = Memory::new();
        // Which pictures there are is in the catalogue.
        let (none, asked) = with(&mut disk, Files::default(), |p| p.icons(&mut |_, _| ()));
        assert!(none == Ok(None) && asked.is_empty());
        with(&mut disk, Files::default(), |p| p.shelf()).0.unwrap();
        let (icons, asked) = with(&mut disk, Files::default(), |p| {
            p.fetch_icons(few, &mut |done, of| assert!(done <= of))
        });
        let icons = icons.unwrap().unwrap();
        // The commit, three folders, and then the picture.
        assert!(asked[4..].iter().all(|path| path.starts_with(asks)));
        assert!(asked.len() > 4, "{asked:?}");
        assert!(picture(&icons, HELLO).unwrap().starts_with(PNG));
        assert_eq!(picture(&icons, OTHER), None);

        let (kept, asked) = with(&mut disk, Files::default(), |p| {
            assert_eq!(p.icons(&mut |_, _| ()), Ok(None));
            assert_eq!(p.has_all_icons(), Ok(true));
            p.kept_icons().unwrap()
        });
        assert!(asked.is_empty());
        assert_eq!(kept.as_ref(), Some(&icons));
        files.push(icons);

        // One that was not written whole is no file.
        let names = (&mut disk).list(0).unwrap();
        let (name, _) = names
            .iter()
            .find(|(n, _)| n.starts_with(".icons-"))
            .unwrap();
        let file = (&mut disk).lookup(0, name).unwrap().unwrap();
        (&mut disk).write(file, 20, b"?").unwrap();
        let (kept, _) = with(&mut disk, Files::default(), |p| p.kept_icons());
        assert_eq!(kept, Ok(None));
        let again = with(&mut disk, Files::default(), |p| p.icons(&mut |_, _| ()));
        assert_eq!(again.0, Ok(Some(files[0].clone())));
    }
    assert_eq!(files[0], files[1]);
}

#[test]
fn a_picture_that_does_not_come_is_asked_for_again() {
    let mut disk = Memory::new();
    with(&mut disk, Files::default(), |p| p.shelf()).0.unwrap();
    let (_, asked) = with(&mut disk, Files::default(), |p| {
        let commit = p.catalogue_kept().unwrap().unwrap();
        p.wanted(&commit).unwrap()
    });
    for instead in [None, Some(b"wrong".to_vec())] {
        let server = Files {
            ends: instead.is_none().then_some(asked.len()),
            instead: BTreeMap::from_iter(instead.map(|data| {
                let picture = "objects/86/ad2859b37ad42ee2ab44e143cbd6f6682abc3e5798288740f747a8cc88617b.filez";
                (picture.into(), data)
            })),
            ..Files::default()
        };
        let (icons, _) = with(&mut disk, server, |p| p.icons(&mut |_, _| ()));
        assert_eq!(icons, Ok(None));
    }
    let (icons, _) = with(&mut disk, Files::default(), |p| p.icons(&mut |_, _| ()));
    assert!(picture(&icons.unwrap().unwrap(), HELLO).is_some());
}

/// What is in the user's language, with where it is.
fn translations(disk: &Memory) -> Vec<String> {
    let shown = disk.show().into_iter().filter(|line| line.starts_with('-'));
    let found = shown.filter_map(|line| {
        let (place, file) = line.split_once("/files/share/runtime/locale/")?;
        let what = place.strip_prefix("- /")?.split('/').nth(1)?;
        Some(format!("{what} {file}"))
    });
    found.collect()
}

const SWEDISH: [&str; 4] = [
    "org.example.Hello sv/share/sv/LC_MESSAGES/hello.mo 31",
    "org.example.Platform sv/lib/sv_SE.utf8/LC_PAPER 5",
    "org.example.Platform sv/lib/sv_SE.utf8/LC_TIME 5",
    "org.example.Platform sv/share/sv/LC_MESSAGES/hello.mo 34",
];

#[test]
fn an_app_comes_in_the_language_of_the_user() {
    let mut disk = Memory::new();
    disk.language = "sv";
    assert_eq!(install(&mut disk, HELLO), Ok(true));
    assert_eq!(translations(&disk), SWEDISH);
    assert!(below(&disk, "/.new").is_empty());
    let (again, asked) = with(&mut disk, Files::default(), |p| {
        p.install(HELLO, &mut |_| ())
    });
    assert_eq!((again, asked.len()), (Ok(false), 2));

    // One that says that it has translations, which the server does not have, is not for ever something to update.
    assert_eq!(install(&mut disk, OTHER), Ok(true));
    assert_eq!(translations(&disk), SWEDISH);
    assert_eq!(
        with(&mut disk, Files::default(), |p| p.outdated()).0,
        Ok(vec![])
    );
}

#[test]
fn another_language_is_something_to_update() {
    let mut disk = Memory::new();
    assert_eq!(install(&mut disk, HELLO), Ok(true));
    assert_eq!(translations(&disk), [""; 0]);
    // Of those, there is none.
    for language in ["en", "fr"] {
        disk.language = language;
        assert_eq!(
            with(&mut disk, Files::default(), |p| p.outdated()).0,
            Ok(vec![])
        );
        assert_eq!(install(&mut disk, HELLO), Ok(false));
    }
    disk.language = "sv";
    let shelf = with(&mut disk, Files::default(), |p| p.installed_shelf()).0;
    let shelf = shelf.unwrap();
    let app = toren_shelf::apps(&shelf).next().unwrap();
    let bytes = app.outdated();
    assert!(app.lacks_only_language());
    assert!(
        bytes.is_some_and(|bytes| (1..100_000).contains(&bytes)),
        "{bytes:?}"
    );
    assert_eq!(
        with(&mut disk, Files::default(), |p| p.outdated()).0,
        Ok(vec![HELLO.into()])
    );
    assert_eq!(install(&mut disk, HELLO), Ok(true));
    assert_eq!(translations(&disk), SWEDISH);
    assert_eq!(
        with(&mut disk, Files::default(), |p| p.outdated()).0,
        Ok(vec![])
    );
}

#[test]
fn the_disk_can_fail_when_a_language_comes() {
    let new = || {
        let mut disk = Memory::new();
        assert_eq!(install(&mut disk, HELLO), Ok(true));
        disk.language = "sv";
        disk
    };
    let mut whole = new();
    assert_eq!(install(&mut whole, HELLO), Ok(true));
    for changes in 0.. {
        let mut disk = new();
        disk.changes = Some(changes);
        let result = install(&mut disk, HELLO);
        // Each of the two has all of it or nothing.
        let there = translations(&disk);
        let good = there.is_empty() || there == SWEDISH[..1] || there == SWEDISH;
        assert!(good, "after {changes}: {there:?}");
        disk.changes = None;
        disk.known.clear();
        let _ = install(&mut disk, HELLO).unwrap();
        assert_eq!(disk.show(), whole.show(), "after {changes}");
        if result.is_ok() {
            assert!(changes > 20, "{changes}");
            break;
        }
    }
}

/// The app is whole without it, so it stays, and the rest comes the next time.
#[test]
fn a_language_that_does_not_come_is_asked_for_again() {
    let mut disk = Memory::new();
    disk.language = "sv";
    let (_, asked) = with(
        &mut Memory {
            language: "sv",
            ..Memory::new()
        },
        Files::default(),
        |p| p.install(HELLO, &mut |_| ()),
    );
    let (last, first) = asked.split_last().unwrap();
    let wrong = Files {
        instead: [(
            last.clone(),
            fs::read(fixture().join("repository").join(&first[0])).unwrap(),
        )]
        .into(),
        ..Files::default()
    };
    assert!(
        with(&mut disk, wrong, |p| p.install(HELLO, &mut |_| ()))
            .0
            .is_err()
    );
    assert_eq!(installed(&mut disk), [HELLO]);
    assert_eq!(translations(&disk), SWEDISH[..1]);
    assert_eq!(install(&mut disk, HELLO), Ok(true));
    assert_eq!(translations(&disk), SWEDISH);
}

#[test]
fn what_is_wanted_stays_until_it_came() {
    let mut disk = Memory::new();
    let offline = |disk: &mut Memory| {
        let all = with(disk, Files::default(), |p| p.still_wanted());
        let ids = all.0.unwrap().into_iter().map(|(id, language)| {
            assert_eq!(language, "sv");
            id
        });
        ids.collect::<Vec<_>>()
    };
    assert!(offline(&mut disk).is_empty());
    for id in [
        "org.example.Editor",
        "org.example.Browser",
        "org.example.Editor",
    ] {
        let (wants, _) = with(&mut disk, Files::default(), |p| {
            p.language = "sv";
            p.want(id)
        });
        wants.unwrap();
    }
    // Neither cleaning nor another app takes them away.
    with(&mut disk, Files::default(), |p| p.clean()).0.unwrap();
    assert!(installed(&mut disk).is_empty());
    assert_eq!(
        offline(&mut disk),
        ["org.example.Browser", "org.example.Editor"]
    );
    let (done, asked) = with(&mut disk, Files::default(), |p| {
        p.not_wanted("org.example.Editor")
    });
    done.unwrap();
    assert!(asked.is_empty(), "the server is not asked: {asked:?}");
    assert_eq!(offline(&mut disk), ["org.example.Browser"]);
}
