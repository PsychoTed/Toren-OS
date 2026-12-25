// SPDX-License-Identifier: MIT OR Apache-2.0
//! The window, and its page Appearance.

use crate::{display, display::Display, export, ids};
use crate::{locale, locale::Locale, logs::Logs, time, time::Time};
use alloc::boxed::Box;
use alloc::string::String;
use alloc::vec;
use alloc::vec::Vec;
use core::time::Duration;
use toren_gui::app::{
    Align, App, Element, FileError, KeyEvent, Length, MsgId, OpenFile, PickError, PickedFile, Role,
    SaveFile, Task, Text, TextSize, Timer, WindowSpec, button, column, every, grid, label, row,
};
use toren_settings::import::{Look, Outcome, Trial};
use toren_settings::logs;
use toren_settings::reader::Rejection;
use toren_settings::theme_text::EXTENSION;
use toren_settings::{Theme, ThemeId, Value, Values};

/// How often the page looks for the answer to a request it sent.
const POLL: Duration = Duration::from_millis(100);

#[derive(Clone, Debug)]
pub enum Msg {
    Export,
    Import,
    Try(Look),
    Poll,
    /// Go to this page.
    Open(Section),
    Display(display::Msg),
    Logs(logs::Request),
    Time(time::Msg),
    Locale(locale::Msg),
    Picked(Result<PickedFile, PickError>),
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Section {
    Appearance,
    Display,
    Time,
    Locale,
    Logs,
}

/// Work for the import worker (`user/theme-importer`).
#[derive(Clone, Debug)]
pub enum Job {
    List,
    Try(Look),
    Import(PickedFile),
    /// A scale or a resolution.
    Display(Value),
}

pub enum Answer {
    /// `None`: no answer from the settings service.
    List(Option<Vec<ThemeId>>),
    Try(Look, Trial),
    Import(Outcome),
    /// Whether the desktop shows it.
    Display(bool),
}

/// Runs one job at a time without holding up the window.
pub trait Worker<J, A> {
    fn start(&mut self, job: J);
    /// The answer to the last job, once.
    fn answer(&mut self) -> Option<A>;
}

pub enum Status {
    None,
    /// About the theme or file with this name, unless empty.
    Good(MsgId, String),
    Failed(MsgId, String),
}

/// What the open file dialog is for.
enum Picking {
    No,
    /// The look when the user pressed Export.
    Export(Box<Values>),
    Import,
}

/// `look` reads the theme settings in use, all from one revision.
pub struct Page<L, W, G> {
    look: L,
    section: Section,
    /// `None` without the import worker: then there is no such page.
    display: Option<Display<W>>,
    /// `None` without the log worker, likewise.
    logs: Option<Logs<G>>,
    /// Also from the log worker.
    time: Option<Time<G>>,
    /// Also from the log worker.
    locale: Option<Locale<G>>,
    /// `None` without the import worker: then the page only exports.
    worker: Option<W>,
    /// A job is running. The buttons stay on, so that they keep the focus.
    busy: bool,
    /// That job only reads the list of saved themes, which the page asked for itself.
    listing: bool,
    /// A press during that: done when the list is there, not lost.
    waiting: Option<Msg>,
    saved: Vec<ThemeId>,
    picking: Picking,
    status: Status,
}

impl<L, W, G> Page<L, W, G>
where
    L: Fn() -> Option<Values>,
    W: Worker<Job, Answer>,
    G: Worker<logs::Request, Option<logs::Answer>>,
{
    pub fn new(
        look: L,
        worker: Option<W>,
        display: Option<Display<W>>,
        time: Option<Time<G>>,
        locale: Option<Locale<G>>,
        logs: Option<G>,
    ) -> Self {
        let mut page = Self {
            look,
            section: Section::Appearance,
            display,
            logs: logs.map(Logs::new),
            time,
            locale,
            worker,
            busy: false,
            listing: false,
            waiting: None,
            saved: Vec::new(),
            picking: Picking::No,
            status: Status::None,
        };
        page.start(Job::List);
        page
    }

    fn start(&mut self, job: Job) {
        if let Some(worker) = &mut self.worker {
            self.listing = matches!(job, Job::List);
            worker.start(job);
            self.busy = true;
        }
    }

    fn save(values: &Values, file: &PickedFile) -> Status {
        let failed = |id| Status::Failed(id, String::new());
        let Some(text) = export::theme_file(file.name(), values) else {
            return failed(ids::ERROR_SAVE);
        };
        match file.replace(text.as_bytes()) {
            Ok(()) => Status::Good(ids::EXPORTED, String::from(file.name())),
            Err(FileError::NoSpace) => failed(ids::ERROR_DISK_FULL),
            Err(FileError::Locked) => failed(ids::ERROR_DISK_LOCKED),
            Err(_) => failed(ids::ERROR_SAVE),
        }
    }

    fn answered(&mut self, answer: Answer) {
        match answer {
            Answer::List(Some(saved)) => self.saved = saved,
            Answer::List(None) => {
                self.status = Status::Failed(ids::ERROR_SETTINGS, String::new());
            }
            Answer::Try(look, trial) => {
                let name = String::from(look.name());
                self.status = match trial {
                    Trial::Shown => Status::Good(ids::TRY_SHOWN, name),
                    Trial::Missing => Status::Failed(ids::TRY_MISSING, name),
                    Trial::Unusable => Status::Failed(ids::TRY_UNUSABLE, name),
                    Trial::Failed => Status::Failed(ids::TRY_FAILED, name),
                };
                if trial == Trial::Missing {
                    self.start(Job::List);
                }
            }
            Answer::Import(outcome) => {
                self.status = imported(outcome);
                if matches!(outcome, Outcome::Saved(_) | Outcome::Exists(_)) {
                    self.start(Job::List);
                }
            }
            // The page Display has a worker of its own.
            Answer::Display(_) => {}
        }
    }

    fn appearance(&self) -> Vec<Element<'_, Msg>> {
        // Role colours follow the theme live, so the samples always show it.
        let samples = [
            (ids::SAMPLE_TEXT, Role::Text),
            (ids::SAMPLE_DIM, Role::TextDim),
            (ids::SAMPLE_ACCENT, Role::Accent),
            (ids::SAMPLE_OK, Role::Ok),
            (ids::SAMPLE_WARNING, Role::Warning),
            (ids::SAMPLE_ERROR, Role::Error),
        ]
        .map(|(id, role)| label(Text::id(id)).color(role));
        let mut page = vec![
            label(Text::id(ids::APPEARANCE))
                .size(TextSize::Title)
                .align(Align::Start),
            label(Text::id(ids::CURRENT_LOOK)).align(Align::Start),
            row(samples.into()).spacing(8),
        ];
        let mut files = Vec::new();
        if self.worker.is_some() {
            page.extend(self.themes());
            files.push(
                button(Text::id(ids::IMPORT))
                    .on_press(Msg::Import)
                    .id("import"),
            );
        }
        files.push(
            button(Text::id(ids::EXPORT))
                .on_press(Msg::Export)
                .id("export"),
        );
        page.extend([
            label(Text::id(ids::EXPORT_HINT)).align(Align::Start),
            row(files).spacing(8),
        ]);
        page
    }

