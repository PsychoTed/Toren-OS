// SPDX-License-Identifier: MIT OR Apache-2.0
//! The dialog without a window, on a fake volume, with the real Fluent
//! files: browsing, filters, keys, saves and the visible-name rule.

use crate::dialog::{Dialog, Entry, Folders, Offer, Outcome, visible};
use alloc::string::String;
use alloc::vec::Vec;
use toren_gui::Size;
use toren_gui::app::{Button, Environment, Layout, Palette, Pointer, SemanticRole, Ui};
use toren_gui_proto::PickRequest;

const SIZE: Size = Size {
    width: 520,
    height: 600,
};

/// A volume: `(folder path, [(name, is folder)])`.
#[derive(Clone)]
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
    offering(language, request, name, label, filter, Offer::Keep)
}

fn offering(
    language: &str,
    request: PickRequest,
    name: &str,
    label: &str,
    filter: &str,
    offer: Offer,
) -> Ui<Dialog<Fake>> {
    Ui::new(
        Dialog::new(
            volume(),
            request,
            name,
            label,
            filter,
            b"/user",
            "Notes",
            offer,
        ),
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
        .find(|n| {
            [SemanticRole::Button, SemanticRole::CheckBox].contains(&n.role) && n.name == name
        })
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

/// An installed Linux app always asks to change what it opens. The user can say no.
#[test]
fn a_file_can_be_opened_read_only() {
    let says = |ui: &Ui<Dialog<Fake>>, text: &str| ui.semantics().iter().any(|n| n.name == text);
    let warning = "Choose a file to open. The app will be able to change it.";
    let mut ui = ui(PickRequest::open_file(true, false), "", "", "");
    assert!(says(&ui, warning) && ui.app().write());
    // Another box is not that one.
    click(&mut ui, "Let Notes open this file again later");
    assert!(ui.app().write() && ui.app().keep());

    let request = PickRequest::open_file(true, false);
    let mut ui = offering("en", request, "", "", "", Offer::ReadOnly);
    assert!(says(&ui, warning) && ui.app().write());
    click(&mut ui, "Read only: the app cannot change it");
    assert!(!says(&ui, warning) && !ui.app().write() && !ui.app().keep());
    click(&mut ui, "Read only: the app cannot change it");
    assert!(says(&ui, warning) && ui.app().write());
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
fn an_unreadable_start_falls_back_to_the_folder_above() {
    let ui = |start| {
        Ui::new(
            Dialog::new(
                volume(),
                PickRequest::open_file(false, false),
                "",
                "",
                "",
                start,
                "Notes",
                Offer::Keep,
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
        .unwrap()
    };
    for (start, shown) in [
        (&b"/nowhere"[..], &b"/"[..]),
        (b"/user/Documents", b"/user/Documents"),
        (b"/user/Letters", b"/user"),
        (b"/user/Letters/old", b"/user"),
    ] {
        assert_eq!(ui(start).app().folder_path(), shown);
    }
    let ui = ui(b"/nowhere");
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
            "Notes",
            Offer::Keep,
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

#[test]
fn the_keep_box_is_off_by_default_and_names_the_app() {
    let mut ui = ui(PickRequest::open_file(false, false), "", "", "");
    let keep = |ui: &Ui<Dialog<Fake>>| {
        ui.semantics()
            .into_iter()
            .find(|n| n.role == SemanticRole::CheckBox)
            .map(|n| (n.name, n.checked))
    };
    assert_eq!(
        keep(&ui),
        Some((
            String::from("Let Notes open this file again later"),
            Some(false)
        ))
    );
    let node = ui
        .semantics()
        .into_iter()
        .find(|n| n.role == SemanticRole::CheckBox)
        .unwrap();
    let (x, y) = (
        (node.bounds.x + 4) as i32,
        (node.bounds.y + node.bounds.height / 2) as i32,
    );
    ui.pointer(x, y, Pointer::Press(Button::Primary));
    ui.pointer(x, y, Pointer::Release(Button::Primary));
    assert_eq!(keep(&ui).unwrap().1, Some(true));
    tap(&mut ui, DOWN);
    tap(&mut ui, DOWN);
    tap(&mut ui, ENTER);
    assert!(ui.app().keep());
    // A folder pick offers "always allow" for the folder shown.
    let ui = super::tests::ui(PickRequest::open_folder(true), "", "", "");
    assert_eq!(keep(&ui).unwrap().0, "Always allow Notes in /user");
}

#[test]
fn private_folders_and_the_trash_are_never_listed_or_granted() {
    let fake = Fake(alloc::vec![(
        "/user",
        alloc::vec![("apps", true), (".trash", true), ("Documents", true)]
    )]);
    let ui = Ui::new(
        Dialog::new(
            fake,
            PickRequest::open_folder(false),
            "",
            "",
            "",
            b"/user",
            "Notes",
            Offer::Keep,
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
    let names = buttons(&ui);
    assert!(names.iter().any(|n| n == "Documents/"), "{names:?}");
    assert!(
        !names.iter().any(|n| n == "apps/" || n == ".trash/"),
        "{names:?}"
    );
    // Whatever the dialog produced, the grant is refused.
    use crate::appdata::never_granted;
    for path in [
        &b"/user/apps"[..],
        b"/user/apps/notes/data",
        b"/user/.trash",
        b"/user/.trash/0/item/x",
        b"/user",
        b"/",
    ] {
        assert!(never_granted(path), "{path:?}");
    }
    for path in [&b"/user/Documents"[..], b"/user/apps.txt", b"/user/appsx/a"] {
        assert!(!never_granted(path), "{path:?}");
    }
}

#[test]
fn an_app_data_path_comes_only_from_a_plain_manifest_id() {
    use crate::appdata::app_data_path;
    assert_eq!(
        app_data_path("ion-weave").as_deref(),
        Some(&b"/user/apps/ion-weave/data"[..])
    );
    for id in ["", "-x", "../notes", "a/b", "Notes", "a b", ".."] {
        assert_eq!(app_data_path(id), None, "{id:?}");
    }
}

#[test]
fn the_powerbox_private_directory_is_never_listed() {
    let fake = Fake(alloc::vec![
        ("/config", alloc::vec![("powerbox", true), ("other", true)]),
        ("/config/powerbox", alloc::vec![("grants", false)]),
    ]);
    let ui = Ui::new(
        Dialog::new(
            fake,
            PickRequest::open_folder(false),
            "",
            "",
            "",
            b"/config",
            "Notes",
            Offer::Keep,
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
    let names = buttons(&ui);
    assert!(names.iter().any(|n| n == "other/"), "{names:?}");
    assert!(!names.iter().any(|n| n.contains("powerbox")), "{names:?}");
}

mod page {
    use super::*;
    use crate::page::{GRANT_FILES, GRANT_FILES_RW, GRANT_HOME, Grants, Page, Row};
    use toren_gui_proto::installed::rights;
    use toren_gui_proto::powerbox::AppInfo;

    const SIZE: Size = Size {
        width: 520,
        height: 644,
    };

    #[derive(Default)]
    struct FakeGrants {
        files_off: bool,
        write_off: bool,
        rows: Vec<Row>,
        added: Vec<(Vec<u8>, bool)>,
        removed: Vec<u64>,
        rights: Option<[u8; 2]>,
        refuses: bool,
    }

    impl Grants for FakeGrants {
        fn switches(&self, _: &str) -> (bool, bool) {
            (self.files_off, self.write_off)
        }
        fn set_switches(&mut self, _: &str, files_off: bool, write_off: bool) {
            self.files_off = files_off;
            self.write_off = write_off;
        }
        fn rows(&self, _: &str) -> Vec<Row> {
            self.rows.clone()
        }
        fn remove(&mut self, _: &str, row: &Row) {
            self.removed.push(row.object);
            self.rows.retain(|r| r != row);
        }
        fn remove_all(&mut self, _: &str) {
            self.rows.clear();
        }
        fn add_folder(&mut self, _: &str, path: &[u8], write: bool) -> Result<(), ()> {
            self.added.push((path.to_vec(), write));
            Ok(())
        }
        fn apps(&self) -> Vec<crate::list::Item> {
            Vec::new()
        }
        fn rights(&self, _: &str) -> Option<[u8; 2]> {
            self.rights
        }
        fn set_rights(&mut self, _: &str, has: u8) -> Result<(), ()> {
            let [_, own] = self.rights.as_mut().ok_or(())?;
            if self.refuses {
                return Err(());
            }
            *own = has;
            Ok(())
        }
    }

    fn row(object: u64, name: &str, kept: bool) -> Row {
        Row {
            name: name.as_bytes().to_vec(),
            folder: object == 2,
            write: object == 2,
            session: (!kept).then_some(object + 100),
            object,
            kept,
        }
    }

    fn page(grants: FakeGrants, declared: u32, language: &str) -> Ui<Page<FakeGrants, Fake>> {
        page_of("notepad", grants, declared, language)
    }

    fn page_of(
        id: &str,
        grants: FakeGrants,
        declared: u32,
        language: &str,
    ) -> Ui<Page<FakeGrants, Fake>> {
        let info = AppInfo {
            id,
            label: "Notes",
            grants: declared,
        };
        Ui::new(
            Page::new(grants, volume(), &info),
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

    fn nodes(ui: &Ui<Page<FakeGrants, Fake>>) -> Vec<(SemanticRole, String)> {
        ui.semantics()
            .into_iter()
            .map(|n| (n.role, n.name))
            .collect()
    }

    fn press(ui: &mut Ui<Page<FakeGrants, Fake>>, name: &str) {
        let node = ui
            .semantics()
            .into_iter()
            .find(|n| n.name == name && !n.disabled)
            .unwrap_or_else(|| panic!("no enabled {name:?} in {:?}", nodes(ui)));
        let (x, y) = (
            (node.bounds.x + node.bounds.width / 2) as i32,
            (node.bounds.y + node.bounds.height / 2) as i32,
        );
        ui.pointer(x, y, Pointer::Press(Button::Primary));
        ui.pointer(x, y, Pointer::Release(Button::Primary));
    }

    fn grants() -> FakeGrants {
        FakeGrants {
            rows: alloc::vec![row(1, "notes.txt", false), row(2, "Projekt", true)],
            ..FakeGrants::default()
        }
    }

    #[test]
    fn the_page_shows_switches_grants_and_their_lifetime() {
        let ui = page(grants(), GRANT_FILES | GRANT_FILES_RW, "en");
        assert_eq!(ui.title(), "Permissions: Notes");
        let all = nodes(&ui);
        for want in [
            (SemanticRole::CheckBox, "May ask to open and save files"),
            (
                SemanticRole::CheckBox,
                "May change the files it opens, and folders",
            ),
            (
                SemanticRole::Button,
                "notes.txt (file, read only, until the app closes)",
            ),
            (SemanticRole::Button, "Projekt (folder, can change, always)"),
        ] {
            assert!(
                all.iter().any(|(r, n)| *r == want.0 && n == want.1),
                "{want:?} in {all:?}"
            );
        }
        assert!(ui.semantics().iter().all(|n| n.checked != Some(false)));
        // Only what the manifest declares has a switch.
        let ui = page(grants(), GRANT_FILES, "en");
        assert_eq!(
            ui.semantics()
                .iter()
                .filter(|n| n.role == SemanticRole::CheckBox)
                .count(),
            1
        );
        let ui = page(FakeGrants::default(), 0, "sv");
        let all = nodes(&ui);
        assert!(
            all.iter().any(|(_, n)| n == "Appen kan inte be om filer."),
            "{all:?}"
        );
        assert!(all.iter().any(|(_, n)| n == "Inget ännu."), "{all:?}");
    }

    #[test]
    fn an_app_with_the_whole_home_has_its_own_two_switches() {
        let mut ui = page(FakeGrants::default(), GRANT_HOME, "en");
        let boxes: Vec<String> = ui
            .semantics()
            .into_iter()
            .filter(|n| n.role == SemanticRole::CheckBox)
            .map(|n| n.name)
            .collect();
        assert_eq!(boxes.len(), 2);
        assert!(boxes[0].starts_with("May see everything in your home folder"));
        // It cannot be given folders one by one: it has them all or none.
        let add = |n: &toren_gui::app::SemanticNode| n.name == "Add folder..." && n.disabled;
        assert!(ui.semantics().iter().any(add));
        press(&mut ui, &boxes[1]);
        assert_eq!(ui.app().grants_ref().switches(""), (false, true));
        press(&mut ui, &boxes[0]);
        assert_eq!(ui.app().grants_ref().switches(""), (true, true));
    }

    fn boxes(ui: &Ui<Page<FakeGrants, Fake>>) -> Vec<(String, bool)> {
        let all = ui.semantics().into_iter();
        let all = all.filter(|n| n.role == SemanticRole::CheckBox);
        all.map(|n| (n.name, n.checked == Some(true))).collect()
    }

    #[test]
    fn an_installed_app_has_a_switch_for_what_it_asks_for() {
        const FIREFOX: &str = "org.mozilla.firefox";
        let own = |rights, refuses| FakeGrants {
            rights,
            refuses,
            ..grants()
        };
        let first = Some([rights::ALL, rights::INTERNET | rights::SOUND]);
        let mut ui = page_of(FIREFOX, own(first, false), 0, "en");
        let names = [
            "May use the internet",
            "May reach other devices on your home network",
            "May play sound",
            "May use all your files: see, change and delete them",
            "May ask to open and save files",
            "May change the files it opens, and folders",
        ];
        let expected = |on: [bool; 6]| -> Vec<(String, bool)> {
            names.into_iter().map(String::from).zip(on).collect()
        };
        assert_eq!(boxes(&ui), expected([true, false, true, false, true, true]));
        press(&mut ui, names[0]);
        press(&mut ui, names[1]);
        assert_eq!(boxes(&ui), expected([false, true, true, false, true, true]));
        let has = rights::HOME | rights::SOUND | rights::SAID_HOME;
        assert_eq!(ui.app().grants_ref().rights, Some([rights::ALL, has]));
        // It can only be given files when it asks.
        assert!(ui.semantics().iter().all(|n| n.name != "Add folder..."));

        // The box shows what is, not what was wanted.
        let mut ui = page_of(FIREFOX, own(first, true), 0, "en");
        press(&mut ui, names[2]);
        assert!(boxes(&ui)[2].1);
        let error = "That could not be changed.";
        assert!(ui.semantics().iter().any(|n| n.name == error));

        // A game without the internet, and one that nobody knows.
        for (rights, count) in [(Some([rights::SOUND, 0]), 3), (None, 2)] {
            let ui = page_of(FIREFOX, own(rights, false), 0, "en");
            assert_eq!(boxes(&ui).len(), count);
        }
    }

    #[test]
    fn who_draws_is_torens_choice_until_the_user_makes_one() {
        const NEXT: &str = "From its next start it draws with the graphics card.";
        let asks = rights::SOUND | rights::GRAPHICS;
        let own = FakeGrants {
            rights: Some([asks, rights::SOUND | rights::GRAPHICS]),
            ..grants()
        };
        let mut ui = page_of("windows.game", own, 0, "en");
        let shown = |ui: &Ui<Page<FakeGrants, Fake>>| {
            let all = ui.semantics();
            let draws = all.iter().any(|n| n.name == NEXT);
            let names = ["Automatic", "Graphics card", "Processor"];
            let mut chosen = all.into_iter().filter(|n| n.selected);
            let name = chosen.find(|n| names.contains(&n.name.as_str()));
            (name.map(|n| n.name), draws)
        };
        let has = |ui: &Ui<Page<FakeGrants, Fake>>| ui.app().grants_ref().rights.unwrap()[1];
        assert_eq!(shown(&ui), (Some("Automatic".into()), true));
        press(&mut ui, "Processor");
        assert_eq!(shown(&ui), (Some("Processor".into()), false));
        assert_eq!(has(&ui), rights::SOUND | rights::SAID_GRAPHICS);
        press(&mut ui, "Graphics card");
        assert_eq!(shown(&ui), (Some("Graphics card".into()), true));
        assert_eq!(has(&ui), asks | rights::SAID_GRAPHICS);
        // Another choice leaves this one as it is.
        press(&mut ui, "May play sound");
        assert_eq!(has(&ui), rights::GRAPHICS | rights::SAID_GRAPHICS);
        press(&mut ui, "Automatic");
        assert_eq!(has(&ui) & rights::SAID_GRAPHICS, 0);

        // Nothing to choose without a card, or for an app that does not want one.
        let own = FakeGrants {
            rights: Some([rights::SOUND; 2]),
            ..grants()
        };
        let ui = page_of("org.kde.kmines", own, 0, "en");
        assert!(ui.semantics().iter().all(|n| n.name != "Automatic"));
    }

    #[test]
    fn the_page_of_an_installed_app_fits_in_its_window_in_every_language() {
        for (language, _) in crate::TRANSLATIONS {
            let grants = FakeGrants {
                rights: Some([rights::ALL, 0]),
                rows: (1..9).map(|n| row(n, "notes.txt", true)).collect(),
                ..FakeGrants::default()
            };
            let mut ui = page_of("org.mozilla.firefox", grants, 0, language);
            // The most that it shows: more above and more below.
            for _ in 0..4 {
                tap_page(&mut ui, DOWN);
            }
            for node in ui.semantics() {
                let b = node.bounds;
                let fits = (b.x + b.width) as usize <= SIZE.width
                    && (b.y + b.height) as usize <= SIZE.height;
                assert!(fits, "{language}: {} at {b:?}", node.name);
            }
        }
    }

    #[test]
    fn switches_remove_and_remove_all_change_the_grants() {
        let mut ui = page(grants(), GRANT_FILES | GRANT_FILES_RW, "en");
        press(&mut ui, "May change the files it opens, and folders");
        assert_eq!(ui.app().grants_ref().switches(""), (false, true));
        // Remove needs a selection; the keyboard works too.
        tap_page(&mut ui, DOWN);
        tap_page(&mut ui, DOWN);
        tap_page(&mut ui, DELETE);
        assert_eq!(ui.app().grants_ref().removed, [2]);
        press(&mut ui, "notes.txt (file, read only, until the app closes)");
        press(&mut ui, "Remove");
        assert_eq!(ui.app().grants_ref().removed, [2, 1]);
        assert!(ui.semantics().iter().any(|n| n.name == "Nothing yet."));
        // Turning files off disables "Add folder...".
        press(&mut ui, "May ask to open and save files");
        assert!(
            ui.semantics()
                .iter()
                .any(|n| n.name == "Add folder..." && n.disabled)
        );
        let mut ui = page(grants(), GRANT_FILES, "en");
        press(&mut ui, "Remove all");
        assert!(ui.app().grants_ref().rows.is_empty());
        tap_page(&mut ui, ESC);
    }

    #[test]
    fn add_folder_picks_in_the_same_window_and_keeps_it() {
        let mut ui = page(grants(), GRANT_FILES | GRANT_FILES_RW, "en");
        press(&mut ui, "Add folder...");
        assert_eq!(ui.title(), "Choose folder: Notes");
        // No keep box: a folder added here is always kept.
        assert!(
            ui.semantics()
                .iter()
                .all(|n| n.role != SemanticRole::CheckBox)
        );
        press(&mut ui, "Documents/");
        press(&mut ui, "Choose this folder");
        assert_eq!(ui.title(), "Permissions: Notes");
        assert_eq!(
            ui.app().grants_ref().added,
            [(b"/user/Documents".to_vec(), true)]
        );
        // Read only while writing is switched off; Esc in the dialog goes
        // back to the page, not out of the window.
        press(&mut ui, "May change the files it opens, and folders");
        press(&mut ui, "Add folder...");
        tap_page(&mut ui, ESC);
        assert_eq!(ui.title(), "Permissions: Notes");
        press(&mut ui, "Add folder...");
        press(&mut ui, "Choose this folder");
        assert_eq!(ui.app().grants_ref().added[1], (b"/user".to_vec(), false));
    }

    const DELETE: u16 = 0x153;

    fn tap_page(ui: &mut Ui<Page<FakeGrants, Fake>>, code: u16) {
        ui.key(code, true);
        ui.key(code, false);
    }
}

mod list {
    use super::*;
    use crate::list::{AppList, Item};
    use crate::page::{GRANT_FILES, GRANT_NETWORK, GRANT_SOUND, Grants, Row};
    use core::cell::RefCell;
    use toren_gui_proto::installed::rights;

    /// The apps, and those that the user has switched files off for.
    struct Own(Vec<Item>, Vec<String>);

    impl Grants for Own {
        fn switches(&self, app: &str) -> (bool, bool) {
            (self.1.iter().any(|own| own == app), false)
        }
        fn set_switches(&mut self, app: &str, files_off: bool, _: bool) {
            self.1.retain(|own| own != app);
            if files_off {
                self.1.push(String::from(app));
            }
        }
        fn rows(&self, _: &str) -> Vec<Row> {
            Vec::new()
        }
        fn remove(&mut self, _: &str, _: &Row) {}
        fn remove_all(&mut self, _: &str) {}
        fn add_folder(&mut self, _: &str, _: &[u8], _: bool) -> Result<(), ()> {
            Err(())
        }
        fn apps(&self) -> Vec<Item> {
            self.0.clone()
        }
        fn rights(&self, app: &str) -> Option<[u8; 2]> {
            self.0
                .iter()
                .find(|own| own.id == app)
                .map(|own| own.rights)
        }
        fn set_rights(&mut self, app: &str, has: u8) -> Result<(), ()> {
            // One that the worker cannot save for.
            let own = self
                .0
                .iter_mut()
                .find(|own| own.id == app && own.label != "7-Zip");
            own.ok_or(())?.rights[1] = has;
            Ok(())
        }
    }

    const FIREFOX: &str = "org.mozilla.firefox";
    const LIST: Size = Size {
        width: 640,
        height: 644,
    };

    fn own() -> Own {
        let item = |id, label, grants, rights| Item {
            id: String::from(id),
            label: String::from(label),
            grants,
            rights,
        };
        let first = [rights::ALL, rights::INTERNET | rights::SOUND];
        let apps = alloc::vec![
            item("notepad", "Notepad", GRANT_FILES, [0, 0]),
            item("weather", "Weather", GRANT_NETWORK, [0, 0]),
            item("music-player", "Music", GRANT_SOUND, [rights::SOUND; 2]),
            item(FIREFOX, "Fire\u{202e}fox", 0, first),
            item("org.kde.kmines", "KMines", 0, [0, 0]),
            item("windows.7z", "7-Zip", 0, first),
        ];
        Own(apps, Vec::new())
    }

    type Window<'a> = Ui<AppList<&'a RefCell<&'a mut Own>, Fake>>;

    fn window<'a>(own: &'a RefCell<&'a mut Own>, language: &str) -> Window<'a> {
        let environment = Environment {
            language,
            translations: &crate::TRANSLATIONS,
            keyboard: Layout::Us,
            palette: Palette::NIGHT,
            fonts: Vec::new(),
        };
        Ui::new(AppList::new(own, volume()), environment, LIST).unwrap()
    }

    fn rows(ui: &Window<'_>) -> Vec<String> {
        let all = ui.semantics().into_iter();
        let rows = all.filter(|n| n.role == SemanticRole::ListItem);
        rows.map(|n| n.name).collect()
    }

    fn click(ui: &mut Window<'_>, name: &str) {
        let all = ui.semantics();
        let node = all.iter().find(|n| n.name == name && !n.disabled);
        let b = node
            .unwrap_or_else(|| panic!("no {name:?} in {all:?}"))
            .bounds;
        let (x, y) = ((b.x + b.width / 2) as i32, (b.y + b.height / 2) as i32);
        ui.pointer(x, y, Pointer::Press(Button::Primary));
        ui.pointer(x, y, Pointer::Release(Button::Primary));
    }

    #[test]
    fn it_says_what_each_app_may_do() {
        let mut own = own();
        let own = RefCell::new(&mut own);
        let ui = window(&own, "en");
        assert_eq!(ui.title(), "App permissions");
        assert_eq!(
            rows(&ui),
            [
                "Notepad, Files",
                "Weather, Internet",
                "Music, Sound",
                "Fire[U+202E]fox, Internet, Off, Sound, Files",
                "KMines, Files",
                "7-Zip, Internet, Off, Sound, Files",
            ]
        );
    }

    #[test]
    fn all_files_are_off_until_the_user_says_so() {
        let mut own = own();
        let own = RefCell::new(&mut own);
        let mut ui = window(&own, "en");
        click(&mut ui, "All my files");
        let name = "Fire[U+202E]fox, Not allowed";
        assert_eq!(rows(&ui), [name, "7-Zip, Not allowed"]);
        click(&mut ui, name);
        click(&mut ui, "Allow");
        assert_eq!(rows(&ui)[0], "Fire[U+202E]fox, Allowed");
        click(&mut ui, "All apps");
        let all = "Fire[U+202E]fox, Internet, Off, Sound, All my files";
        assert_eq!(rows(&ui)[3], all);
    }

    #[test]
    fn one_right_is_changed_for_each_app_that_asks_for_it() {
        let mut own = own();
        let own = RefCell::new(&mut own);
        let mut ui = window(&own, "en");
        click(&mut ui, "Home network");
        let name = "Fire[U+202E]fox, Not allowed";
        assert_eq!(rows(&ui), [name, "7-Zip, Not allowed"]);
        // Only a choice of the user's changes anything.
        let has = || own.borrow().rights(FIREFOX).unwrap()[1];
        click(&mut ui, name);
        assert_eq!(has() & rights::HOME, 0);
        click(&mut ui, "Allow");
        assert_eq!(rows(&ui)[0], "Fire[U+202E]fox, Allowed");
        // The user is not asked about it any more.
        assert_eq!(
            has(),
            rights::INTERNET | rights::SOUND | rights::HOME | rights::SAID_HOME
        );
        click(&mut ui, "Don’t allow");
        assert_eq!(rows(&ui)[0], name);
        // One that cannot be changed stays as it was, and that is said.
        click(&mut ui, "7-Zip, Not allowed");
        click(&mut ui, "Allow");
        assert_eq!(rows(&ui)[1], "7-Zip, Not allowed");
        let error = |ui: &Window<'_>| {
            let all = ui.semantics();
            all.iter().any(|n| n.name == "That could not be changed.")
        };
        assert!(error(&ui));

        // Where nobody keeps the choice, the internet of one of Toren's own is shown without a switch.
        click(&mut ui, "Internet");
        assert!(!error(&ui));
        assert_eq!(rows(&ui)[0], "Weather, Allowed, always");
        click(&mut ui, "Weather, Allowed, always");
        let off = |n: &toren_gui::app::SemanticNode| n.name.contains("llow") && n.disabled;
        assert!(ui.semantics().iter().any(off));

        // Music has one.
        click(&mut ui, "Sound");
        assert_eq!(rows(&ui)[0], "Music, Allowed");
        click(&mut ui, "Music, Allowed");
        click(&mut ui, "Don’t allow");
        assert_eq!(rows(&ui)[0], "Music, Not allowed");

        click(&mut ui, "Files");
        assert_eq!(rows(&ui).len(), 4);
        click(&mut ui, "Notepad, Allowed");
        click(&mut ui, "Don’t allow");
        assert_eq!(rows(&ui)[0], "Notepad, Not allowed");
        assert_eq!(own.borrow().1, ["notepad"]);
    }

    #[test]
    fn an_app_opens_its_page_and_closes_back_to_the_list() {
        let mut own = own();
        let own = RefCell::new(&mut own);
        let mut ui = window(&own, "en");
        click(&mut ui, "Fire[U+202E]fox, Internet, Off, Sound, Files");
        click(&mut ui, "Change...");
        assert_eq!(ui.title(), "Permissions: Fire[U+202E]fox");
        click(&mut ui, "May use the internet");
        click(&mut ui, "Back");
        assert_eq!(ui.title(), "App permissions");
        // The list has what was changed there.
        assert_eq!(rows(&ui)[3], "Fire[U+202E]fox, Off, Off, Sound, Files");
        assert!(!ui.closed());
        ui.key(ENTER, true);
        ui.key(ENTER, false);
        click(&mut ui, "Change...");
        ui.key(ESC, true);
        ui.key(ESC, false);
        assert_eq!((ui.title(), ui.closed()), ("App permissions", false));
        ui.key(ESC, true);
        ui.key(ESC, false);
        assert!(ui.closed());
    }

    #[test]
    fn it_fits_in_its_window_in_every_language() {
        for (language, _) in crate::TRANSLATIONS {
            let mut own = own();
            let own = RefCell::new(&mut own);
            let mut ui = window(&own, language);
            for tab in 0..5 {
                let all = ui.semantics();
                let mut buttons = all.iter().filter(|n| n.role == SemanticRole::Button);
                let name = buttons.nth(tab).unwrap().name.clone();
                click(&mut ui, &name);
                for node in ui.semantics() {
                    let b = node.bounds;
                    let fits = (b.x + b.width) as usize <= LIST.width
                        && (b.y + b.height) as usize <= LIST.height;
                    assert!(fits, "{language}: {} at {b:?}", node.name);
                }
            }
        }
    }
}

#[test]
fn a_file_from_files_is_never_app_data_or_trash() {
    use crate::appdata::opened_file;
    let photo = opened_file("Photos/a.png").unwrap();
    assert_eq!(photo, b"/user/Photos/a.png");
    let logo = opened_file("/system/assets/logo.png").unwrap();
    assert_eq!(logo, b"/system/assets/logo.png");
    for path in [
        "",
        "/",
        "/user",
        "/user/apps/notes/data/a.png",
        "/user/.trash/1/a.png",
        "/linux/../user/apps/a.png",
        "../config/powerbox/grants",
        "apps",
        "apps/notes/data/a.png",
        ".trash/1/a.png",
        "Photos/../apps/a.png",
    ] {
        assert!(opened_file(path).is_none(), "{path}");
    }
}

#[test]
fn a_program_starts_only_from_its_button() {
    let ask = |language, for_windows| {
        let environment = Environment {
            language,
            translations: &crate::TRANSLATIONS,
            keyboard: Layout::Us,
            palette: Palette::NIGHT,
            fonts: Vec::new(),
        };
        let name = String::from("tool\u{202e}gnp.exe");
        Ui::new(crate::ask::Ask::new(name, for_windows), environment, ASK).unwrap()
    };
    const ASK: Size = Size {
        width: 520,
        height: 184,
    };
    for (key, closes) in [(ENTER, false), (ESC, true)] {
        let mut ui = ask("en", false);
        ui.key(key, true);
        ui.key(key, false);
        assert_eq!((ui.closed(), ui.app().yes()), (closes, false));
    }
    let all = |for_windows| {
        let languages = crate::TRANSLATIONS.iter();
        languages.map(move |(language, _)| (*language, for_windows))
    };
    for (language, for_windows) in all(false).chain(all(true)) {
        let mut ui = ask(language, for_windows);
        let nodes = ui.semantics();
        // The name cannot pass for another one, and everything fits.
        assert!(nodes.iter().any(|n| n.name.contains("tool[U+202E]gnp.exe")));
        // As wide as the window at most, at 7.3 pixels for a character.
        assert!(
            nodes.iter().all(|n| n.name.chars().count() < 64),
            "{language}"
        );
        let bottom = |n: &toren_gui::app::SemanticNode| n.bounds.y + n.bounds.height;
        assert!(
            nodes.iter().all(|n| bottom(n) as usize <= ASK.height),
            "{language}"
        );
        let start = nodes.iter().rfind(|n| n.role == SemanticRole::Button);
        let b = start.unwrap().bounds;
        let (x, y) = ((b.x + b.width / 2) as i32, (b.y + b.height / 2) as i32);
        ui.pointer(x, y, Pointer::Press(Button::Primary));
        ui.pointer(x, y, Pointer::Release(Button::Primary));
        assert!(ui.closed() && ui.app().yes());
    }
}

#[test]
fn only_a_button_answers_about_the_home_network() {
    const SIZE: Size = Size {
        width: 520,
        height: 184,
    };
    let ask = |language| {
        let environment = Environment {
            language,
            translations: &crate::TRANSLATIONS,
            keyboard: Layout::Us,
            palette: Palette::NIGHT,
            fonts: Vec::new(),
        };
        let name = String::from("Fire\u{202e}fox");
        Ui::new(crate::home::AskHome::new(name), environment, SIZE).unwrap()
    };
    // The user may be typing in the app when it comes.
    for (key, closes) in [(ENTER, false), (0x39, false), (ESC, true)] {
        let mut ui = ask("en");
        ui.key(key, true);
        ui.key(key, false);
        assert_eq!((ui.closed(), ui.app().answer()), (closes, None));
    }
    for (language, _) in crate::TRANSLATIONS.iter() {
        for (at, answer) in [(0, false), (1, true)] {
            let mut ui = ask(language);
            let nodes = ui.semantics();
            assert!(nodes.iter().any(|n| n.name.contains("Fire[U+202E]fox")));
            assert!(
                nodes.iter().all(|n| n.name.chars().count() < 64),
                "{language}"
            );
            let bottom = |n: &toren_gui::app::SemanticNode| n.bounds.y + n.bounds.height;
            assert!(
                nodes.iter().all(|n| bottom(n) as usize <= SIZE.height),
                "{language}"
            );
            let mut buttons = nodes.iter().filter(|n| n.role == SemanticRole::Button);
            let b = buttons.nth(at).unwrap().bounds;
            let (x, y) = ((b.x + b.width / 2) as i32, (b.y + b.height / 2) as i32);
            ui.pointer(x, y, Pointer::Press(Button::Primary));
            ui.pointer(x, y, Pointer::Release(Button::Primary));
            assert!(ui.closed());
            assert_eq!(ui.app().answer(), Some(answer), "{language}");
        }
    }
}
