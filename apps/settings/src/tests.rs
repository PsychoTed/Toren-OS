// SPDX-License-Identifier: MIT OR Apache-2.0
//! The page without a window, and exported files read back by the settings
//! service's own strict parser.

use crate::appearance::{Answer, Job, Page, Worker};
use crate::display::Display;
use crate::drivers::{Drivers, Told};
use crate::export::{snapshot, theme_file};
use crate::locale::Locale;
use crate::network::Network;
use crate::protections::{Protections, Wishes};
use crate::security::{self, Security};
use crate::theme;
use crate::time::{Reading, Time};
use crate::updates::Updates;
use std::sync::{Arc, Mutex};
use toren_gui::Size;
use toren_gui::app::*;
use toren_gui_proto::drivers::{self as driver, Allowed, Kind, State, Work, why};
use toren_settings::import::{Look, Outcome, Trial};
use toren_settings::logs::{self, Trouble};
use toren_settings::reader::Rejection;
use toren_settings::{
    Barrier, Branches, HardwareClock, Key, NetworkCards, Resolution, Scale, Theme, ThemeId,
    ThemeResult, Threads, Value, Values, defaults,
};
use toren_time::Zone;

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

/// The title bar that the toolkit adds.
const HEADER: usize = 40;
/// The smallest windows the page asks for.
const THEMES: Size = Size {
    width: 784,
    height: 590 + HEADER,
};
const EXPORT_ONLY: Size = Size {
    width: 420,
    height: 300 + HEADER,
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
    let time = logs
        .clone()
        .map(|calls| Time::new(calls, || Reading::UNKNOWN));
    open_page(look, worker, time, logs, language)
}

fn open_page<L: Fn() -> Option<Values>>(
    look: L,
    worker: Option<Calls>,
    time: Option<Time<LogCalls>>,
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
    let now = Arc::new(Mutex::new(("en", Layout::Us)));
    let locale = logs.clone().map(|calls| locale(calls, now));
    Ui::new(
        Page::new(
            look,
            worker,
            None,
            time,
            locale,
            (None, None, None),
            (logs, None),
        ),
        environment,
        size,
    )
    .unwrap()
}

fn ui<L: Fn() -> Option<Values>>(look: L, language: &str) -> Ui<Page<L, Calls, LogCalls>> {
    open(look, None, language)
}

fn press<A: App>(ui: &mut Ui<A>, name: &str) {
    let nodes = ui.semantics();
    let button = nodes.iter().find(|n| {
        matches!(n.role, SemanticRole::Button | SemanticRole::ListItem) && n.name == name
    });
    let at = button.unwrap_or_else(|| panic!("no {name:?}")).bounds;
    let (x, y) = ((at.x + at.width / 2) as i32, (at.y + at.height / 2) as i32);
    ui.pointer(x, y, Pointer::Press(Button::Primary));
    ui.pointer(x, y, Pointer::Release(Button::Primary));
}

fn press_export<L: Fn() -> Option<Values>>(ui: &mut Ui<Page<L, Calls, LogCalls>>) {
    let export = buttons(ui).pop().unwrap();
    press(ui, &export.name);
}

/// The page's own buttons, without the three of the window.
fn buttons<A: App>(ui: &Ui<A>) -> Vec<SemanticNode> {
    let nodes = ui.semantics().into_iter();
    let mut buttons: Vec<_> = nodes.filter(|n| n.role == SemanticRole::Button).collect();
    buttons.truncate(buttons.len() - 3);
    buttons
}

/// The rows of the sidebar, or of the list beside it.
fn list_rows<A: App>(ui: &Ui<A>, sidebar: bool) -> Vec<SemanticNode> {
    let nodes = ui.semantics().into_iter();
    let nodes = nodes.filter(|n| n.role == SemanticRole::ListItem);
    nodes.filter(|n| (n.bounds.x == 0) == sidebar).collect()
}

/// Press this row of the sidebar.
fn go<A: App>(ui: &mut Ui<A>, page: usize) {
    let name = list_rows(ui, true)[page].name.clone();
    press(ui, &name);
}

fn status<L: Fn() -> Option<Values>>(ui: &Ui<Page<L, Calls, LogCalls>>) -> String {
    let nodes = ui.semantics();
    let status = nodes.iter().find(|n| n.role == SemanticRole::Status);
    status.map(|n| n.name.clone()).unwrap_or_default()
}

/// The list is a window of the system, which this page only opens.
#[test]
fn the_page_about_apps_opens_the_list_of_rights() {
    let logs = Some(LogCalls::default());
    let mut ui = open_with(|| Some(look()), None, logs, "en");
    press(&mut ui, "App permissions");
    press(&mut ui, "Show all apps");
    let wanted = ui.take_pick().unwrap();
    assert!(wanted.rights && !wanted.in_app && wanted.name.is_empty());
    ui.set_opened_in_app(Err(PickError::Failed));
    assert_eq!(status(&ui), "The window could not be opened. Try again.");
    press(&mut ui, "Show all apps");
    assert!(ui.take_pick().is_some());
    ui.set_opened_in_app(Ok(()));
    assert_eq!(status(&ui), "");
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
    assert_eq!(buttons(&ui).len(), 1);
    assert_eq!(ui.next_timer(), None);
    press(&mut ui, "Export to a file...");
    assert!(ui.take_pick().unwrap().save);
}

#[test]
fn the_card_of_the_theme_in_use_follows_the_desktop() {
    let mut page = Themes::new(&["mine"]);
    let chosen = |page: &Themes| {
        let cards = buttons(&page.ui).into_iter().filter(|n| n.selected);
        cards.map(|n| n.name).collect::<Vec<_>>()
    };
    assert_eq!(chosen(&page), ["Night"]);
    let day = toren_settings::DAY;
    let mut shown = Palette::NIGHT;
    shown.background = day.background;
    page.ui.set_palette(shown);
    assert!(chosen(&page).is_empty(), "a theme of the user's own");
    page.ui.set_palette(palette(&day));
    assert_eq!(chosen(&page), ["Day"]);
}

/// The toolkit has a type of its own for the same colours.
fn palette(p: &toren_settings::Palette) -> Palette {
    let mut shown = Palette::NIGHT;
    shown.background = p.background;
    shown.surface = p.surface;
    shown.surface_raised = p.surface_raised;
    shown.text = p.text;
    shown.text_bright = p.text_bright;
    shown.text_dim = p.text_dim;
    shown.accent = p.accent;
    shown.ok = p.ok;
    shown.warning = p.warning;
    shown.error = p.error;
    shown
}

#[test]
fn the_arrows_go_through_the_pages_and_enter_goes_into_the_list_of_cities() {
    let mut ui = open_with(|| Some(look()), None, Some(LogCalls::default()), "en");
    let open = |ui: &Ui<_>| list_rows(ui, true).into_iter().position(|n| n.selected);
    let key = |ui: &mut Ui<_>, code| {
        ui.key(code, true);
        ui.key(code, false);
    };
    go(&mut ui, 0);
    for page in 1..=3 {
        key(&mut ui, DOWN);
        assert_eq!(open(&ui), Some(page));
    }
    key(&mut ui, scancode::ARROW_UP);
    key(&mut ui, scancode::ARROW_UP);
    key(&mut ui, ENTER);
    key(&mut ui, DOWN);
    assert_eq!(open(&ui), Some(1), "the arrow moved in the cities");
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
        let status = nodes.iter().find(|n| n.role == SemanticRole::Status);
        assert!(status.unwrap().bounds.height >= 44, "two lines: {status:?}");
        // Three bundled themes, eight saved ones, Import and Export.
        assert_eq!(buttons(&ui).len(), 13);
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
        go(&mut ui, 4);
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
        // About 59 letters fit on a line of the smallest window, and a line is 22 high.
        for label in nodes.iter().filter(|n| n.role == SemanticRole::Label) {
            let lines = label.name.chars().count().div_ceil(59);
            let height = label.bounds.height as usize;
            assert!(lines * 22 <= height, "{language}: {}", label.name);
        }
        let usb = |n: &SemanticNode| n.role == SemanticRole::Label && n.name.contains("USB");
        assert_eq!(nodes.iter().filter(|n| usb(n)).count(), 2, "{language}");
    }
}

