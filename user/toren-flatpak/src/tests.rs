// SPDX-License-Identifier: MIT OR Apache-2.0
//! Against a repository that Flatpak's own tools made (`tests/make-repository.sh`).

use super::*;
use crate::delta::{Delta, Object};
use crate::tree::{Entry, walk};
use crate::variant::Value;
use proptest::prelude::*;
use std::collections::BTreeMap;
use std::fmt::Write;
use std::path::PathBuf;
use toren_shelf::Block;

const HELLO: &str = "app/org.example.Hello/x86_64/stable";
const WORDS: &str = "runtime/org.example.Hello.Words/x86_64/stable";
const DRIVERS: &str = "runtime/org.freedesktop.Platform.GL.default/x86_64/1";
const OTHER: &str = "app/org.example.Other/x86_64/stable";
const PLATFORM: &str = "runtime/org.example.Platform/x86_64/1";
/// After the signatures were made.
const NOW: u64 = 1_900_000_000;

fn tests() -> PathBuf {
    [env!("CARGO_MANIFEST_DIR"), "tests"].iter().collect()
}

fn fetch(path: &str) -> Vec<u8> {
    let path = tests().join("repository").join(path);
    std::fs::read(&path).unwrap_or_else(|e| panic!("{}: {e}", path.display()))
}

fn keys() -> Keys {
    Keys::parse(&std::fs::read(tests().join("key.gpg")).unwrap()).unwrap()
}

/// The checksum of a list and the list, from the signature on.
fn list(name: &str) -> (Checksum, Vec<u8>) {
    let index = fetch(path::INDEX);
    let signed = keys().check(&index, &fetch(path::INDEX_SIGNATURE), NOW);
    let index = Index::parse(signed.unwrap().0).unwrap();
    let checksum = index.list(name).unwrap().unwrap();
    (checksum, unpack(&fetch(&path::list(&checksum))).unwrap())
}

fn commit_of(name: &str) -> Checksum {
    let (checksum, list) = list("x86_64");
    let list = Summary::parse(&checksum, &list).unwrap();
    list.find(name).unwrap().unwrap().commit
}

#[derive(Default)]
struct Store {
    metadata: BTreeMap<Checksum, Vec<u8>>,
    /// Executable, where a link leads, the content.
    files: BTreeMap<Checksum, (bool, Option<String>, Vec<u8>)>,
}

impl Store {
    fn fetch(name: &str) -> (Checksum, Store) {
        let commit = commit_of(name);
        let mut store = Store::default();
        let first = fetch(&path::delta(&commit));
        let delta = Delta::parse(&commit, &first).unwrap();
        for (i, part) in delta.parts.iter().enumerate() {
            let path = path::part(&commit, i);
            let data = delta.enclosed(&path).unwrap();
            let data = data.map_or_else(|| fetch(&path), |d| d.to_vec());
            assert_eq!(part.size, data.len() as u64);
            part.open(&data, |checksum, object| {
                store.put(checksum, object);
                Ok(())
            })
            .unwrap();
        }
        for file in &delta.loose {
            let data = fetch(&path::loose(&file.checksum));
            assert_eq!(file.size, data.len() as u64);
            let (info, content) = open_loose(file.checksum, &data, 1000).unwrap();
            assert_eq!(file.unpacked, content.len() as u64);
            store.files.insert(file.checksum, (info, None, content));
        }
        store.metadata.insert(commit, delta.commit.to_vec());
        (commit, store)
    }

    fn put(&mut self, checksum: Checksum, object: Object<'_>) {
        match object {
            Object::File(info, content) => {
                let link = info.link.map(String::from);
                let file = (info.is_executable, link, content.to_vec());
                self.files.insert(checksum, file);
            }
            Object::Metadata(_, data) => {
                self.metadata.insert(checksum, data.to_vec());
            }
        }
    }
}

fn open_loose(checksum: Checksum, data: &[u8], piece: usize) -> Result<(bool, Vec<u8>)> {
    let mut file = LooseFile::new(checksum);
    let mut content = Vec::new();
    for piece in data.chunks(piece) {
        file.push(piece, |out| {
            content.extend_from_slice(out);
            Ok(())
        })?;
    }
    let info = file.finish()?;
    assert_eq!(info.link, None);
    Ok((info.is_executable, content))
}

