// SPDX-License-Identifier: MIT OR Apache-2.0
//! The dialog without a window, on a fake volume, with the real Fluent
//! files: browsing, filters, keys, saves and the visible-name rule.

use crate::dialog::{Dialog, Entry, Folders, Outcome, visible};
use alloc::string::String;
use alloc::vec::Vec;
use toren_gui::Size;
use toren_gui::app::{Button, Environment, Layout, Palette, Pointer, SemanticRole, Ui};
use toren_gui_proto::PickRequest;

const SIZE: Size = Size {
    width: 520,
    height: 560,
};

/// A volume: `(folder path, [(name, is folder)])`.
struct Fake(Vec<(&'static str, Vec<(&'static str, bool)>)>);

impl Folders for Fake {
    fn list(&self, path: &[u8]) -> Result<Vec<Entry>, ()> {
        let (_, entries) = self
            .0
            .iter()
            .find(|(p, _)| p.as_bytes() == path)
            .ok_or(())?;
        Ok(entries
            .iter()
            .map(|&(name, folder)| Entry {
                name: name.as_bytes().to_vec(),
                folder,
            })
            .collect())
    }
}

fn volume() -> Fake {
    Fake(alloc::vec![
        ("/", alloc::vec![("user", true), ("system", true)]),
        (
            "/user",
            alloc::vec![
                ("notes.txt", false),
                ("Documents", true),
                ("photo.png", false),
                ("todo.md", false),
            ],
        ),
        ("/user/Documents", alloc::vec![("report.txt", false)]),
    ])
}

fn ui(request: PickRequest, name: &str, label: &str, filter: &str) -> Ui<Dialog<Fake>> {
    ui_in("en", request, name, label, filter)
}

fn ui_in(
    language: &str,
    request: PickRequest,
    name: &str,
    label: &str,
    filter: &str,
) -> Ui<Dialog<Fake>> {
    Ui::new(
        Dialog::new(volume(), request, name, label, filter, b"/user"),
        Environment {
            language,
            translations: &crate::TRANSLATIONS,
            keyboard: Layout::Us,
            palette: Palette::NIGHT,
            fonts: Vec::new(),
        },
        SIZE,
    )
    .unwrap()
}

fn buttons(ui: &Ui<Dialog<Fake>>) -> Vec<String> {
    ui.semantics()
        .into_iter()
        .filter(|n| n.role == SemanticRole::Button)
        .map(|n| n.name)
        .collect()
}

fn click(ui: &mut Ui<Dialog<Fake>>, name: &str) {
    let nodes = ui.semantics();
    let target = nodes
        .iter()
        .find(|n| n.role == SemanticRole::Button && n.name == name)
        .unwrap_or_else(|| panic!("no button {name:?} in {:?}", buttons(ui)));
    let (x, y) = (
        (target.bounds.x + target.bounds.width / 2) as i32,
        (target.bounds.y + target.bounds.height / 2) as i32,
    );
    ui.pointer(x, y, Pointer::Press(Button::Primary));
    ui.pointer(x, y, Pointer::Release(Button::Primary));
}

fn tap(ui: &mut Ui<Dialog<Fake>>, code: u16) {
    ui.key(code, true);
    ui.key(code, false);
}

const ENTER: u16 = 0x1c;
const ESC: u16 = 0x01;
const DOWN: u16 = 0x150;
const BACKSPACE: u16 = 0x0e;

#[test]
fn an_open_lists_folders_first_and_only_the_filtered_files() {
    let ui = ui(PickRequest::open_file(false, false), "", "Text", "txt md");
    assert_eq!(
        buttons(&ui),
        ["Up", "Documents/", "notes.txt", "todo.md", "Cancel", "Open"]
    );
    let all = self::ui(PickRequest::open_file(false, false), "", "", "");
    assert!(buttons(&all).contains(&String::from("photo.png")));
}

#[test]
fn clicking_a_folder_enters_it_and_a_file_twice_opens_it() {
    let mut ui = ui(PickRequest::open_file(false, false), "", "", "");
    click(&mut ui, "Documents/");
    assert_eq!(buttons(&ui), ["Up", "report.txt", "Cancel", "Open"]);
    click(&mut ui, "Up");
    click(&mut ui, "Documents/");
    click(&mut ui, "report.txt");
    assert!(!ui.closed());
    click(&mut ui, "report.txt");
    assert!(ui.closed());
    assert_eq!(
        ui.app().outcome(),
        Some(&Outcome::File {
            path: b"/user/Documents/report.txt".to_vec(),
            exists: true
        })
    );
}