/// The page Date and time, just opened, on a winter evening in Stockholm.
struct TimePage {
    ui: Ui<Page<ReadLook, Calls, LogCalls>>,
    calls: LogCalls,
    settings: Arc<Mutex<Option<(Zone, bool)>>>,
    now: std::time::Duration,
}

/// 2026-12-23 18:05:55 in Stockholm.
const EVENING: i64 = 1_798_045_555;

impl TimePage {
    fn new(language: &'static str) -> Self {
        let calls = LogCalls::default();
        let stockholm = Zone::from_name("Europe/Stockholm").unwrap();
        let settings = Arc::new(Mutex::new(Some((stockholm, false))));
        let kept = settings.clone();
        let time = Time::new(calls.clone(), move || {
            let settings = *kept.lock().unwrap();
            Reading {
                settings,
                now: settings.map(|(zone, _)| zone.date_time(EVENING)),
                unix: Some(EVENING),
                language,
            }
        });
        let look: ReadLook = || Some(look());
        let logs = Some(LogCalls::default());
        let mut ui = open_page(look, None, Some(time), logs, language);
        assert_eq!(ui.next_timer(), None);
        go(&mut ui, 1);
        let now = std::time::Duration::ZERO;
        Self {
            ui,
            calls,
            settings,
            now,
        }
    }

    fn key(&mut self, code: u16) {
        self.ui.key(code, true);
        self.ui.key(code, false);
    }

    /// Lower case letters and spaces on a US keyboard.
    fn write(&mut self, text: &str) {
        for ch in text.chars() {
            let rows = [
                (16, "qwertyuiop"),
                (30, "asdfghjkl"),
                (44, "zxcvbnm"),
                (57, " "),
            ];
            let found = rows
                .iter()
                .find_map(|(first, row)| Some(first + row.find(ch)? as u16));
            self.key(found.unwrap());
        }
    }

    fn rows(&self) -> Vec<SemanticNode> {
        list_rows(&self.ui, false)
    }

