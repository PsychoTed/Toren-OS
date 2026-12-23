// SPDX-License-Identifier: MIT OR Apache-2.0
//! The page without a window, and exported files read back by the settings
//! service's own strict parser.

use crate::appearance::{Answer, Job, Page, Worker};
use crate::export::{snapshot, theme_file};
use crate::theme;
use std::sync::{Arc, Mutex};
use toren_gui::Size;
use toren_gui::app::*;
use toren_settings::import::{Look, Outcome, Trial};
use toren_settings::logs::{self, Trouble};
use toren_settings::reader::Rejection;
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

/// The jobs the page asked for, and the next answers.
struct Calls<J = Job, A = Answer>(Arc<Mutex<(Vec<J>, Vec<A>)>>);
type LogCalls = Calls<logs::Request, Option<logs::Answer>>;
impl<J, A> Default for Calls<J, A> {
    fn default() -> Self {
        Self(Arc::default())
    }
}
impl<J, A> Clone for Calls<J, A> {
    fn clone(&self) -> Self {
        Self(self.0.clone())
    }
}
impl<J, A> Worker<J, A> for Calls<J, A> {
    fn start(&mut self, job: J) {
        self.0.lock().unwrap().0.push(job);
    }
    fn answer(&mut self) -> Option<A> {
        self.0.lock().unwrap().1.pop()
    }
}

/// The smallest windows the page asks for.
const THEMES: Size = Size {
    width: 560,
    height: 610,
};
const EXPORT_ONLY: Size = Size {
    width: 420,
    height: 300,
};

fn open<L: Fn() -> Option<Values>>(
    look: L,
    worker: Option<Calls>,
    language: &str,
) -> Ui<Page<L, Calls, LogCalls>> {
    open_with(look, worker, None, language)
}

fn open_with<L: Fn() -> Option<Values>>(
    look: L,
    worker: Option<Calls>,
    logs: Option<LogCalls>,
    language: &str,
) -> Ui<Page<L, Calls, LogCalls>> {
    let environment = Environment {
        language,
        translations: &crate::TRANSLATIONS,
        keyboard: Layout::Us,
        palette: Palette::NIGHT,
        fonts: Vec::new(),
    };
    let size = if worker.is_some() || logs.is_some() {
        THEMES
    } else {
        EXPORT_ONLY
    };
    Ui::new(Page::new(look, worker, logs), environment, size).unwrap()
}

fn ui<L: Fn() -> Option<Values>>(look: L, language: &str) -> Ui<Page<L, Calls, LogCalls>> {
    open(look, None, language)
}

fn press<A: App>(ui: &mut Ui<A>, name: &str) {
    let nodes = ui.semantics();
    let button = nodes
        .iter()
        .find(|n| n.role == SemanticRole::Button && n.name == name);
    let at = button.unwrap_or_else(|| panic!("no {name:?}")).bounds;
    let (x, y) = ((at.x + at.width / 2) as i32, (at.y + at.height / 2) as i32);
    ui.pointer(x, y, Pointer::Press(Button::Primary));
    ui.pointer(x, y, Pointer::Release(Button::Primary));
}

fn press_export<L: Fn() -> Option<Values>>(ui: &mut Ui<Page<L, Calls, LogCalls>>) {
    let export = ui.semantics().into_iter().rev();
    let name = { export }.find(|n| n.role == SemanticRole::Button).unwrap();
    press(ui, &name.name);
}