    fn themes(&self) -> Vec<Element<'_, Msg>> {
        let theme = |text, look| button(text).on_press(Msg::Try(look));
        let bundled = [
            (ids::THEME_NIGHT, Theme::Night),
            (ids::THEME_DAY, Theme::Day),
            (ids::THEME_HIGH_CONTRAST, Theme::HighContrast),
        ]
        .map(|(id, bundled)| theme(Text::id(id), Look::Bundled(bundled)));
        let mut out = vec![
            label(Text::id(ids::TRY_HINT)).align(Align::Start),
            row(bundled.into()).spacing(8),
        ];
        if !self.saved.is_empty() {
            let saved = self.saved.iter().map(|id| {
                // i18n: data (the theme's own ID)
                theme(Text::data(id.name()), Look::Saved(*id))
            });
            // Room for two lines: an ID may have 32 letters.
            let rows = self.saved.len().div_ceil(2) as u32;
            let height = Length::Fixed(rows * 52 - 8);
            out.push(grid(2, saved.collect()).spacing(8).length(height));
        }
        out
    }
}

fn imported(outcome: Outcome) -> Status {
    let id = match outcome {
        Outcome::Saved(id) => return Status::Good(ids::IMPORTED, String::from(id.name())),
        Outcome::Exists(id) => {
            return Status::Failed(ids::IMPORT_EXISTS, String::from(id.name()));
        }
        Outcome::Full => ids::IMPORT_FULL,
        Outcome::Rejected(reason) => match reason {
            Rejection::Contrast => ids::IMPORT_CONTRAST,
            Rejection::ReservedColour => ids::IMPORT_RESERVED,
            Rejection::FileTooLarge => ids::IMPORT_TOO_LARGE,
            Rejection::Syntax | Rejection::StringTooLong | Rejection::IntegerOverflow => {
                ids::IMPORT_INVALID
            }
        },
        Outcome::Unreadable => ids::IMPORT_UNREADABLE,
        Outcome::Failed => ids::IMPORT_FAILED,
    };
    Status::Failed(id, String::new())
}