    fn chosen(&self) -> String {
        let row = self.rows().into_iter().find(|n| n.selected);
        row.map(|n| n.name).unwrap_or_default()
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

    fn shows(&self, text: &str) -> bool {
        self.ui.semantics().iter().any(|n| n.name == text)
    }
}

const ENTER: u16 = 28;
const BACKSPACE: u16 = 14;
const ESCAPE: u16 = 1;
const DOWN: u16 = scancode::ARROW_DOWN;

#[test]
fn the_user_types_a_city_and_presses_enter() {
    use logs::{Answer, Request};
    let mut page = TimePage::new("sv");
    assert!(page.shows("2026-12-23 18:05:55"));
    assert!(page.shows("Stockholm, Sverige (+01:00)"));
    assert!(page.chosen().starts_with("Stockholm"), "{}", page.chosen());

    page.write("new y");
    assert!(page.chosen().starts_with("New York"), "{}", page.chosen());
    page.key(ENTER);
    let new_york = Zone::from_name("America/New_York").unwrap();
    assert_eq!(page.jobs(), [Request::Zone(new_york)]);
    // One request at a time.
    page.key(ENTER);
    assert!(page.jobs().is_empty());
    *page.settings.lock().unwrap() = Some((new_york, false));
    let status = page.answer(Some(Answer::Setting(true)));
    assert_eq!(status, "Toren visar nu tiden i New York.");
    assert!(page.shows("2026-12-23 12:05:55"));
    assert!(page.shows("New York, USA (-05:00)"));

    for answer in [Some(Answer::Setting(false)), None] {
        page.key(DOWN);
        press(&mut page.ui, "Använd staden");
        assert_eq!(page.jobs().len(), 1);
        let status = page.answer(answer);
        assert!(status.starts_with("Valet kunde inte sparas"), "{status}");
    }
}

#[test]
fn a_search_finds_what_a_user_writes() {
    for (language, text, city) in [
        ("en", "stockh", "Stockholm"),
        // A country, in the user's language or in English.
        ("sv", "tyskl", "Berlin"),
        ("sv", "germany", "Berlin"),
        // Without the marks, and by the second word.
        ("de", "zuri", "Zürich"),
        ("en", "angeles", "Los Angeles"),
        ("sv", "copenh", "Köpenhamn"),
        ("en", "utc", "UTC"),
    ] {
        let mut page = TimePage::new(language);
        page.write(text);
        let rows = page.rows();
        let found = rows.iter().any(|n| n.name.starts_with(city));
        assert!(found, "{language} {text}: {rows:?}");
        assert!(rows[0].position.unwrap().1 < 8, "{text}: {:?}", rows[0]);
    }
    let mut page = TimePage::new("en");
    page.write("tockh");
    assert!(page.rows().is_empty(), "only from the start of a word");
    page.key(ENTER);
    press(&mut page.ui, "Use this city");
    assert!(page.jobs().is_empty());
    page.key(BACKSPACE);
    assert!(page.rows().is_empty());
    page.key(ESCAPE);
    assert!(page.chosen().starts_with("Stockholm"));
}

#[test]
fn every_place_has_a_name_and_a_zone_of_its_own() {
    for language in ["en", "sv", "de", "fr"] {
        let places = crate::places::places(language);
        assert_eq!(places.len(), 419);
        let mut zones: Vec<_> = places.iter().map(|p| p.zone.raw()).collect();
        zones.sort_unstable();
        zones.dedup();
        assert_eq!(zones.len(), places.len());
        for place in &places {
            assert!(!place.city.is_empty());
            assert_eq!(place.country.is_empty(), place.zone == Zone::UTC);
        }
    }
}

#[test]
fn the_options_open_on_the_same_page() {
    use logs::{Answer, Request};
    const CLOCK: &str = "This computer's own clock shows local time";
    let mut page = TimePage::new("en");
    assert!(!page.shows(CLOCK));
    press(&mut page.ui, "More options");
    let nodes = page.ui.semantics();
    let at = nodes.iter().find(|n| n.name == CLOCK).unwrap();
    assert_eq!((at.checked, at.disabled), (Some(false), false));
    let at = at.bounds;
    let (x, y) = ((at.x + at.width / 2) as i32, (at.y + at.height / 2) as i32);
    page.ui.pointer(x, y, Pointer::Press(Button::Primary));
    page.ui.pointer(x, y, Pointer::Release(Button::Primary));
    assert_eq!(page.jobs(), [Request::HardwareClock(HardwareClock::Local)]);
    page.settings.lock().unwrap().as_mut().unwrap().1 = true;
    assert_eq!(page.answer(Some(Answer::Setting(true))), "");
    let nodes = page.ui.semantics();
    let clock = nodes.iter().find(|n| n.name == CLOCK).unwrap();
    assert_eq!(clock.checked, Some(true));
    press(&mut page.ui, "More options");
    assert!(!page.shows(CLOCK));
}

#[test]
fn without_the_settings_service_the_time_page_says_so() {
    let mut page = TimePage::new("en");
    *page.settings.lock().unwrap() = None;
    press(&mut page.ui, "Logs");
    press(&mut page.ui, "Date and time");
    let status = status(&page.ui);
    assert!(status.starts_with("The settings service"), "{status}");
    press(&mut page.ui, "More options");
    let nodes = page.ui.semantics();
    let clock = nodes.iter().find(|n| n.checked.is_some()).unwrap();
    assert!(clock.disabled, "unknown: nothing to press");
}

#[test]
fn the_time_page_fits_in_every_language() {
    for language in ["en", "sv", "de", "fr"] {
        let mut page = TimePage::new(language);
        let more = buttons(&page.ui).pop().unwrap();
        press(&mut page.ui, &more.name);
        assert!(page.rows().len() >= 3, "{language}: {}", page.rows().len());
        let nodes = page.ui.semantics();
        for node in &nodes {
            let b = node.bounds;
            assert!(
                b.x + b.width <= THEMES.width as _ && b.y + b.height <= THEMES.height as _,
                "{language}: {node:?}"
            );
        }
        for label in nodes.iter().filter(|n| n.role == SemanticRole::Label) {
            let lines = label.name.chars().count().div_ceil(59);
            let height = label.bounds.height as usize;
            assert!(lines * 22 <= height, "{language}: {}", label.name);
        }
    }
}

type Now = Arc<Mutex<(&'static str, Layout)>>;

fn locale(calls: LogCalls, now: Now) -> Locale<LogCalls> {
    Locale::new(calls, move || *now.lock().unwrap())
}

/// The page Language and keyboard, opened from the Apps menu.
struct LocalePage {
    ui: Ui<Page<ReadLook, Calls, LogCalls>>,
    calls: LogCalls,
    now: Now,
    time: std::time::Duration,
}

impl LocalePage {
    fn new(language: &'static str) -> Self {
        let calls = LogCalls::default();
        let now = Arc::new(Mutex::new((language, Layout::Us)));
        let environment = Environment {
            language,
            translations: &crate::TRANSLATIONS,
            keyboard: Layout::Us,
            palette: Palette::NIGHT,
            fonts: Vec::new(),
        };
        let look: ReadLook = || Some(look());
        let other = LogCalls::default();
        let time = Time::new(other.clone(), || Reading::UNKNOWN);
        let locale = locale(calls.clone(), now.clone());
        let page = Page::new(
            look,
            None,
            None,
            Some(time),
            Some(locale),
            (None, None, None),
            (Some(other), None),
        );
        let mut ui = Ui::new(page, environment, THEMES).unwrap();
        ui.set_page("localisation");
        Self {
            ui,
            calls,
            now,
            time: std::time::Duration::ZERO,
        }
    }

    fn jobs(&self) -> Vec<logs::Request> {
        std::mem::take(&mut self.calls.0.lock().unwrap().0)
    }

    fn answer(&mut self, answer: Option<logs::Answer>) -> String {
        self.calls.0.lock().unwrap().1.push(answer);
        self.ui.tick(self.time);
        self.time += std::time::Duration::from_secs(1);
        self.ui.tick(self.time);
        assert!(self.calls.0.lock().unwrap().1.is_empty(), "not polled");
        status(&self.ui)
    }

    /// What the window does when the settings service tells of a change.
    fn follow(&mut self, language: &'static str, layout: Layout) {
        *self.now.lock().unwrap() = (language, layout);
        self.ui.set_keyboard(layout);
        self.ui.set_language(language).unwrap();
    }

    fn selected(&self) -> Vec<String> {
        let nodes = self.ui.semantics().into_iter();
        let nodes = nodes.filter(|n| n.role == SemanticRole::Button && n.selected);
        nodes.map(|n| n.name).collect()
    }

    fn key(&mut self, code: u16) {
        self.ui.key(code, true);
        self.ui.key(code, false);
    }

    fn shows(&self, text: &str) -> bool {
        self.ui.semantics().iter().any(|n| n.name == text)
    }
}

#[test]
fn a_press_saves_the_layout_and_the_window_follows() {
    use logs::{Answer, Request};
    use toren_settings::{Keymap, Language};
    let mut page = LocalePage::new("en");
    assert_eq!(page.selected(), ["English", "US English"]);
    // The key right of P.
    page.key(0x1a);
    assert!(page.shows("Type here to try the keyboard: [|"));
    page.key(BACKSPACE);

    press(&mut page.ui, "Swedish");
    assert_eq!(page.jobs(), [Request::Keymap(Keymap::Swedish)]);
    // A press meanwhile is done after it.
    press(&mut page.ui, "Svenska");
    assert!(page.jobs().is_empty());
    assert_eq!(page.answer(Some(Answer::Setting(true))), "");
    assert_eq!(page.jobs(), [Request::Language(Language::Swedish)]);
    assert_eq!(page.answer(Some(Answer::Setting(true))), "");

    page.follow("sv", Layout::Swedish);
    assert_eq!(page.selected(), ["Svenska", "Svensk"]);
    page.key(0x1a);
    assert!(page.shows("Skriv här för att pröva tangentbordet: å|"));
    for answer in [Some(Answer::Setting(false)), None] {
        press(&mut page.ui, "Amerikansk");
        let status = page.answer(answer);
        assert!(status.starts_with("Valet kunde inte sparas"), "{status}");
    }
}

#[test]
fn only_the_menu_entry_for_the_language_opens_its_page() {
    let mut ui = open_with(|| Some(look()), None, Some(LogCalls::default()), "en");
    let mut selected = |page| {
        ui.set_page(page);
        let mut nodes = ui.semantics().into_iter();
        nodes.find(|n| n.selected).unwrap().name
    };
    assert_eq!(selected(""), "Appearance");
    assert_eq!(selected("appearance"), "Appearance");
    assert_eq!(selected("localisation"), "Language and keyboard");
}

#[test]
fn the_language_page_fits_in_every_language() {
    for language in ["en", "sv", "de", "fr"] {
        let mut page = LocalePage::new(language);
        for _ in 0..40 {
            page.key(0x32);
        }
        let nodes = page.ui.semantics();
        for node in &nodes {
            let b = node.bounds;
            assert!(
                b.x + b.width <= THEMES.width as _ && b.y + b.height <= THEMES.height as _,
                "{language}: {node:?}"
            );
        }
        for label in nodes.iter().filter(|n| n.role == SemanticRole::Label) {
            let lines = label.name.chars().count().div_ceil(59);
            let height = label.bounds.height as usize;
            assert!(lines * 22 <= height, "{language}: {}", label.name);
        }
    }
}

/// The page Display, with every other page there is.
struct DisplayPage {
    ui: Ui<Page<ReadLook, Calls, LogCalls>>,
    calls: Calls,
    now: Arc<Mutex<Option<(Scale, Resolution)>>>,
    time: std::time::Duration,
}

impl DisplayPage {
    fn new(language: &'static str, now: Option<(Scale, Resolution)>) -> Self {
        let environment = Environment {
            language,
            translations: &crate::TRANSLATIONS,
            keyboard: Layout::Us,
            palette: Palette::NIGHT,
            fonts: Vec::new(),
        };
        let (calls, now) = (Calls::default(), Arc::new(Mutex::new(now)));
        let shown = now.clone();
        let display = Display::new(calls.clone(), move || *shown.lock().unwrap());
        let logs = LogCalls::default();
        let time = Time::new(logs.clone(), || Reading::UNKNOWN);
        let locale = locale(logs.clone(), Arc::new(Mutex::new(("en", Layout::Us))));
        let network = Network::new(Wishes::new(logs.clone(), || None));
        let look: ReadLook = || Some(look());
        let page = Page::new(
            look,
            Some(Calls::default()),
            Some(display),
            Some(time),
            Some(locale),
            (Some(network), None, None),
            (Some(logs), None),
        );
        let mut ui = Ui::new(page, environment, THEMES).unwrap();
        go(&mut ui, 1);
        ui.set_screen(3840, 2160);
        Self {
            ui,
            calls,
            now,
            time: std::time::Duration::ZERO,
        }
    }

    fn asked(&self) -> Vec<Value> {
        let jobs = std::mem::take(&mut self.calls.0.lock().unwrap().0);
        let value = |job| match job {
            Job::Display(value) => value,
            other => panic!("{other:?}"),
        };
        jobs.into_iter().map(value).collect()
    }

    /// A second passes.
    fn wait(&mut self) {
        self.ui.tick(self.time);
        self.time += std::time::Duration::from_secs(1);
        self.ui.tick(self.time);
    }

    fn answer(&mut self, shown: bool) -> String {
        self.calls.0.lock().unwrap().1.push(Answer::Display(shown));
        self.wait();
        assert!(self.calls.0.lock().unwrap().1.is_empty(), "not polled");
        status(&self.ui)
    }

    /// The chosen size and resolution.
    fn chosen(&self) -> Vec<String> {
        let nodes = self.ui.semantics().into_iter();
        let nodes = nodes.filter(|n| n.role == SemanticRole::Button && n.selected);
        nodes.map(|n| n.name).collect()
    }
}

#[test]
fn a_press_on_a_size_tries_it_and_the_page_follows_the_desktop() {
    let percent = |n| Value::Scale(Scale::percent(n).unwrap());
    let shown = |scale, part| Some((scale, Resolution::percent(part).unwrap()));
    let (large, larger) = (Scale::percent(150).unwrap(), Scale::percent(200).unwrap());
    let whole = "3840 \u{d7} 2160";
    let mut page = DisplayPage::new("en", shown(Scale::AUTO, 100));
    assert_eq!(page.chosen(), ["Automatic", whole]);
    press(&mut page.ui, "150 %");
    assert_eq!(page.asked(), [percent(150)]);
    // Presses meanwhile: the last one is done after it.
    press(&mut page.ui, "175 %");
    press(&mut page.ui, "200 %");
    assert!(page.asked().is_empty());
    *page.now.lock().unwrap() = shown(large, 100);
    assert_eq!(page.answer(true), "");
    assert_eq!(page.chosen(), ["150 %", whole]);
    assert_eq!(page.asked(), [percent(200)]);
    *page.now.lock().unwrap() = shown(larger, 100);
    assert_eq!(page.answer(true), "");
    assert_eq!(page.chosen(), ["200 %", whole]);
    // Nobody has answered the desktop's question.
    *page.now.lock().unwrap() = shown(Scale::AUTO, 100);
    page.wait();
    assert_eq!(page.chosen(), ["Automatic", whole]);

    press(&mut page.ui, "125 %");
    let failed = "It could not be changed. Try again.";
    assert_eq!(page.answer(false), failed);
    press(&mut page.ui, "125 %");
    assert_eq!(status(&page.ui), "");
    page.answer(true);
    page.asked();

    press(&mut page.ui, "1920 \u{d7} 1080");
    let half = Resolution::percent(50).unwrap();
    assert_eq!(page.asked(), [Value::Resolution(half)]);
    *page.now.lock().unwrap() = shown(Scale::AUTO, 50);
    assert_eq!(page.answer(true), "");
    assert_eq!(page.chosen(), ["Automatic", "1920 \u{d7} 1080"]);
}

#[test]
fn without_the_settings_service_the_display_page_says_so() {
    let page = DisplayPage::new("en", None);
    assert!(page.chosen().is_empty());
    assert!(status(&page.ui).starts_with("The settings service does not answer"));
}

#[test]
fn the_display_page_fits_in_every_language() {
    for language in ["en", "sv", "de", "fr"] {
        let page = DisplayPage::new(language, Some((Scale::AUTO, Resolution::FULL)));
        let nodes = page.ui.semantics();
        for node in &nodes {
            let b = node.bounds;
            assert!(
                b.x + b.width <= THEMES.width as _ && b.y + b.height <= THEMES.height as _,
                "{language}: {node:?}"
            );
            let lines = node.name.chars().count().div_ceil(match node.role {
                SemanticRole::Label => 59,
                // The window's own buttons are signs.
                SemanticRole::Button if b.y > 0 => (b.width as usize - 8) / 8,
                _ => continue,
            });
            assert!(lines * 22 <= b.height as usize, "{language}: {node:?}");
        }
    }
}

/// The page Network or Security, with nothing else but Appearance and Logs.
struct ProtectionPage {
    ui: Ui<Page<ReadLook, Calls, LogCalls>>,
    calls: LogCalls,
    /// What the settings service says.
    saved: Arc<Mutex<Option<Protections>>>,
    time: std::time::Duration,
}

/// As on a new installation.
const NEW: Protections = Protections {
    threads: Threads::Guard,
    barrier: Barrier::On,
    branches: Branches::Guard,
    cards: NetworkCards::All,
};

impl ProtectionPage {
    fn new(language: &'static str, saved: Option<Protections>, facts: Option<u32>) -> Self {
        let environment = Environment {
            language,
            translations: &crate::TRANSLATIONS,
            keyboard: Layout::Us,
            palette: Palette::NIGHT,
            fonts: Vec::new(),
        };
        let (calls, saved) = (LogCalls::default(), Arc::new(Mutex::new(saved)));
        let read = saved.clone();
        let wishes = Wishes::new(calls.clone(), move || *read.lock().unwrap());
        let logs = Some(LogCalls::default());
        let look: ReadLook = || Some(look());
        let pages = match facts {
            None => (Some(Network::new(wishes)), None, None),
            Some(_) => (None, Some(Security::new(wishes)), None),
        };
        let page = Page::new(look, None, None, None, None, pages, (logs, None));
        let mut ui = Ui::new(page, environment, THEMES).unwrap();
        go(&mut ui, 1);
        let time = std::time::Duration::ZERO;
        let mut page = Self {
            ui,
            calls,
            saved,
            time,
        };
        if facts.is_some() {
            assert_eq!(page.jobs(), [logs::Request::Security]);
            page.answer(Some(logs::Answer::Security(facts)));
        }
        page
    }

    fn security(facts: u32) -> Self {
        Self::new("en", Some(NEW), Some(facts))
    }

    fn switch(&self) -> SemanticNode {
        let mut nodes = self.ui.semantics().into_iter();
        nodes.find(|n| n.checked.is_some()).unwrap()
    }

    fn press_at(&mut self, at: Rect) {
        let (x, y) = ((at.x + at.width / 2) as i32, (at.y + at.height / 2) as i32);
        self.ui.pointer(x, y, Pointer::Press(Button::Primary));
        self.ui.pointer(x, y, Pointer::Release(Button::Primary));
    }

    fn press(&mut self) {
        self.press_at(self.switch().bounds);
    }

    fn click(&mut self, name: &str) {
        let nodes = self.ui.semantics();
        let node = nodes
            .iter()
            .find(|n| n.name.starts_with(name) && !matches!(n.role, SemanticRole::Label));
        let node = node.unwrap_or_else(|| panic!("no {name}: {nodes:?}"));
        self.press_at(node.bounds);
    }

    /// The page about one protection.
    fn open(&mut self, name: &str) {
        self.click("Protections");
        self.click(name);
    }

    fn jobs(&self) -> Vec<logs::Request> {
        std::mem::take(&mut self.calls.0.lock().unwrap().0)
    }

    /// Let `seconds` pass.
    fn wait(&mut self, seconds: u64) -> String {
        for _ in 0..seconds {
            self.ui.tick(self.time);
            self.time += std::time::Duration::from_secs(1);
            self.ui.tick(self.time);
        }
        status(&self.ui)
    }

    fn answer(&mut self, answer: Option<logs::Answer>) -> String {
        self.calls.0.lock().unwrap().1.push(answer);
        let status = self.wait(1);
        assert!(self.calls.0.lock().unwrap().1.is_empty(), "not polled");
        status
    }

    fn save(&mut self, saved: Protections) {
        *self.saved.lock().unwrap() = Some(saved);
    }

    /// The buttons that show as chosen.
    fn chosen(&self) -> Vec<String> {
        let nodes = buttons(&self.ui).into_iter();
        nodes.filter(|n| n.selected).map(|n| n.name).collect()
    }

    fn says(&self, text: &str) -> bool {
        self.ui.semantics().iter().any(|n| n.name.contains(text))
    }
}

/// What a wish for only this asks for.
fn wish(change: impl Fn(&mut Protections)) -> logs::Request {
    let mut wish = Protections::UNKNOWN;
    change(&mut wish);
    logs::Request::Protection(wish.threads, wish.barrier, wish.branches, wish.cards)
}

const SAVED: &str = "Saved. It applies now.";
const SAVED_LATER: &str = "Saved. It applies from the next start.";
const NOT_SAVED: &str = "The choice could not be saved. Try again.";
const ASKS: &str = "Press Ctrl+Alt+Del and allow it there";

#[test]
fn the_network_switch_shows_what_is_saved() {
    use logs::{Answer, Protected};
    let mut page = ProtectionPage::new("en", Some(NEW), None);
    let shielded = Protections {
        cards: NetworkCards::Shielded,
        ..NEW
    };
    assert_eq!(page.switch().checked, Some(true));
    page.press();
    // A second press meanwhile does not ask again.
    page.press();
    let ask = |cards| [wish(|wish| wish.cards = cards)];
    assert_eq!(page.jobs(), ask(NetworkCards::Shielded));
    page.save(shielded);
    assert_eq!(page.answer(Some(Answer::Protection(Protected::Saved))), "");
    assert_eq!(page.jobs(), [logs::Request::Security]);
    // What the kernel says counts, not that it is saved.
    let facts = TWO_THREADS | security::ALL_CARDS << security::CARDS;
    assert_eq!(
        page.answer(Some(Answer::Security(Some(facts)))),
        SAVED_LATER
    );
    assert_eq!(page.switch().checked, Some(false));

    page.press();
    assert_eq!(page.jobs(), ask(NetworkCards::All));
    for answer in [Some(Answer::Protection(Protected::No)), None] {
        assert_eq!(page.answer(answer), NOT_SAVED);
        assert_eq!(page.switch().checked, Some(false));
        page.press();
    }
    // Less protection waits for the user, and the switch turns once they allowed it.
    let status = page.answer(Some(Answer::Protection(Protected::Asks)));
    assert!(status.starts_with(ASKS), "{status}");
    assert_eq!(page.switch().checked, Some(false));
    page.save(NEW);
    page.jobs();
    page.wait(2);
    assert_eq!(page.jobs(), [logs::Request::Security]);
    assert_eq!(page.answer(Some(Answer::Security(None))), SAVED_LATER);
    assert_eq!(page.switch().checked, Some(true));
}

#[test]
fn without_a_place_to_save_it_nothing_can_be_chosen() {
    for (saved, says) in [(Some(Protections::UNKNOWN), true), (None, false)] {
        let mut page = ProtectionPage::new("en", saved, None);
        assert!(page.switch().disabled);
        page.press();
        assert!(page.jobs().is_empty());
        assert_eq!(page.says("cannot be saved here"), says);

        let mut page = ProtectionPage::new("en", saved, Some(TWO_THREADS));
        page.click("Fast");
        assert!(page.chosen().is_empty() && !page.says("Save"));
        assert_eq!(page.says("cannot be saved here"), says);
    }
}

const TWO_THREADS: u32 = security::BOTH_THREADS_WORK
    | security::THREADS_KNOWN
    | security::GUARDED
    | security::CAN_KEEP_APART
    | security::HAS_BARRIER
    | security::BARRIER_USED;
/// An older Intel processor.
const LEAKS: u32 = security::BOTH_THREADS_WORK
    | security::GUARDED
    | security::BARRIER_USED
    | security::THREADS_KNOWN
    | security::THREADS_LEAK
    | security::CAN_KEEP_APART
    | security::HAS_BARRIER
    | security::MELTDOWN
    | security::HIDDEN
    | security::EACH_ENTRY << security::BRANCHES
    | 2 << security::BRANCHES_WHO
    | security::CLEARED << security::BUFFERS;
/// A newer one: it shields the kernel itself, and leaves no traces.
const NEWER: u32 =
    TWO_THREADS | security::ITSELF << security::BRANCHES | security::NO_TRACES << security::BUFFERS;

#[test]
fn a_kernel_that_cannot_keep_programs_apart_is_not_said_to() {
    let threads = security::BOTH_THREADS_WORK | security::THREADS_KNOWN;
    for (facts, offered) in [(threads, false), (threads | security::CAN_KEEP_APART, true)] {
        let mut page = ProtectionPage::security(facts);
        assert_eq!(page.says("Fast"), offered);
        page.open("Two threads");
        assert_eq!(page.says("Kept apart"), offered);
        page.click("Back");
        page.click("Back");
        page.click("Not protected yet");
        // The recommended level lets ordinary programs share a core.
        assert!(page.says("Two threads in one core"));
        let apart = Protections {
            threads: Threads::Apart,
            ..NEW
        };
        let mut page = ProtectionPage::new("en", Some(apart), Some(facts));
        page.click("Not protected yet");
        assert_eq!(page.says("Two threads in one core"), !offered);
    }
}

#[test]
fn a_level_sets_every_choice_and_less_protection_waits_for_the_user() {
    use logs::{Answer, Protected};
    for facts in [TWO_THREADS, LEAKS] {
        let mut page = ProtectionPage::security(facts);
        assert_eq!(page.chosen(), ["Recommended"]);
        assert!(!page.says("Undo"));

        page.click("Fast");
        assert_eq!(page.chosen(), ["Fast"]);
        assert!(page.says("This is less protection."));
        // Nothing is asked for until the user saves.
        assert!(page.jobs().is_empty());
        page.click("Undo");
        assert_eq!(page.chosen(), ["Recommended"]);
        page.click("Fast");
        page.click("Save");
        let asked = wish(|wish| {
            wish.threads = Threads::Shared;
            wish.barrier = Barrier::Off;
            if facts == LEAKS {
                wish.branches = Branches::Off;
            }
        });
        assert_eq!(page.jobs(), [asked]);
        let status = page.answer(Some(Answer::Protection(Protected::Asks)));
        assert!(status.starts_with(ASKS), "{status}");
        assert!(page.wait(100).starts_with(ASKS));
        // The user did nothing, or said no.
        assert!(page.wait(30).starts_with("It was not allowed in time"));

        page.click("Locked");
        assert!(page.says("This is more protection."));
        page.click("Save");
        let locked = wish(|wish| {
            wish.threads = Threads::One;
            if facts == LEAKS {
                wish.branches = Branches::All;
            }
            wish.cards = NetworkCards::Shielded;
        });
        assert_eq!(page.jobs(), [locked]);
        page.save(Protections {
            threads: Threads::One,
            barrier: Barrier::On,
            branches: if facts == LEAKS {
                Branches::All
            } else {
                Branches::Guard
            },
            cards: NetworkCards::Shielded,
        });
        page.answer(Some(Answer::Protection(Protected::Saved)));
        assert_eq!(page.jobs(), [logs::Request::Security]);
        let mut one = facts & !(security::BOTH_THREADS_WORK | security::GUARDED);
        if facts == LEAKS {
            one = one & !(3 << security::BRANCHES_WHO) | 1 << security::BRANCHES_WHO;
        }
        let one = one | security::ONE_THREAD_WORKS | security::ONLY_SHIELDED << security::CARDS;
        assert_eq!(page.answer(Some(Answer::Security(Some(one)))), SAVED);
        assert_eq!(page.chosen(), ["Locked"]);
        assert!(!page.says("Undo"));
    }
}

#[test]
fn what_is_saved_applies_now_only_if_the_kernel_says_so() {
    use logs::{Answer, Protected};
    let guard = TWO_THREADS;
    let shared = guard & !security::GUARDED;
    let apart = shared | security::KEPT_APART;
    let one = shared & !security::BOTH_THREADS_WORK | security::ONE_THREAD_WORKS;
    let none = one & !security::ONE_THREAD_WORKS;
    for (name, threads, holds) in [
        ("One at a time", Threads::One, one),
        ("Kept apart", Threads::Apart, apart),
        ("Shared", Threads::Shared, shared),
    ] {
        for facts in [
            guard,
            shared,
            apart,
            one,
            none,
            holds & !security::BARRIER_USED,
        ] {
            let mut page = ProtectionPage::security(guard);
            page.open("Two threads");
            page.click(name);
            page.click("Save");
            page.jobs();
            page.save(Protections { threads, ..NEW });
            page.answer(Some(Answer::Protection(Protected::Saved)));
            let status = page.answer(Some(Answer::Security(Some(facts))));
            let now = facts == holds || facts == none;
            assert_eq!(
                status,
                if now { SAVED } else { SAVED_LATER },
                "{name} {facts:x}"
            );
        }
    }
}

#[test]
fn choices_of_the_users_own_show_what_the_processor_does() {
    // The middle way is Toren's own choice, also on a processor that leaks between threads.
    for (facts, leaks) in [(TWO_THREADS, false), (LEAKS, true)] {
        let mut page = ProtectionPage::security(facts);
        page.open("Two threads");
        assert_eq!(page.chosen(), ["Balanced"]);
        assert_eq!(page.says("and from the system"), leaks);
        page.click("Balanced");
        assert!(!page.says("Undo"), "the same is no change");
        for (other, less) in [
            ("One at a time", false),
            ("Kept apart", false),
            ("Shared", true),
        ] {
            page.click(other);
            assert_eq!(page.chosen(), [other]);
            assert_eq!(page.says("This is less protection."), less);
        }
        page.click("Balanced");
        assert!(!page.says("Undo"));
        page.click("Back");
        page.click("Barrier");
        page.press();
        assert_eq!(page.switch().checked, Some(false));
        page.click("Back");
        page.click("Back");
        assert!(page.chosen().is_empty() && page.says("Choices of your own."));
        page.click("Recommended");
        assert!(!page.says("Undo"));
    }
}

#[test]
fn the_choice_of_network_cards_says_when_the_network_restarts() {
    use logs::{Answer, Protected};
    const STARTS: &str = "Saved. The network is starting again.";
    const WARNS: &str = "Saving restarts the network.";
    let cards = |state| TWO_THREADS | state << security::CARDS | security::CARDS_RESTART;
    let all = cards(security::ALL_CARDS);
    let shielded = Protections {
        cards: NetworkCards::Shielded,
        ..NEW
    };
    let saved = || {
        let mut page = ProtectionPage::security(all);
        page.open("Network cards");
        assert!(!page.says(WARNS));
        page.press();
        assert!(page.says(WARNS));
        page.click("Save");
        page.jobs();
        page.save(shielded);
        page.answer(Some(Answer::Protection(Protected::Saved)));
        assert_eq!(page.jobs(), [logs::Request::Security]);
        page
    };
    // The page asks until the network is there.
    let mut page = saved();
    for _ in 0..3 {
        let facts = Some(cards(security::STARTING));
        assert_eq!(page.answer(Some(Answer::Security(facts))), STARTS);
        page.wait(1);
        assert_eq!(page.jobs(), [logs::Request::Security]);
    }
    let only = Some(cards(security::ONLY_SHIELDED));
    assert_eq!(page.answer(Some(Answer::Security(only))), SAVED);
    page.wait(5);
    assert!(page.jobs().is_empty());
    // It does not come, or the kernel says that the choice does not hold.
    let mut page = saved();
    let mut last = String::new();
    for _ in 0..70 {
        last = page.answer(Some(Answer::Security(Some(cards(security::STARTING)))));
        page.wait(1);
        if page.jobs().is_empty() {
            break;
        }
    }
    assert_eq!(last, SAVED_LATER);
    assert_eq!(
        saved().answer(Some(Answer::Security(Some(all)))),
        SAVED_LATER
    );
    // Something else is no reason to warn, and neither is a computer where the choice changes nothing.
    let mut page = ProtectionPage::security(all);
    page.open("Two threads");
    page.click("One at");
    assert!(!page.says(WARNS));
    let mut page = ProtectionPage::security(all & !security::CARDS_RESTART);
    page.open("Network cards");
    page.press();
    assert!(!page.says(WARNS));
}

#[test]
fn the_shield_of_the_system_is_a_choice_where_it_costs_speed() {
    use logs::{Answer, Protected};
    let shield = "Shield the system";
    let mut page = ProtectionPage::security(LEAKS);
    page.open(shield);
    assert_eq!(page.chosen(), ["From foreign programs"]);
    page.click("From all");
    assert!(page.says("This is more protection."));
    page.click("Off");
    assert!(page.says("This is less protection."));
    // Without the barrier the kernel shields itself from all programs.
    page.click("From foreign");
    page.click("Back");
    page.click("Barrier");
    page.press();
    page.click("Back");
    page.click(shield);
    assert!(page.says("this shields from all programs"));
    page.click("Undo");

    let off = LEAKS | 3 << security::BRANCHES_WHO;
    for (facts, says) in [(LEAKS, SAVED_LATER), (off, SAVED)] {
        let mut page = ProtectionPage::security(LEAKS);
        page.open(shield);
        page.click("Off");
        page.click("Save");
        assert_eq!(page.jobs(), [wish(|wish| wish.branches = Branches::Off)]);
        page.save(Protections {
            branches: Branches::Off,
            ..NEW
        });
        page.answer(Some(Answer::Protection(Protected::Saved)));
        assert_eq!(page.answer(Some(Answer::Security(Some(facts)))), says);
        let later = says == SAVED_LATER;
        assert_eq!(page.says("Chosen, and applies from the next start"), later);
        page.click("Back");
        page.click("Back");
        page.click("Not protected yet");
        assert_eq!(page.says("is off or missing"), !later);
    }

    for (facts, says) in [
        (NEWER, "Done by the processor itself"),
        (
            security::NOTHING << security::BRANCHES,
            "This processor has nothing for it",
        ),
        (0, "Toren cannot tell"),
    ] {
        let mut page = ProtectionPage::security(facts);
        page.open(shield);
        assert!(page.says(says), "{says}");
        assert!(page.chosen().is_empty() && !page.says("From all programs"));
    }
}

#[test]
fn each_protection_says_if_the_processor_needs_it() {
    let needed = "Needed by this processor, and on";
    let unneeded = "This processor does not have the flaw";
    let lacking = "Needed by this processor, but missing";
    let left = NEWER | security::LEFT << security::BUFFERS;
    for (facts, meltdown, buffers) in [
        (LEAKS, needed, needed),
        (NEWER, unneeded, unneeded),
        (left, unneeded, lacking),
        (LEAKS & !security::HIDDEN, lacking, needed),
    ] {
        let mut page = ProtectionPage::security(facts);
        page.click("Protections");
        for (name, says) in [("Hide the system", meltdown), ("Clear traces", buffers)] {
            page.click(name);
            assert!(page.says(says), "{facts:x} {name}");
            // Nothing can turn these off.
            assert!(page.ui.semantics().iter().all(|n| n.checked.is_none()));
            page.click("Back");
        }
        page.click("Back");
        page.click("Not protected yet");
        let open = [meltdown, buffers].contains(&lacking);
        assert_eq!(page.says("is off or missing"), open);
    }
}

#[test]
fn a_toren_that_is_not_installed_shows_what_the_kernel_does() {
    let mut page = ProtectionPage::new("en", Some(Protections::UNKNOWN), Some(LEAKS));
    page.open("Two threads");
    assert!(page.says("Balanced") && page.says("cannot be saved here"));
    assert!(page.chosen().is_empty());
    page.click("Back");
    page.click("Shield the system");
    assert!(page.says("From foreign programs") && page.chosen().is_empty());
    page.click("Back");
    page.click("Hide the system");
    assert!(!page.says("cannot be saved here"));
}

#[test]
fn only_what_matters_on_this_computer_can_be_chosen() {
    // A kernel or a processor without these choices: only the network card is left, which costs no speed.
    let mut page = ProtectionPage::security(0);
    assert!(!page.says("Fast"));
    page.click("Protections");
    for name in ["Two threads", "Barrier", "Shield the system"] {
        page.click(name);
        assert!(page.chosen().is_empty());
        assert!(page.ui.semantics().iter().all(|n| n.checked.is_none()));
        page.click("Back");
    }
    page.click("Network cards");
    assert!(page.switch().name.starts_with("Use a network card"));
    page.click("Back");
    page.click("Back");
    page.click("Not protected yet");
    assert!(page.says("Two threads in one core"));

    let mut page = ProtectionPage::security(LEAKS);
    page.click("Not protected yet");
    // Programs share a core at the recommended level, but not where the user has all but one thread rest.
    assert!(page.says("Two threads in one core"));
    let one = LEAKS & !(security::BOTH_THREADS_WORK | security::GUARDED);
    let mut page = ProtectionPage::security(one | security::ONE_THREAD_WORKS);
    page.click("Not protected yet");
    assert!(!page.says("Two threads in one core"));
}

#[test]
fn the_protection_pages_fit_in_every_language() {
    let fits = |page: &ProtectionPage, language: &str| {
        let nodes = page.ui.semantics();
        for node in &nodes {
            let b = node.bounds;
            assert!(
                b.x + b.width <= THEMES.width as _ && b.y + b.height <= THEMES.height as _,
                "{language}: {node:?}"
            );
        }
        for label in nodes.iter().filter(|n| n.role == SemanticRole::Label) {
            let lines = label.name.chars().count().div_ceil(59);
            let height = label.bounds.height as usize;
            // The small line of a button has one row.
            let fits = lines * 22 <= height || lines == 1;
            assert!(fits, "{language}: {}", label.name);
        }
        let status = nodes.iter().find(|n| n.role == SemanticRole::Status);
        assert!(status.unwrap().bounds.height >= 44, "two lines: {status:?}");
    };
    for language in ["en", "sv", "de", "fr"] {
        let saved = Some(Protections::UNKNOWN);
        fits(&ProtectionPage::new(language, saved, None), language);
        fits(&ProtectionPage::new(language, saved, Some(LEAKS)), language);
        let gone = NEWER & !security::BOTH_THREADS_WORK | security::LEFT << security::BUFFERS;
        let unknown = ProtectionPage::new(language, saved, Some(LEAKS));
        let nothing = security::NOTHING << security::BRANCHES | security::LEFT << security::BUFFERS;
        let restart = LEAKS | security::ALL_CARDS << security::CARDS | security::CARDS_RESTART;
        let mut pages: Vec<_> = [0, TWO_THREADS, LEAKS, NEWER, gone, nothing, restart]
            .into_iter()
            .map(|facts| ProtectionPage::new(language, Some(NEW), Some(facts)))
            .collect();
        pages.push(unknown);
        for page in &mut pages {
            fits(page, language);
            let press = |page: &mut ProtectionPage, at: usize| {
                let at = buttons(&page.ui)[at].bounds;
                page.press_at(at);
                fits(page, language);
            };
            // Each level, then each part of the page with a choice that is not saved.
            let levels = buttons(&page.ui).len() - 3;
            for level in (0..levels.min(3)).rev() {
                press(page, level);
            }
            for part in 1..3 {
                press(page, levels + part);
                press(page, 0);
            }
            press(page, levels);
            for guard in 1..7 {
                press(page, guard);
                // Its own buttons and box. `Undo` and `Save` come last.
                let modes = buttons(&page.ui).len().saturating_sub(3);
                for mode in 1..=modes {
                    press(page, mode);
                }
                press(page, 0);
            }
        }
    }
}

/// The page Updates, what it asks for, and what the settings service says.
type UpdatesPage = (
    Ui<Page<ReadLook, Calls, LogCalls>>,
    LogCalls,
    Arc<Mutex<Option<bool>>>,
);

/// The page Updates, just opened.
fn updates_page(language: &'static str, has_key: bool, saved: Option<bool>) -> UpdatesPage {
    let environment = Environment {
        language,
        translations: &crate::TRANSLATIONS,
        keyboard: Layout::Us,
        palette: Palette::NIGHT,
        fonts: Vec::new(),
    };
    let (calls, saved) = (LogCalls::default(), Arc::new(Mutex::new(saved)));
    let read = saved.clone();
    let updates = Updates::new(calls.clone(), has_key, move || *read.lock().unwrap());
    let look: ReadLook = || Some(look());
    let logs = Some(LogCalls::default());
    let page = Page::new(
        look,
        None,
        None,
        None,
        None,
        (None, None, Some(updates)),
        (logs, None),
    );
    let mut ui = Ui::new(page, environment, THEMES).unwrap();
    go(&mut ui, 1);
    (ui, calls, saved)
}

#[test]
fn the_switch_for_updates_turns_when_the_choice_is_saved() {
    let (mut ui, calls, saved) = updates_page("en", true, Some(false));
    let mut time = std::time::Duration::ZERO;
    let mut answer = |ui: &mut Ui<_>, answer| {
        calls.0.lock().unwrap().1.push(answer);
        for _ in 0..2 {
            ui.tick(time);
            time += std::time::Duration::from_secs(1);
        }
        std::mem::take(&mut calls.0.lock().unwrap().0)
    };
    let is_on = |ui: &Ui<_>| ui.semantics().iter().find_map(|n| n.checked);
    let press = |ui: &mut Ui<Page<ReadLook, Calls, LogCalls>>| {
        let mut nodes = ui.semantics().into_iter();
        let at = nodes.find(|n| n.checked.is_some()).unwrap().bounds;
        let (x, y) = (at.x as i32 + 9, (at.y + at.height / 2) as i32);
        ui.pointer(x, y, Pointer::Press(Button::Primary));
        ui.pointer(x, y, Pointer::Release(Button::Primary));
    };
    assert_eq!(is_on(&ui), Some(false));
    press(&mut ui);
    // A second press before the answer changes nothing.
    press(&mut ui);
    assert_eq!(is_on(&ui), Some(false));
    *saved.lock().unwrap() = Some(true);
    let asked = answer(&mut ui, Some(logs::Answer::Setting(true)));
    assert_eq!(asked, [logs::Request::Updates(true)]);
    assert_eq!((is_on(&ui), status(&ui).as_str()), (Some(true), ""));
    // It could not be saved.
    press(&mut ui);
    let asked = answer(&mut ui, Some(logs::Answer::Setting(false)));
    assert_eq!(asked, [logs::Request::Updates(false)]);
    assert_eq!(is_on(&ui), Some(true));
    assert!(status(&ui).starts_with("The choice could not be saved"));

    // Without an answer about the setting, a press would not know what to ask for.
    let (mut ui, calls, _) = updates_page("en", true, None);
    assert!(!status(&ui).is_empty());
    press(&mut ui);
    assert!(calls.0.lock().unwrap().0.is_empty());
}

#[test]
fn the_updates_page_fits_and_says_when_it_has_no_key_in_every_language() {
    for language in ["en", "sv", "de", "fr"] {
        let labels = |has_key| {
            let (ui, ..) = updates_page(language, has_key, Some(true));
            let nodes = ui.semantics();
            for node in &nodes {
                let b = node.bounds;
                let (right, bottom) = (b.x + b.width, b.y + b.height);
                let is_inside = right <= THEMES.width as _ && bottom <= THEMES.height as _;
                assert!(is_inside, "{language}: {node:?}");
            }
            let labels = nodes.iter().filter(|n| n.role == SemanticRole::Label);
            for label in labels.clone() {
                // About 59 letters fit on a line of the smallest window, and a line is 22 high.
                let lines = label.name.chars().count().div_ceil(59);
                let height = label.bounds.height as usize;
                assert!(lines * 22 <= height, "{language}: {}", label.name);
            }
            labels.count()
        };
        assert_eq!(labels(false), labels(true) + 1, "{language}");
    }
}

type DriverCalls = Calls<driver::Request, Option<Told>>;

struct DriverPage {
    ui: Ui<Page<ReadLook, Calls, LogCalls>>,
    calls: DriverCalls,
    now: std::time::Duration,
}

const FETCHES: State<'static> = State {
    allowed: Allowed::Unasked,
    kind: Kind::Graphics,
    work: Work::Fetches,
    trouble: 0,
    done: 12_400_000,
    of: 26_100_079,
    name: "",
};

impl DriverPage {
    fn new(language: &str) -> Self {
        let environment = Environment {
            language,
            translations: &crate::TRANSLATIONS,
            keyboard: Layout::Us,
            palette: Palette::NIGHT,
            fonts: Vec::new(),
        };
        let calls = DriverCalls::default();
        let drivers = Some(Drivers::new(Box::new(calls.clone())));
        let logs = Some(LogCalls::default());
        let look: ReadLook = || Some(look());
        let page = Page::new(
            look,
            None,
            None,
            None,
            None,
            (None, None, None),
            (logs, drivers),
        );
        let mut ui = Ui::new(page, environment, THEMES).unwrap();
        assert_eq!(
            ui.next_timer(),
            None,
            "nothing is asked before the page is open"
        );
        go(&mut ui, 1);
        let now = std::time::Duration::ZERO;
        Self { ui, calls, now }
    }

