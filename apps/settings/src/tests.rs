// SPDX-License-Identifier: MIT OR Apache-2.0
//! The page without a window, and exported files read back by the settings
//! service's own strict parser.

use crate::appearance::Page;
use crate::export::{snapshot, theme_file};
use crate::theme;
use std::sync::{Arc, Mutex};
use toren_gui::Size;
use toren_gui::app::*;
use toren_settings::{Key, Theme, ThemeId, ThemeResult, Value, Values, defaults};

fn look() -> Values {
    let mut values = defaults();
    values[Key::Theme as usize] = Value::Theme(Theme::Day);
    values[Key::CornerRadius as usize] = Key::CornerRadius.parse("12").unwrap();
    values
}

#[test]
fn an_exported_file_reads_back_as_the_same_look() {
    for (file, id, name) in [
        ("my-theme.toml", "my-theme", "my-theme"),
        ("Höst 2.TOML", "host-2", "Höst 2"),
        ("no extension", "no-extension", "no extension"),
        ("a.b.toml", "a-b", "a.b"),
        ("say \"hi\"\\.toml", "say-hi", "say hi"),
        // No usable ID, or a bundled theme's.
        ("日本.toml", "my-theme", "日本"),
        ("night.toml", "my-theme", "night"),
        (".toml", "toml", ".toml"),
    ] {
        let text = theme_file(file, &look()).unwrap();
        assert!(text.contains(&format!("name = \"{name}\"\n")), "{text}");
        let (report, values) = theme::check(ThemeId::new(id).unwrap(), text.as_bytes());
        assert_eq!(report.result, ThemeResult::Ok, "{file}: {report:?}\n{text}");
        assert_eq!(values, Some(look()));
        // The credit lines are ready to use.
        let shared = text
            .replace("# author", "author")
            .replace("# license", "license");
        let (_, values) = theme::check(ThemeId::new(id).unwrap(), shared.as_bytes());
        assert_eq!(values, Some(look()));
    }
}

#[test]
fn the_longest_file_name_still_gives_a_valid_theme() {
    let text = theme_file(&"å".repeat(127), &look()).unwrap();
    let id = ThemeId::new(&"a".repeat(32)).unwrap();
    assert_eq!(theme::check(id, text.as_bytes()).1, Some(look()));
}

#[test]
fn a_snapshot_never_mixes_two_revisions() {
    let mut reads = 0;
    let values = snapshot(|key| {
        reads += 1;
        // The user changes the theme after the fourth read.
        let (values, revision) = if reads <= 4 {
            (defaults(), 7)
        } else {
            (look(), 8)
        };
        Some((values[key as usize], revision))
    });
    assert_eq!(values, Some(look()));

    let mut revision = 0;
    let restless = snapshot(|key| {
        revision += 1;
        Some((defaults()[key as usize], revision))
    });
    assert_eq!(restless, None);
    assert_eq!(snapshot(|_| None), None);
}

struct Fake(Arc<Mutex<Vec<u8>>>, Option<FileError>);
impl FileAccess for Fake {
    fn read(&self, _: usize) -> Result<Vec<u8>, FileError> {
        Err(FileError::Denied)
    }
    fn replace(&self, bytes: &[u8]) -> Result<(), FileError> {
        if let Some(error) = self.1 {
            return Err(error);
        }
        *self.0.lock().unwrap() = bytes.to_vec();
        Ok(())
    }
}

fn ui<L: Fn() -> Option<Values>>(look: L, language: &str) -> Ui<Page<L>> {
    let environment = Environment {
        language,
        translations: &crate::TRANSLATIONS,
        keyboard: Layout::Us,
        palette: Palette::NIGHT,
        fonts: Vec::new(),
    };
    let size = Size {
        width: 520,
        height: 330,
    };
    Ui::new(Page::new(look), environment, size).unwrap()
}

fn press_export<L: Fn() -> Option<Values>>(ui: &mut Ui<Page<L>>) {
    let nodes = ui.semantics();
    let button = nodes.iter().find(|n| n.role == SemanticRole::Button);
    let at = button.unwrap().bounds;
    let (x, y) = ((at.x + at.width / 2) as i32, (at.y + at.height / 2) as i32);
    ui.pointer(x, y, Pointer::Press(Button::Primary));
    ui.pointer(x, y, Pointer::Release(Button::Primary));
}

fn status<L: Fn() -> Option<Values>>(ui: &Ui<Page<L>>) -> String {
    let nodes = ui.semantics();
    let status = nodes.iter().find(|n| n.role == SemanticRole::Status);
    status.map(|n| n.name.clone()).unwrap_or_default()
}

#[test]
fn export_writes_the_picked_file_and_says_so() {
    let mut ui = ui(|| Some(look()), "sv");
    press_export(&mut ui);
    let wanted = ui.take_pick().unwrap();
    assert_eq!((wanted.save, wanted.name.as_str()), (true, "my-theme.toml"));
    assert_eq!(wanted.label, "Temafiler");
    // One dialog at a time.
    press_export(&mut ui);
    assert_eq!(ui.take_pick(), None);

    let bytes = Arc::new(Mutex::new(Vec::new()));
    let file = Fake(bytes.clone(), None);
    ui.set_file_picked(Ok(PickedFile::new("lugn.toml", file)));
    assert_eq!(status(&ui), "Sparat som lugn.toml");
    assert_eq!(Arc::strong_count(&bytes), 1, "the app keeps no access");
    let saved = bytes.lock().unwrap().clone();
    let id = ThemeId::new("lugn").unwrap();
    assert_eq!(theme::check(id, &saved).1, Some(look()));
}

#[test]
fn a_closed_dialog_says_nothing_and_a_failure_says_why() {
    let mut ui = ui(|| Some(look()), "en");
    let full = || {
        let file = Fake(Arc::default(), Some(FileError::NoSpace));
        Ok(PickedFile::new("a.toml", file))
    };
    for (answer, text) in [
        (full(), "The disk is full. The file was not saved."),
        (Err(PickError::Cancelled), ""),
        (
            Err(PickError::Busy),
            "The file dialog could not open. Try again.",
        ),
    ] {
        press_export(&mut ui);
        assert!(ui.take_pick().is_some());
        ui.set_file_picked(answer);
        assert_eq!(status(&ui), text);
    }
}

#[test]
fn no_dialog_opens_when_the_settings_cannot_be_read() {
    let mut ui = ui(|| None, "en");
    press_export(&mut ui);
    assert_eq!(ui.take_pick(), None);
    assert!(status(&ui).starts_with("The settings service"));
}