impl<L, W, G> App for Page<L, W, G>
where
    L: Fn() -> Option<Values>,
    W: Worker<Job, Answer>,
    G: Worker<logs::Request, Option<logs::Answer>>,
{
    type Message = Msg;

    fn title(&self) -> Text {
        Text::id(ids::SETTINGS_TITLE)
    }

    fn window(&self) -> WindowSpec {
        if self.worker.is_some() || self.logs.is_some() {
            WindowSpec::new(600, 620).min(560, 610)
        } else {
            WindowSpec::new(520, 330).min(420, 300)
        }
    }

    fn timers(&self) -> Vec<Timer<Msg>> {
        let asked = self.busy
            || self.display.as_ref().is_some_and(Display::busy)
            || self.logs.as_ref().is_some_and(Logs::busy)
            || self.time.as_ref().is_some_and(Time::busy)
            || self.locale.as_ref().is_some_and(Locale::busy);
        let mut timers = Vec::new();
        if asked {
            timers.push(every("worker", POLL, Msg::Poll));
        }
        if self.section == Section::Display {
            let tick = Msg::Display(display::Msg::Tick);
            timers.push(every("scale", Duration::from_secs(1), tick));
        }
        if self.section == Section::Time {
            let tick = Msg::Time(time::Msg::Tick);
            timers.push(every("clock", Duration::from_secs(1), tick));
        }
        timers
    }

    fn update(&mut self, message: Msg) -> Task {
        // One dialog at a time.
        let picking = !matches!(self.picking, Picking::No);
        match message {
            Msg::Open(section) => {
                self.section = section;
                if section == Section::Display
                    && let Some(display) = &mut self.display
                {
                    display.update(display::Msg::Open);
                }
                if section == Section::Logs
                    && let Some(logs) = &mut self.logs
                {
                    logs.open();
                }
                if section == Section::Time
                    && let Some(time) = &mut self.time
                {
                    return time.update(time::Msg::Open);
                }
                if section == Section::Locale
                    && let Some(locale) = &mut self.locale
                {
                    locale.update(locale::Msg::Open);
                }
            }
            Msg::Display(message) => {
                if let Some(display) = &mut self.display {
                    display.update(message);
                }
            }
            Msg::Logs(request) => {
                if let Some(logs) = &mut self.logs {
                    logs.press(request);
                }
            }
            Msg::Time(message) => {
                if let Some(time) = &mut self.time {
                    return time.update(message);
                }
            }
            Msg::Locale(message) => {
                if let Some(locale) = &mut self.locale {
                    locale.update(message);
                }
            }
            Msg::Poll => {
                if let Some(display) = &mut self.display {
                    display.poll();
                }
                if let Some(locale) = &mut self.locale {
                    locale.poll();
                }
                if let Some(time) = &mut self.time {
                    time.poll();
                }
                if let Some(logs) = &mut self.logs {
                    logs.poll();
                }
                if !self.busy {
                    return Task::None;
                }
                if let Some(answer) = self.worker.as_mut().and_then(W::answer) {
                    self.busy = false;
                    self.answered(answer);
                }
                if !self.busy
                    && let Some(press) = self.waiting.take()
                {
                    return self.update(press);
                }
            }
            Msg::Export | Msg::Import if picking => {}
            Msg::Import | Msg::Try(_) if self.busy => {
                if self.listing {
                    self.waiting = Some(message);
                }
            }
            Msg::Try(look) => {
                self.status = Status::None;
                self.start(Job::Try(look));
            }
            Msg::Import => {
                self.status = Status::None;
                self.picking = Picking::Import;
                return Task::OpenFile(
                    OpenFile::new().filter(Text::id(ids::THEME_FILES), &[EXTENSION]),
                );
            }
            Msg::Export => {
                let Some(values) = (self.look)() else {
                    self.status = Status::Failed(ids::ERROR_SETTINGS, String::new());
                    return Task::None;
                };
                self.status = Status::None;
                self.picking = Picking::Export(Box::new(values));
                let name = alloc::format!("{}.{EXTENSION}", export::SUGGESTED);
                return Task::SaveFile(
                    SaveFile::new()
                        .suggested_name(name)
                        .filter(Text::id(ids::THEME_FILES), &[EXTENSION]),
                );
            }
            Msg::Picked(result) => {
                let picking = core::mem::replace(&mut self.picking, Picking::No);
                self.status = match (result, picking) {
                    (Ok(file), Picking::Export(values)) => Self::save(&values, &file),
                    (Ok(file), Picking::Import) => {
                        self.start(Job::Import(file));
                        Status::Good(ids::IMPORTING, String::new())
                    }
                    (Err(PickError::Cancelled), _) => Status::None,
                    (Err(PickError::NotAllowed), _) => {
                        Status::Failed(ids::ERROR_NOT_ALLOWED, String::new())
                    }
                    _ => Status::Failed(ids::ERROR_DIALOG, String::new()),
                };
            }
        }
        Task::None
    }

    fn file_picked(&self, result: Result<PickedFile, PickError>) -> Option<Msg> {
        Some(Msg::Picked(result))
    }

    fn key(&self, event: &KeyEvent) -> Option<Msg> {
        match self.section {
            Section::Time => time::key(event).map(Msg::Time),
            Section::Locale => locale::key(event).map(Msg::Locale),
            _ => None,
        }
    }

    fn page_opened(&self, page: &str) -> Option<Msg> {
        // The name in the Apps menu.
        (page == "localisation" && self.locale.is_some()).then_some(Msg::Open(Section::Locale))
    }

    fn screen(&self, width: u32, height: u32) -> Option<Msg> {
        let page = self.display.as_ref();
        page.map(|_| Msg::Display(crate::display::Msg::Screen(width, height)))
    }

    fn view(&self) -> Element<'_, Msg> {
        let mut page = Vec::new();
        if self.logs.is_some() || self.display.is_some() {
            let go = |id, section| {
                button(Text::id(id))
                    .on_press(Msg::Open(section))
                    .selected(self.section == section)
            };
            let mut pages = vec![go(ids::APPEARANCE, Section::Appearance).id("go-appearance")];
            if self.display.is_some() {
                pages.push(go(ids::DISPLAY, Section::Display).id("go-display"));
            }
            if self.time.is_some() {
                pages.push(go(ids::TIME_PAGE, Section::Time).id("go-time"));
            }
            if self.locale.is_some() {
                pages.push(go(ids::LANGUAGE, Section::Locale).id("go-language"));
            }
            if self.logs.is_some() {
                pages.push(go(ids::LOGS, Section::Logs).id("go-logs"));
            }
            page.push(row(pages).spacing(8));
        }
        // The rest of the window, so a long message can take two lines.
        let mut room = Length::Fill;
        let status = match (self.section, &self.time, &self.locale, &self.logs) {
            (Section::Display, ..) if let Some(display) = &self.display => {
                page.extend(display.view());
                &display.status
            }
            (Section::Logs, _, _, Some(logs)) => {
                page.extend(logs.view());
                &logs.status
            }
            (Section::Locale, _, Some(locale), _) => {
                page.extend(locale.view());
                &locale.status
            }
            (Section::Time, Some(time), _, _) => {
                page.extend(time.view());
                // Here the list has the rest.
                room = Length::Fixed(44);
                &time.status
            }
            _ => {
                page.extend(self.appearance());
                &self.status
            }
        };
        let text = |id: MsgId, name: &String| {
            let text = Text::id(id);
            label(if name.is_empty() {
                text
            } else {
                text.with("name", name.clone())
            })
        };
        let status = match status {
            Status::None => label(Text::data("")), // i18n: data (no message)
            Status::Good(id, name) => text(*id, name).color(Role::Ok),
            Status::Failed(id, name) => text(*id, name).color(Role::Error),
        };
        page.push(status.align(Align::Start).length(room).status());
        column(page).spacing(10).padding(16)
    }
}