/// All files of all of them, as `ostree ls` shows them, without what we do not read: owners and folders' checksums.
#[test]
fn everything_is_as_the_tools_see_it() {
    let mut ours = Vec::new();
    for name in [PLATFORM, HELLO, OTHER, WORDS, DRIVERS] {
        let (checksum, store) = Store::fetch(name);
        ours.push(format!("{name} {checksum}"));
        let commit = Commit::parse(&checksum, &store.metadata[&checksum]).unwrap();
        assert!(commit.is_for(name).unwrap());
        assert_eq!(commit.time, 1_798_200_000);
        ours.push("d 0 /".into());
        let folder = |c: &Checksum| store.metadata.get(c).map(Vec::as_slice);
        walk(&commit.root, folder, |path, entry| {
            let mut line = String::new();
            match entry {
                Entry::Folder(_) => write!(line, "d 0 /{path}").unwrap(),
                Entry::File(checksum) => {
                    let (is_executable, link, content) = &store.files[&checksum];
                    let kind = match (link, is_executable) {
                        (Some(_), _) => 'l',
                        (None, true) => 'x',
                        (None, false) => '-',
                    };
                    write!(line, "{kind} {} {checksum} /{path}", content.len()).unwrap();
                    if let Some(link) = link {
                        write!(line, " -> {link}").unwrap();
                    }
                }
            }
            ours.push(line);
            Ok(())
        })
        .unwrap();
    }
    let expected = std::fs::read_to_string(tests().join("expected.txt")).unwrap();
    let mut theirs: Vec<_> = expected.lines().map(simple).collect();
    ours.sort();
    theirs.sort();
    assert_eq!(ours, theirs);
}

/// `-00755 0 0     21 <checksum> /files/bin/hello` as this file writes it.
fn simple(line: &str) -> String {
    let Some((columns, path)) = line.split_once(" /") else {
        return line.into();
    };
    let columns: Vec<_> = columns.split_whitespace().collect();
    let [mode, _, _, size, checksum, ..] = columns[..] else {
        panic!("{line}");
    };
    match (&mode[..1], mode.ends_with("755")) {
        ("d", _) => format!("d 0 /{path}"),
        ("l", _) => format!("l {size} {checksum} /{path}"),
        (_, true) => format!("x {size} {checksum} /{path}"),
        _ => format!("- {size} {checksum} /{path}"),
    }
}

#[test]
fn lists_say_what_there_is() {
    let (checksum, data) = list("x86_64");
    let list = Summary::parse(&checksum, &data).unwrap();
    let apps: Vec<_> = list.apps().unwrap().map(Result::unwrap).collect();
    let named = |name: &str| *apps.iter().find(|a| a.name == name).unwrap();
    assert!(apps.iter().any(|a| a.name == "appstream2/x86_64"));
    assert_eq!(named(OTHER).end_of_life, Some("Nobody has time"));
    let hello = named(HELLO);
    assert_eq!(hello.end_of_life, None);
    assert!(hello.installed > 0 && hello.download > 0);
    let manifest = Manifest::new(hello.manifest);
    assert_eq!(manifest.id(), Some("org.example.Hello"));
    assert_eq!(manifest.runtime(), Some("org.example.Platform/x86_64/1"));
    assert_eq!(manifest.command(), Some("hello"));
    let shared: Vec<_> = manifest.list("Context", "shared").collect();
    assert_eq!(shared, ["network", "ipc"]);
    assert_eq!(manifest.list("Context", "devices").count(), 0);
    assert_eq!(manifest.get("Application", "shared"), None);

    let (checksum, data) = self::list("verified-x86_64");
    let verified = Summary::parse(&checksum, &data).unwrap();
    assert!(verified.find(HELLO).unwrap().is_some());
    assert!(verified.find(OTHER).unwrap().is_none());
}

#[test]
fn the_commit_says_the_same_as_the_list() {
    let (checksum, store) = Store::fetch(HELLO);
    let commit = Commit::parse(&checksum, &store.metadata[&checksum]).unwrap();
    assert!(!commit.is_for(OTHER).unwrap());
    let (_, data) = list("x86_64");
    let list = Summary::parse(&Checksum::of(&data), &data).unwrap();
    let app = list.find(HELLO).unwrap().unwrap();
    assert_eq!(commit.manifest(), Ok(app.manifest));
}

