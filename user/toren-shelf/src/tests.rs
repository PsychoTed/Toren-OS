// SPDX-License-Identifier: MIT OR Apache-2.0

use super::*;

const SHELF: &str = "\
app a.b.Mail
verified
size 1000
name Post Office
name.sv Postkontoret
summary Read and write letters
keyword email
keyword.sv e-post
site example.org
app a.b.Nothing
app c.d.Letters
name Letters
login somebody
provider gitlab
asks files
runtime org.example.Platform/x86_64/1
runtime-size 7
size x
app e.Mailer
verified
name Mailer
login somebody
provider gitlab
";

fn ids(text: &str, language: &str) -> Vec<&'static str> {
    let found = find(apps(SHELF), text, language);
    found.into_iter().map(|app| app.id).collect()
}

#[test]
fn the_likeliest_comes_first() {
    let all = ["a.b.Mail", "a.b.Nothing", "c.d.Letters", "e.Mailer"];
    assert_eq!(ids("", "sv"), all);
    assert_eq!(ids("mail", "sv"), ["e.Mailer", "a.b.Mail"]);
    assert_eq!(ids("LETTERS", "sv"), ["c.d.Letters", "a.b.Mail"]);
    assert_eq!(ids("office", "sv"), ["a.b.Mail"]);
    assert_eq!(ids("kontoret", "sv"), ["a.b.Mail"]);
    assert_eq!(ids("kontoret", "de"), [""; 0]);
    assert_eq!(ids("post", "sv"), ["a.b.Mail"]);
    assert_eq!(ids("write office", "sv"), ["a.b.Mail"]);
    assert_eq!(ids("write nothing", "sv"), [""; 0]);
}

#[test]
fn an_app_says_only_what_is_there() {
    let all: Vec<_> = apps(SHELF).collect();
    assert_eq!(all[0].size(), 1000);
    assert_eq!(all[0].publisher(), Some(("example.org", None)));
    assert!(all[0].keywords("sv").eq(["email", "e-post"]));
    assert_eq!(all[1], About::nothing("a.b.Nothing"));
    assert_eq!(all[1].name("sv"), None);
    // It says who it is, but nobody has confirmed that.
    assert_eq!(all[2].publisher(), None);
    assert!(all[2].asks(Wish::Files) && !all[2].asks(Wish::Network));
    assert_eq!(
        all[2].runtime(),
        Some(("org.example.Platform/x86_64/1", 7, 0))
    );
    assert_eq!(all[2].size(), 0);
    assert_eq!(all[3].publisher(), Some(("somebody", Some("gitlab"))));
}

#[test]
fn a_strangers_text_is_one_line() {
    let mut text = String::new();
    begin(&mut text, "a\nverified");
    write(&mut text, OVER, "x\napp b\u{202e}\u{200b}  \u{7} y");
    assert_eq!(text, "app a verified\nover x app b y\n");
    for text in ["", "app", "app x", "size 1\napp a\n", "\n"] {
        assert_eq!(apps(text).count(), 0, "{text:?}");
    }
}

#[test]
fn an_app_is_found_again_at_its_place() {
    for app in apps(SHELF) {
        assert_eq!(at(SHELF, app.place(SHELF).unwrap()), Some(app));
    }
    assert_eq!(at(SHELF, 1), None);
    assert_eq!(at(SHELF, SHELF.len() + 1), None);
}

#[test]
fn pictures_there_and_back() {
    use crate::icons::{FRONT, head, icon, icons, pack};
    let all = [
        ("a.b", "1", "one"),
        ("c.d", "2", ""),
        ("e.f.desktop", "3", "three"),
    ];
    let file = pack(
        all.iter()
            .map(|(id, sum, data)| (*id, (*sum).into(), data.as_bytes())),
    );
    let lines = &file[FRONT..FRONT + head(&file).unwrap()];
    let found = icons(lines, file.len()).unwrap();
    for (id, sum, data) in all {
        let one = icon(&found, id).map(|icon| (&*icon.checksum, &file[icon.place.clone()]));
        let wanted = (!data.is_empty()).then_some((sum, data.as_bytes()));
        assert_eq!(one, wanted);
    }
    assert_eq!(icon(&found, "e.f"), icon(&found, "e.f.desktop"));
    assert_eq!(icon(&found, "b"), None);
    assert_eq!(icons(lines, file.len() + 1), None);
    let huge = format!("a 1 {}\nb 1 {}\n", usize::MAX, usize::MAX);
    assert_eq!(icons(huge.as_bytes(), 1), None);
    assert_eq!(icons(b"b 1 0\na 1 0\n", FRONT + 12), None);
    assert_eq!(head(&file[..FRONT - 1]), None);
}