#[test]
fn the_keyboard_alone_opens_a_file() {
    let mut ui = ui(PickRequest::open_file(false, false), "", "", "");
    // Documents/ is selected first; down to notes.txt, Enter.
    tap(&mut ui, DOWN);
    tap(&mut ui, ENTER);
    assert_eq!(
        ui.app().outcome(),
        Some(&Outcome::File {
            path: b"/user/notes.txt".to_vec(),
            exists: true
        })
    );
}

#[test]
fn enter_on_a_folder_opens_it_and_backspace_goes_back() {
    let mut ui = ui(PickRequest::open_file(false, false), "", "", "");
    tap(&mut ui, ENTER);
    assert_eq!(ui.app().folder_path(), b"/user/Documents");
    tap(&mut ui, BACKSPACE);
    assert_eq!(ui.app().folder_path(), b"/user");
    tap(&mut ui, BACKSPACE);
    assert_eq!(ui.app().folder_path(), b"/");
    tap(&mut ui, BACKSPACE);
    assert_eq!(ui.app().folder_path(), b"/");
}

#[test]
fn escape_cancels() {
    let mut ui = ui(PickRequest::save_file(), "a.txt", "", "");
    tap(&mut ui, ESC);
    assert_eq!(ui.app().outcome(), Some(&Outcome::Cancelled));
}

#[test]
fn a_save_takes_the_suggested_name_typing_and_new_files() {
    let mut ui = ui(PickRequest::save_file(), "draft.txt", "", "");
    // Backspace erases the suggested name's last letters, typing adds.
    for _ in 0..3 {
        tap(&mut ui, BACKSPACE);
    }
    for code in [0x32, 0x20] {
        // "md"
        tap(&mut ui, code);
    }
    click(&mut ui, "Save");
    assert_eq!(
        ui.app().outcome(),
        Some(&Outcome::File {
            path: b"/user/draft.md".to_vec(),
            exists: false
        })
    );
    // Choosing an existing file keeps it (the save replaces it).
    let mut ui = self::ui(PickRequest::save_file(), "", "", "");
    click(&mut ui, "notes.txt");
    click(&mut ui, "Save");
    assert_eq!(
        ui.app().outcome(),
        Some(&Outcome::File {
            path: b"/user/notes.txt".to_vec(),
            exists: true
        })
    );
}

#[test]
fn a_save_without_a_valid_name_stays_open() {
    let mut ui = ui(PickRequest::save_file(), "", "", "");
    click(&mut ui, "Save");
    assert!(!ui.closed());
    assert!(
        ui.semantics()
            .iter()
            .any(|n| n.role == SemanticRole::Status && n.name == "Type a valid file name.")
    );
}

#[test]
fn a_folder_pick_shows_no_files_and_says_what_the_app_gets() {
    let mut ui = ui(PickRequest::open_folder(true), "", "", "");
    assert_eq!(
        buttons(&ui),
        ["Up", "Documents/", "Cancel", "Choose this folder"]
    );
    assert!(
        ui.semantics()
            .iter()
            .any(|n| n.name == "The app will be able to see and change everything in /user.")
    );
    click(&mut ui, "Choose this folder");
    assert_eq!(
        ui.app().outcome(),
        Some(&Outcome::Folder {
            path: b"/user".to_vec()
        })
    );
}

#[test]
fn an_unreadable_start_falls_back_to_the_root() {
    let ui = Ui::new(
        Dialog::new(
            volume(),
            PickRequest::open_file(false, false),
            "",
            "",
            "",
            b"/nowhere",
        ),
        Environment {
            language: "en",
            translations: &crate::TRANSLATIONS,
            keyboard: Layout::Us,
            palette: Palette::NIGHT,
            fonts: Vec::new(),
        },
        SIZE,
    )
    .unwrap();
    assert_eq!(ui.app().folder_path(), b"/");
    assert_eq!(buttons(&ui), ["Up", "system/", "user/", "Cancel", "Open"]);
}

#[test]
fn invisible_and_reordering_characters_are_shown() {
    assert_eq!(visible("a\u{200b}b.txt"), "a[U+200B]b.txt");
    assert_eq!(visible("evil\u{202e}txt.exe"), "evil[U+202E]txt.exe");
    assert_eq!(visible("tab\there"), "tab[U+0009]here");
    assert_eq!(visible("Ünïcödé 文件"), "Ünïcödé 文件");
}

#[test]
fn every_language_shows_the_dialog() {
    for language in ["en", "sv", "de", "fr"] {
        let ui = ui_in(language, PickRequest::open_folder(false), "", "", "");
        assert_eq!(buttons(&ui).len(), 4, "{language}");
    }
    let ui = ui_in("sv", PickRequest::save_file(), "", "", "");
    assert!(buttons(&ui).contains(&String::from("Spara")));
}