#[test]
fn only_what_is_signed_counts() {
    let (mut index, signature) = (fetch(path::INDEX), fetch(path::INDEX_SIGNATURE));
    let keys = keys();
    let (_, made) = keys.check(&index, &signature, NOW).unwrap();
    // After this was written, and before the test's clock.
    assert!((1_798_000_000..NOW).contains(&made));
    let none = Keys::parse(&[]).unwrap();
    assert_eq!(none.check(&index, &signature, NOW), Err(Error::Signature));
    for i in 0..index.len() {
        index[i] ^= 1;
        assert_eq!(keys.check(&index, &signature, NOW), Err(Error::Signature));
        index[i] ^= 1;
    }
    // Signed for a commit or a list, and not for the index.
    let commit = Store::fetch(HELLO).1.metadata;
    for data in commit.values() {
        assert!(keys.check(data, &signature, NOW).is_err());
    }
    // Some bytes of the file mean nothing: hints and lengths that nobody signed. None can make another file right.
    let mut wrong = index.clone();
    wrong.push(0);
    for i in 0..signature.len() {
        let mut signature = signature.clone();
        signature[i] ^= 1;
        assert!(keys.check(&wrong, &signature, NOW).is_err());
    }
}

#[test]
fn a_changed_object_is_refused() {
    let commit = commit_of(HELLO);
    let first = fetch(&path::delta(&commit));
    let delta = Delta::parse(&commit, &first).unwrap();
    let mut data = fetch(&path::part(&commit, 0));
    data[20] ^= 1;
    let refused = delta.parts[0].open(&data, |_, _| panic!("given out"));
    assert_eq!(refused, Err(Error::Checksum));

    let other = commit_of(OTHER);
    assert_eq!(Delta::parse(&other, &first).err(), Some(Error::Checksum));
    let store = Store::fetch(HELLO).1;
    let data = &store.metadata[&commit];
    assert_eq!(Commit::parse(&other, data).err(), Some(Error::Checksum));
}

#[test]
fn a_loose_file_comes_in_pieces_of_any_size() {
    let commit = commit_of(PLATFORM);
    let first = fetch(&path::delta(&commit));
    let file = Delta::parse(&commit, &first).unwrap().loose[0];
    let data = fetch(&path::loose(&file.checksum));
    for piece in [1, 7, 8, 9, 50, data.len()] {
        let (_, content) = open_loose(file.checksum, &data, piece).unwrap();
        assert_eq!(content.len(), 3_000_000);
    }
    let cut = &data[..data.len() - 1];
    assert!(open_loose(file.checksum, cut, 100).is_err());
    let long = [&data[..], &[0]].concat();
    assert!(open_loose(file.checksum, &long, 100).is_err());
    assert_eq!(open_loose(commit, &data, 100), Err(Error::Checksum));
}

/// The files of a folder, and the folders, with the checksums they are given.
fn folder(files: &[&str], folders: &[(&str, Checksum)]) -> Vec<u8> {
    fn array(items: Vec<Vec<u8>>) -> Vec<u8> {
        let mut data = Vec::new();
        let mut ends = Vec::new();
        for item in items {
            data.extend(item);
            ends.push(data.len());
        }
        // Small enough for one byte each, or for two.
        let wide = data.len() + ends.len() > 255;
        for end in ends {
            data.extend(&end.to_le_bytes()[..if wide { 2 } else { 1 }]);
        }
        data
    }
    let file = |name: &&str| {
        let end = name.len() + 1;
        [name.as_bytes(), &[0], &[7; 32], &[end as u8]].concat()
    };
    let inner = |(name, checksum): &(&str, Checksum)| {
        let end = name.len() + 1;
        let ends = [end as u8 + 32, end as u8];
        [name.as_bytes(), &[0], &checksum.0, &[7; 32], &ends].concat()
    };
    let files = array(files.iter().map(file).collect());
    let folders = array(folders.iter().map(inner).collect());
    let end = files.len();
    let wide = files.len() + folders.len() + 1 > 255;
    let end = &end.to_le_bytes()[..if wide { 2 } else { 1 }];
    [&files[..], &folders, end].concat()
}