fn status<L: Fn() -> Option<Values>>(ui: &Ui<Page<L, Calls, LogCalls>>) -> String {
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

type ReadLook = fn() -> Option<Values>;

/// The page with the worker, and time that moves on.
struct Themes {
    ui: Ui<Page<ReadLook, Calls, LogCalls>>,
    calls: Calls,
    now: std::time::Duration,
}

impl Themes {
    fn new(saved: &[&str]) -> Self {
        let calls = Calls::default();
        let look: ReadLook = || Some(look());
        let ui = open(look, Some(calls.clone()), "en");
        let mut page = Self {
            ui,
            calls,
            now: std::time::Duration::ZERO,
        };
        assert!(matches!(page.jobs()[..], [Job::List]));
        page.answer(Answer::List(Some(saved.iter().map(|s| id(s)).collect())));
        page
    }

    fn jobs(&self) -> Vec<Job> {
        std::mem::take(&mut self.calls.0.lock().unwrap().0)
    }

    fn answer(&mut self, answer: Answer) {
        self.calls.0.lock().unwrap().1.push(answer);
        self.ui.tick(self.now);
        self.now += std::time::Duration::from_secs(1);
        self.ui.tick(self.now);
        assert!(self.calls.0.lock().unwrap().1.is_empty(), "not polled");
    }

    fn import(&mut self, outcome: Outcome) -> String {
        press(&mut self.ui, "Import a theme...");
        let wanted = self.ui.take_pick().unwrap();
        assert_eq!((wanted.save, wanted.write), (false, false));
        assert_eq!(wanted.extensions, ["toml"]);
        let file = PickedFile::new("x.toml", Fake(Arc::default(), None));
        self.ui.set_file_picked(Ok(file));
        assert_eq!(status(&self.ui), "Checking the theme file...");
        let jobs = self.jobs();
        assert!(matches!(&jobs[..], [Job::Import(file)] if file.name() == "x.toml"));
        self.answer(Answer::Import(outcome));
        status(&self.ui)
    }
}

fn id(name: &str) -> ThemeId {
    ThemeId::new(name).unwrap()
}

#[test]
fn without_the_worker_the_page_only_exports() {
    let mut ui = ui(|| Some(look()), "en");
    let nodes = ui.semantics();
    let buttons = nodes.iter().filter(|n| n.role == SemanticRole::Button);
    assert_eq!(buttons.count(), 1);
    assert_eq!(ui.next_timer(), None);
    press(&mut ui, "Export to a file...");
    assert!(ui.take_pick().unwrap().save);
}

#[test]
fn a_press_on_a_theme_only_puts_it_on_trial() {
    let mut page = Themes::new(&["mine", "calm-sea"]);
    // Nothing runs while nothing is asked.
    assert_eq!(page.ui.next_timer(), None);
    for (button, look, name) in [
        (
            "High contrast",
            Look::Bundled(Theme::HighContrast),
            "high-contrast",
        ),
        ("calm-sea", Look::Saved(id("calm-sea")), "calm-sea"),
    ] {
        press(&mut page.ui, button);
        // A second press waits for the first.
        press(&mut page.ui, "mine");
        let jobs = page.jobs();
        assert!(matches!(jobs[..], [Job::Try(l)] if l == look), "{jobs:?}");
        page.answer(Answer::Try(look, Trial::Shown));
        assert!(status(&page.ui).starts_with(&format!("Trying {name}.")));
        assert_eq!(page.ui.next_timer(), None);
    }
    // A theme deleted meanwhile leaves the page.
    press(&mut page.ui, "mine");
    page.jobs();
    page.answer(Answer::Try(Look::Saved(id("mine")), Trial::Missing));
    assert!(matches!(page.jobs()[..], [Job::List]));
    page.answer(Answer::List(Some(vec![id("calm-sea")])));
    assert_eq!(status(&page.ui), "mine is no longer saved.");
    assert!(page.ui.semantics().iter().all(|n| n.name != "mine"));
}

#[test]
fn an_import_lists_the_theme_and_never_shows_it() {
    let mut page = Themes::new(&[]);
    let text = page.import(Outcome::Saved(id("calm-sea")));
    assert_eq!(text, "calm-sea is added. Press it to try it.");
    assert!(matches!(page.jobs()[..], [Job::List]));
    page.answer(Answer::List(Some(vec![id("calm-sea")])));
    assert_eq!(status(&page.ui), text);
    assert!(page.ui.semantics().iter().any(|n| n.name == "calm-sea"));
    assert!(page.jobs().is_empty());
}

#[test]
fn a_press_while_the_list_is_read_again_is_not_lost() {
    let mut page = Themes::new(&["mine"]);
    page.import(Outcome::Exists(id("mine")));
    assert!(matches!(page.jobs()[..], [Job::List]));
    press(&mut page.ui, "Import a theme...");
    assert_eq!(page.ui.take_pick(), None);
    page.answer(Answer::List(Some(vec![id("mine")])));
    assert!(!page.ui.take_pick().unwrap().save);
    assert_eq!(status(&page.ui), "");
}

#[test]
fn every_failed_import_says_why_and_changes_nothing() {
    let mut page = Themes::new(&["mine"]);
    for (outcome, text) in [
        (Outcome::Full, "You have 8 saved themes"),
        (Outcome::Unreadable, "The file could not be read"),
        (Outcome::Failed, "The theme could not be added"),
        (Outcome::Rejected(Rejection::Syntax), "This file is not a"),
        (Outcome::Rejected(Rejection::Contrast), "This theme's texts"),
        (
            Outcome::Rejected(Rejection::ReservedColour),
            "This theme uses a colour",
        ),
        (
            Outcome::Rejected(Rejection::FileTooLarge),
            "This file is too large",
        ),
    ] {
        let status = page.import(outcome);
        assert!(status.starts_with(text), "{status}");
        assert!(page.jobs().is_empty());
    }
    assert!(
        page.import(Outcome::Exists(id("mine")))
            .starts_with("mine is already saved")
    );
}

#[test]
fn a_full_page_fits_its_smallest_window_in_every_language() {
    let long = [id(&"w".repeat(32)); 8];
    for language in ["en", "sv", "de", "fr"] {
        let calls = Calls::default();
        calls
            .0
            .lock()
            .unwrap()
            .1
            .push(Answer::List(Some(long.into())));
        let logs = Some(LogCalls::default());
        let mut ui = open_with(|| Some(look()), Some(calls), logs, language);
        ui.tick(std::time::Duration::ZERO);
        ui.tick(std::time::Duration::from_secs(1));
        let nodes = ui.semantics();
        for node in &nodes {
            let b = node.bounds;
            assert!(
                b.x + b.width <= THEMES.width as _ && b.y + b.height <= THEMES.height as _,
                "{language}: {node:?}"
            );
        }
        let button = |n: &&SemanticNode| n.role == SemanticRole::Button;
        assert_eq!(nodes.iter().filter(button).count(), 15);
    }
}

/// The page Logs, just opened.
struct LogPage {
    ui: Ui<Page<ReadLook, Calls, LogCalls>>,
    calls: LogCalls,
    now: std::time::Duration,
}

impl LogPage {
    fn new(language: &str) -> Self {
        let calls = LogCalls::default();
        let look: ReadLook = || Some(look());
        let mut ui = open_with(look, None, Some(calls.clone()), language);
        // Nothing is asked before the page is open.
        assert_eq!(ui.next_timer(), None);
        let name = ui.semantics().into_iter().rev();
        let name = { name }.filter(|n| n.role == SemanticRole::Button).nth(1);
        press(&mut ui, &name.unwrap().name);
        Self {
            ui,
            calls,
            now: std::time::Duration::ZERO,
        }
    }

    fn jobs(&self) -> Vec<logs::Request> {
        std::mem::take(&mut self.calls.0.lock().unwrap().0)
    }

    fn answer(&mut self, answer: Option<logs::Answer>) -> String {
        self.calls.0.lock().unwrap().1.push(answer);
        self.ui.tick(self.now);
        self.now += std::time::Duration::from_secs(1);
        self.ui.tick(self.now);
        assert!(self.calls.0.lock().unwrap().1.is_empty(), "not polled");
        status(&self.ui)
    }

    fn on(&self) -> (bool, bool) {
        let nodes = self.ui.semantics();
        let mut boxes = nodes.iter().filter_map(|n| Some((n.checked?, n.disabled)));
        let found = boxes.next().unwrap();
        assert_eq!(boxes.next(), None);
        found
    }
}

const SWITCH: &str = "Log what the hardware does";

fn press_switch(page: &mut LogPage) {
    let nodes = page.ui.semantics();
    let at = nodes.iter().find(|n| n.name == SWITCH).unwrap().bounds;
    let (x, y) = ((at.x + at.width / 2) as i32, (at.y + at.height / 2) as i32);
    page.ui.pointer(x, y, Pointer::Press(Button::Primary));
    page.ui.pointer(x, y, Pointer::Release(Button::Primary));
}

#[test]
fn the_switch_shows_what_the_log_does() {
    use logs::{Answer::*, Request};
    let mut page = LogPage::new("en");
    assert_eq!(page.jobs(), [Request::State]);
    assert_eq!(page.on(), (false, true), "unknown: no switch to press");
    assert_eq!(page.answer(Some(State(Some(true)))), "");
    assert_eq!(page.on(), (true, false));
    assert_eq!(page.ui.next_timer(), None);

    for (answer, text, on) in [
        // It shows what is, not what was asked for.
        (
            Some(Turned {
                done: false,
                kept: false,
            }),
            "The hardware log could not",
            true,
        ),
        (None, "The log service does not answer", true),
        (
            Some(Turned {
                done: true,
                kept: false,
            }),
            "This applies now, but",
            false,
        ),
    ] {
        press_switch(&mut page);
        // A second press waits for no one.
        press_switch(&mut page);
        assert_eq!(page.jobs(), [Request::Turn(false)]);
        let status = page.answer(answer);
        assert!(status.starts_with(text), "{status}");
        assert_eq!(page.on(), (on, false));
    }
    press_switch(&mut page);
    assert_eq!(page.jobs(), [Request::Turn(true)]);
    let done = Turned {
        done: true,
        kept: true,
    };
    assert_eq!(page.answer(Some(done)), "");
    assert_eq!(page.on(), (true, false));
}

#[test]
fn a_save_is_asked_for_once_and_says_how_it_went() {
    use logs::{Answer, Request};
    let mut page = LogPage::new("en");
    page.jobs();
    // The state is not here yet: the press waits for it.
    press(&mut page.ui, "Save the logs");
    assert!(page.jobs().is_empty());
    let saving = "Saving the logs. Leave the USB stick in...";
    assert_eq!(page.answer(Some(Answer::State(Some(true)))), saving);
    let name = logs::Name::new(b"asus-20261223-114700.txt").unwrap();
    let mut answers = vec![(
        Ok(name),
        "Saved on the USB stick as asus-20261223-114700.txt",
    )];
    answers.extend([
        (Err(Trouble::NoPartition), "No USB stick has a partition"),
        (Err(Trouble::TwoPartitions), "More than one partition"),
        (Err(Trouble::Unusable), "The USB stick could not be used"),
        (Err(Trouble::NoAnswer), "The USB stick did not answer"),
        (Err(Trouble::Busy), "The logs are being saved already"),
        (Err(Trouble::UsbOff), "USB is turned off"),
        (Err(Trouble::Other), "The logs could not be saved"),
    ]);
    for (answer, text) in answers {
        // The first is the one that waited; more presses while it runs change nothing.
        press(&mut page.ui, "Save the logs");
        assert_eq!(page.jobs(), [Request::Save]);
        assert_eq!(status(&page.ui), saving);
        let status = page.answer(Some(Answer::Save(answer)));
        assert!(status.starts_with(text), "{status}");
    }
}

#[test]
fn the_logs_page_fits_and_warns_before_a_save_in_every_language() {
    for language in ["en", "sv", "de", "fr"] {
        let mut page = LogPage::new(language);
        let state = Some(logs::Answer::State(Some(true)));
        page.answer(state);
        let nodes = page.ui.semantics();
        for node in &nodes {
            let b = node.bounds;
            assert!(
                b.x + b.width <= THEMES.width as _ && b.y + b.height <= THEMES.height as _,
                "{language}: {node:?}"
            );
        }
        // About 66 letters fit on a line of the smallest window, and a line is 22 high.
        for label in nodes.iter().filter(|n| n.role == SemanticRole::Label) {
            let lines = label.name.chars().count().div_ceil(62);
            let height = label.bounds.height as usize;
            assert!(lines * 22 <= height, "{language}: {}", label.name);
        }
        let usb = |n: &SemanticNode| n.role == SemanticRole::Label && n.name.contains("USB");
        assert_eq!(nodes.iter().filter(|n| usb(n)).count(), 2, "{language}");
    }
}