/// `POWERBOX_SCREENSHOT=dir cargo test`: paint the dialogs to PPM files
/// for the PR (converted to PNG outside the test).
#[test]
fn screenshots() {
    let Some(dir) = std::env::var_os("POWERBOX_SCREENSHOT") else {
        return;
    };
    for (file, request, name, label, filter) in [
        (
            "open",
            PickRequest::open_file(false, false),
            "",
            "Text files",
            "txt md",
        ),
        ("save", PickRequest::save_file(), "notes.txt", "", ""),
        ("folder", PickRequest::open_folder(true), "", "", ""),
    ] {
        let mut ui = ui(request, name, label, filter);
        let mut pixels = alloc::vec![[0u8; 4]; SIZE.width * SIZE.height];
        ui.paint(&mut pixels);
        let mut ppm = std::format!("P6 {} {} 255\n", SIZE.width, SIZE.height).into_bytes();
        for [r, g, b, _] in pixels {
            ppm.extend_from_slice(&[r, g, b]);
        }
        std::fs::write(
            std::path::Path::new(&dir).join(std::format!("{file}.ppm")),
            ppm,
        )
        .unwrap();
    }
}

#[test]
fn the_selection_is_announced_and_moves_with_the_arrows() {
    let mut ui = ui(PickRequest::open_file(false, false), "", "", "");
    let selected = |ui: &Ui<Dialog<Fake>>| {
        ui.semantics()
            .into_iter()
            .filter(|n| n.selected)
            .map(|n| n.name)
            .collect::<Vec<_>>()
    };
    assert_eq!(selected(&ui), ["Documents/"]);
    tap(&mut ui, DOWN);
    tap(&mut ui, DOWN);
    assert_eq!(selected(&ui), ["photo.png"]);
}

#[test]
fn the_list_fills_the_dialog_and_the_fullest_dialog_fits() {
    // Few entries: the buttons still sit at the bottom edge (padding 12).
    let ui = ui(PickRequest::open_file(false, false), "", "", "");
    let bottom = |ui: &Ui<Dialog<Fake>>, name: &str| {
        let node = ui
            .semantics()
            .into_iter()
            .find(|n| n.name == name)
            .unwrap_or_else(|| panic!("no {name:?}"));
        node.bounds.y + node.bounds.height
    };
    assert_eq!(bottom(&ui, "Open"), SIZE.height as u32 - 12);

    // Everything at once: a filter, more above and below, the save name and
    // an error. Nothing may leave the window or overlap.
    // The fake volume takes 'static names: leak 30 short strings (test only).
    let entries: Vec<(&'static str, bool)> = (0..30)
        .map(|i| {
            (
                &*alloc::boxed::Box::leak(alloc::format!("file{i:02}.txt").into_boxed_str()),
                false,
            )
        })
        .collect();
    let mut ui = Ui::new(
        Dialog::new(
            Fake(alloc::vec![("/user", entries)]),
            PickRequest::save_file(),
            "",
            "Text",
            "txt",
            b"/user",
        ),
        Environment {
            language: "en",
            translations: &crate::TRANSLATIONS,
            keyboard: Layout::Us,
            palette: Palette::NIGHT,
            fonts: Vec::new(),
        },
        SIZE,
    )
    .unwrap();
    for _ in 0..15 {
        tap(&mut ui, DOWN);
    }
    // The selection filled in "file15.txt"; erase it so Save shows the error.
    for _ in 0.."file15.txt".len() {
        tap(&mut ui, BACKSPACE);
    }
    click(&mut ui, "Save");
    let nodes = ui.semantics();
    let texts: Vec<&str> = nodes.iter().map(|n| n.name.as_str()).collect();
    assert!(texts.iter().any(|t| t.contains("more above")), "{texts:?}");
    assert!(texts.iter().any(|t| t.contains("more below")), "{texts:?}");
    assert!(
        nodes.iter().any(|n| n.role == SemanticRole::Status),
        "{texts:?}"
    );
    let mut boxes: Vec<_> = nodes
        .iter()
        .filter(|n| n.role != SemanticRole::Window)
        .map(|n| {
            (
                n.bounds.y,
                n.bounds.y + n.bounds.height,
                n.bounds.x,
                n.name.clone(),
            )
        })
        .collect();
    boxes.sort();
    for (top, bottom, _, name) in &boxes {
        assert!(
            *bottom <= SIZE.height as u32 - 12,
            "{name:?} ends at {bottom} (top {top})"
        );
    }
    for pair in boxes.windows(2) {
        let ((_, end, x0, a), (start, _, x1, b)) = (&pair[0], &pair[1]);
        assert!(x0 != x1 || end <= start, "{a:?} overlaps {b:?}");
    }
}