fn walk_one(files: &[&str], folders: &[&str]) -> Result<Vec<String>> {
    let empty = folder(&[], &[]);
    let folders: Vec<_> = folders.iter().map(|f| (*f, Checksum::of(&empty))).collect();
    let top = folder(files, &folders);
    let mut seen = Vec::new();
    let find = |c: &Checksum| {
        let all = [&top[..], &empty];
        all.into_iter().find(|data| Checksum::of(data) == *c)
    };
    walk(&Checksum::of(&top), find, |path, _| {
        seen.push(path.into());
        Ok(())
    })?;
    Ok(seen)
}

#[test]
fn names_cannot_lead_out_of_the_folder() {
    let good = walk_one(&["a", "b..", ".c"], &["d"]);
    assert_eq!(good.unwrap(), ["a", "b..", ".c", "d"]);
    for bad in ["", ".", "..", "/", "a/b", "../a"] {
        assert!(walk_one(&[bad], &[]).is_err(), "{bad}");
        assert!(walk_one(&[], &[bad]).is_err(), "{bad}");
    }
    assert!(walk_one(&["a", "a"], &[]).is_err());
    assert!(walk_one(&["a"], &["a"]).is_err());
}

#[test]
fn folders_in_folders_end() {
    let mut all = vec![folder(&["file"], &[])];
    let mut deep = |width: usize, depth: usize| {
        all.truncate(1);
        let names: Vec<_> = (0..width).map(|i| format!("{i}")).collect();
        for _ in 0..depth {
            let inner = Checksum::of(all.last().unwrap());
            let folders: Vec<_> = names.iter().map(|n| (&n[..], inner)).collect();
            all.push(folder(&[], &folders));
        }
        let store: BTreeMap<_, _> = all.iter().map(|d| (Checksum::of(d), &d[..])).collect();
        let root = Checksum::of(all.last().unwrap());
        walk(&root, |c| store.get(c).copied(), |_, _| Ok(()))
    };
    assert_eq!(deep(1, 64), Ok(()));
    assert_eq!(deep(1, 65), Err(Error::TooLarge));
    assert_eq!(deep(3, 5), Ok(()));
    // Small to send, and 10 to the power of 40 folders.
    assert_eq!(deep(10, 40), Err(Error::TooLarge));
}

proptest! {
    /// Nothing that a server sends makes us panic.
    #[test]
    fn any_bytes_are_survived(data in proptest::collection::vec(any::<u8>(), 0..300)) {
        let checksum = Checksum::of(&data);
        let _ = Index::parse(&data).map(|i| i.list("x86_64"));
        let _ = Summary::parse(&checksum, &data).map(|s| s.apps().map(Iterator::count));
        let _ = Commit::parse(&checksum, &data).map(|c| (c.manifest().is_ok(), c.is_for("a")));
        let _ = Delta::parse(&checksum, &data);
        let _ = Keys::parse(&data);
        let _ = keys().check(&data, &data, NOW);
        let _ = unpack(&data);
        let _ = open_loose(checksum, &data, 10);
        let _ = walk(&checksum, |_| Some(&data[..]), |_, _| Ok(()));
    }

    /// Nor what looks almost right.
    #[test]
    fn changes_are_survived(at in any::<prop::sample::Index>(), byte in any::<u8>()) {
        let change = |mut data: Vec<u8>| {
            let i = at.index(data.len());
            data[i] = byte;
            data
        };
        let _ = Keys::parse(&change(std::fs::read(tests().join("key.gpg")).unwrap()));
        let index = fetch(path::INDEX);
        let _ = keys().check(&index, &change(fetch(path::INDEX_SIGNATURE)), NOW);
        if let Ok(index) = Index::parse(&change(index)) {
            let _ = index.list("x86_64");
        }
        let list = change(list("x86_64").1);
        let _ = Summary::parse(&Checksum::of(&list), &list).map(|s| s.apps().map(Iterator::count));
        let commit = commit_of(HELLO);
        let first = change(fetch(&path::delta(&commit)));
        let _ = Delta::parse(&commit, &first).map(|d| d.loose.len());
    }
}

/// `a(uuu)aa(ayay)ayay`, not packed, with one mode and no attributes.
fn part(objects: &[(u8, Checksum)], content: &[u8], steps: &[u8]) -> (Vec<u8>, Vec<u8>) {
    let mut data = vec![0];
    for number in [0u32, 0, 0o100_755] {
        data.extend(number.to_be_bytes());
    }
    // One empty array, whose end is at its start.
    data.push(0);
    data.extend(content);
    data.extend(steps);
    data.extend([(13 + content.len()) as u8, 13, 12]);
    let list = objects.iter();
    let list = list.flat_map(|(kind, c)| [&[*kind], &c.0[..]].concat());
    (data, list.collect())
}