    fn jobs(&self) -> Vec<driver::Request> {
        std::mem::take(&mut self.calls.0.lock().unwrap().0)
    }

    /// Too short for the next question of the page itself.
    fn answer(&mut self, answer: Option<Told>) -> String {
        self.calls.0.lock().unwrap().1.push(answer);
        self.ui.tick(self.now);
        self.now += std::time::Duration::from_millis(150);
        self.ui.tick(self.now);
        assert!(self.calls.0.lock().unwrap().1.is_empty(), "not polled");
        status(&self.ui)
    }

    fn says(&self, text: &str) -> bool {
        self.ui.semantics().iter().any(|n| n.name.contains(text))
    }

    fn switch(&self) -> SemanticNode {
        let mut nodes = self.ui.semantics().into_iter();
        nodes.find(|n| n.checked.is_some()).unwrap()
    }

    fn press_switch(&mut self) {
        let at = self.switch().bounds;
        let (x, y) = ((at.x + at.width / 2) as i32, (at.y + at.height / 2) as i32);
        self.ui.pointer(x, y, Pointer::Press(Button::Primary));
        self.ui.pointer(x, y, Pointer::Release(Button::Primary));
    }
}

#[test]
fn the_drivers_page_turns_fetching_off_and_on() {
    use driver::Request;
    let mut page = DriverPage::new("en");
    assert_eq!(page.jobs(), [Request::State]);
    assert!(page.switch().disabled, "unknown");
    assert_eq!(page.answer(Some(Told::State(FETCHES))), "");
    assert!(page.says("Graphics card") && page.says("being fetched: 12 of 26 MB"));
    // Nobody was asked, and it does.
    assert_eq!(page.switch().checked, Some(true));
    page.press_switch();
    assert_eq!(page.jobs(), [Request::Fetch(false)]);
    page.answer(Some(Told::Yes(true)));
    assert_eq!(page.jobs(), [Request::State]);
    let off = State {
        allowed: Allowed::No,
        work: Work::Off,
        ..FETCHES
    };
    page.answer(Some(Told::State(off)));
    assert_eq!(page.switch().checked, Some(false));
    assert!(page.says("because you have turned that off"));

    page.press_switch();
    assert_eq!(page.jobs(), [Request::Fetch(true)]);
    let status = page.answer(Some(Told::Yes(false)));
    assert_eq!(status, "The choice could not be saved. Try again.");
    assert_eq!(page.switch().checked, Some(false), "it shows what is");
}

#[test]
fn a_press_on_the_drivers_page_is_never_lost() {
    use driver::Request;
    let mut page = DriverPage::new("en");
    page.answer(Some(Told::State(FETCHES)));
    page.jobs();
    // The page asks by itself once a second.
    page.now += std::time::Duration::from_secs(2);
    page.ui.tick(page.now);
    assert_eq!(page.jobs(), [Request::State]);
    page.press_switch();
    assert!(page.jobs().is_empty(), "one at a time");
    page.answer(Some(Told::State(FETCHES)));
    assert_eq!(page.jobs(), [Request::Fetch(false)]);
}

#[test]
fn the_drivers_page_says_why_in_every_language_and_fits() {
    let all = [
        (Work::Waits, 0, false),
        (Work::Waits, why::OFFLINE, true),
        (Work::Waits, why::SERVER | 207, true),
        (Work::Waits, why::DISK | 9, true),
        (Work::Waits, why::CONTENT, true),
        (Work::Waits, why::NO_SPACE | 91, true),
        (Work::Waits, why::NO_MEMORY, true),
        (Work::Off, 0, false),
        (Work::Fetches, 0, false),
        (Work::Starts, 0, false),
        (Work::Runs, 0, false),
        (Work::Failed, 0, true),
        (Work::Failed, why::STOPPED, true),
        (Work::Failed, why::DEVICE, true),
    ];
    for (language, again) in [
        ("en", "Try again"),
        ("sv", "Försök igen"),
        ("de", "Wieder versuchen"),
        ("fr", "Réessayer"),
    ] {
        let mut page = DriverPage::new(language);
        let mut said = Vec::new();
        for (work, trouble, can_try) in all {
            let state = State {
                work,
                trouble,
                ..FETCHES
            };
            page.answer(Some(Told::State(state)));
            let nodes = page.ui.semantics();
            for node in &nodes {
                let b = node.bounds;
                assert!(
                    b.x + b.width <= THEMES.width as _ && b.y + b.height <= THEMES.height as _,
                    "{language}: {node:?}"
                );
            }
            // As on the page Logs.
            let labels = nodes.iter().filter(|n| n.role == SemanticRole::Label);
            for label in labels.clone() {
                let lines = label.name.chars().count().div_ceil(59);
                let height = label.bounds.height as usize;
                assert!(lines * 22 <= height, "{language}: {}", label.name);
            }
            said.push(labels.map(|n| n.name.clone()).collect::<Vec<_>>());
            let buttons = buttons(&page.ui);
            let has = buttons.iter().any(|n| n.name == again);
            assert_eq!(has, can_try, "{language} {work:?} {trouble:x}");
            page.now += std::time::Duration::from_secs(2);
            page.ui.tick(page.now);
        }
        let count = said.len();
        said.sort();
        said.dedup();
        assert_eq!(said.len(), count, "{language}: each has words of its own");
    }
}