fn open_part(data: &[u8], objects: &[u8]) -> Result<Vec<Vec<u8>>> {
    let mut all = Vec::new();
    delta::Part::for_test(data, objects).open(data, |_, object| {
        let (Object::File(_, content) | Object::Metadata(_, content)) = object;
        all.push(content.to_vec());
        Ok(())
    })?;
    Ok(all)
}

#[test]
fn steps_put_objects_together() {
    let text = b"hello world";
    let list = [
        (2, Checksum::of(b"world hello")),
        (2, Checksum::of(b"hello")),
    ];
    let steps = b"o\0\0\x0bw\x05\x06w\x01\x05w\x05\0cS\x05\0";
    let (data, objects) = part(&list, text, steps);
    let all = open_part(&data, &objects).unwrap();
    assert_eq!(all, [&b"world hello"[..], b"hello"]);

    for bad in [
        // Too short, too long, not closed, too few, too many, two at once, past the end, a number that does not end.
        &b"o\0\0\x0bw\x05\x06cS\x05\0"[..],
        b"o\0\0\x04w\x05\x06cS\x05\0",
        b"o\0\0\x05w\x05\0",
        b"o\0\0\x0bw\x05\x06w\x01\x05w\x05\0c",
        b"o\0\0\x0bw\x05\x06w\x01\x05w\x05\0cS\x05\0S\x05\0",
        b"o\0\0\x0bo\0\0\x0b",
        b"S\x05\x07",
        b"S\xff\xff\xff\xff\xff\xff\xff\xff\xff\xff\xff",
        b"c",
        b"",
    ] {
        let (data, objects) = part(&list, text, bad);
        assert_eq!(
            open_part(&data, &objects),
            Err(Error::Malformed("delta")),
            "{bad:?}"
        );
    }
    let (data, objects) = part(&list, text, b"r\0");
    assert!(matches!(
        open_part(&data, &objects),
        Err(Error::Unsupported(_))
    ));
    let wrong = [(2, Checksum::of(b"else"))];
    let (data, objects) = part(&wrong, text, b"S\x05\0");
    assert_eq!(open_part(&data, &objects), Err(Error::Checksum));
}

/// The example in the specification of GVariant's format, and sizes where the offsets get wider.
#[test]
fn variants_are_read_as_specified() {
    let data = b"foo\0\xff\xff\xff\xff\x04";
    let [text, number] = Value::new("(su)", data).fields().unwrap();
    assert_eq!(text.text(), Ok("foo"));
    assert_eq!(number.u32_be(), Ok(u32::MAX));
    let words = b"i\0can\0has\0strings?\0\x02\x06\x0a\x13";
    let words = Value::new("as", words).items().unwrap();
    let words: Vec<_> = words.map(|w| w.unwrap().text().unwrap()).collect();
    assert_eq!(words, ["i", "can", "has", "strings?"]);
}

/// The file that Flatpak's tools made of what the app has about itself (`tests/app/about.xml`).
fn appstream() -> Vec<u8> {
    let commit = commit_of("appstream2/x86_64");
    let data = fetch(&path::commit(&commit));
    let root = Commit::parse(&commit, &data).unwrap().root;
    let names = fetch(&path::names(&root));
    let names = Value::new("(a(say)a(sayay))", &names);
    let [files, _] = names.fields().unwrap();
    let mut files = files.items().unwrap().map(|file| {
        let [name, checksum] = file.unwrap().fields().unwrap();
        assert_eq!(name.text().unwrap(), "appstream.xml");
        Checksum::from_value(&checksum).unwrap()
    });
    let checksum = files.next().unwrap();
    let mut file = LooseFile::new(checksum);
    let mut all = Vec::new();
    file.push(&fetch(&path::loose(&checksum)), |piece| {
        all.extend_from_slice(piece);
        Ok(())
    })
    .unwrap();
    file.finish().unwrap();
    all
}

fn condense(text: &[u8]) -> Result<String> {
    let mut condenser = Condenser::default();
    for piece in text.chunks(100) {
        condenser.push(piece)?;
    }
    condenser.finish()
}

#[test]
fn the_catalogue_says_what_the_app_says() {
    let short = condense(&appstream()).unwrap();
    let apps: Vec<_> = toren_shelf::apps(whole(short.as_bytes()).unwrap()).collect();
    let [app] = apps[..] else {
        panic!("{apps:?}");
    };
    assert_eq!(app.id, "org.example.Hello");
    assert_eq!(app.name("sv"), Some("Hälsaren"));
    assert_eq!(app.name("fr"), Some("Greeter"));
    assert_eq!(app.summary(""), Some("Says hello & goodbye"));
    assert_eq!(app.summary("de"), Some("Grüezi"));
    assert_eq!(app.developer("sv"), Some("Example <people>"));
    assert_eq!(app.licence(), Some("MIT OR Apache-2.0"));
    // Only the signed list can say this.
    assert_eq!(app.publisher(), None);
    assert!(app.lines().contains("\nsite example.org\n"));
    assert!(app.categories().eq(["Utility"]));
    assert!(app.keywords("sv").eq(["welcome", "välkommen"]));
    assert!(app.keywords("").eq(["welcome"]));
    let english = [
        Block::Paragraph("Greets the whole world."),
        Block::Item("In one line"),
        Block::Item("Without a window"),
    ];
    assert_eq!(app.description("de"), english);
    let swedish = [Block::Paragraph("Hälsar på hela världen.")];
    assert_eq!(app.description("sv"), swedish);
}

fn component(inside: &str) -> String {
    let bundle = r#"<bundle type="flatpak">app/a.b.C/x86_64/stable</bundle>"#;
    format!("<components><component>{inside}{bundle}</component></components>")
}

#[test]
fn a_strangers_text_stays_in_its_line() {
    let text = "a\napp x.y.Z\nname\u{202e}&#10;&#27;[2J\u{200b} \u{7}";
    let short = condense(component(&format!("<name>{text}</name>")).as_bytes()).unwrap();
    let apps: Vec<_> = toren_shelf::apps(whole(short.as_bytes()).unwrap()).collect();
    assert_eq!(apps.len(), 1);
    assert_eq!(apps[0].name(""), Some("a app x.y.Z name [2J"));
}

#[test]
fn a_catalogue_that_is_not_whole_is_refused() {
    let all = component(
        "<name>a</name><description>b<ul><li>c<ul><li>d</li></ul></li></ul></description>",
    );
    let short = condense(all.as_bytes()).unwrap();
    let app = toren_shelf::apps(whole(short.as_bytes()).unwrap()).next();
    let blocks = [
        Block::Paragraph("b"),
        Block::Paragraph("c"),
        Block::Item("d"),
    ];
    assert_eq!(app.unwrap().description("sv"), blocks);
    for end in 0..all.len() {
        assert!(condense(&all.as_bytes()[..end]).is_err(), "{end}");
    }
    for end in 0..short.len() {
        assert!(whole(&short.as_bytes()[..end]).is_err(), "{end}");
    }
    let crossed = component("<developer><name>a</developer></name>");
    assert_eq!(
        condense(crossed.as_bytes()),
        Err(Error::Malformed("catalogue"))
    );
    let deep = component(&format!("<description>{}", "<ul>".repeat(100)));
    assert_eq!(condense(deep.as_bytes()), Err(Error::TooLarge));
    let long = component(&format!(
        "<name>{}</name><summary>b</summary>",
        "a ".repeat(200_000)
    ));
    assert!(condense(long.as_bytes()).unwrap().len() < 200_000);
}

proptest! {
    #[test]
    fn any_catalogue_is_survived(parts in proptest::collection::vec(0usize..14, 0..40)) {
        const PARTS: [&str; 14] = [
            "<components>", "</components>", "<component>", "</component>", "<name>", "</name>",
            "<description>", "</description>", "<p>", "</p>", "text", "<x/>",
            "<bundle type='flatpak'>app/a.B/x86_64/stable</bundle>", "<name xml:lang='sv'>",
        ];
        let text: String = parts.into_iter().map(|part| PARTS[part]).collect();
        if let Ok(short) = condense(text.as_bytes()) {
            for app in toren_shelf::apps(whole(short.as_bytes()).unwrap()) {
                prop_assert_eq!(app.id, "a.B");
            }
        }
    }
}
