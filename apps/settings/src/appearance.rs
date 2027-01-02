// SPDX-License-Identifier: MIT OR Apache-2.0
//! The window, and its page Appearance.

use crate::card;
use crate::icons::icon;
use crate::{display, display::Display, drivers, drivers::Drivers, export, ids};
use crate::{locale, locale::Locale, logs::Logs, network, network::Network, time, time::Time};
use crate::{protections, security, security::Security, updates, updates::Updates};
use alloc::boxed::Box;
use alloc::string::String;
use alloc::vec;
use alloc::vec::Vec;
use core::time::Duration;
use toren_gui::app::{
    Align, App, Element, FileError, Header, KeyEvent, Length, MsgId, OpenFile, Palette, PickError,
    PickedFile, Role, SaveFile, Task, Text, Timer, WindowSpec, button, column, divider, every,
    grid, label, list, row,
};
use toren_settings::import::{Look, Outcome, Trial};
use toren_settings::logs;
use toren_settings::reader::Rejection;
use toren_settings::theme_text::EXTENSION;
use toren_settings::{Theme, ThemeId, Value, Values};

/// How often the page looks for the answer to a request it sent.
const POLL: Duration = Duration::from_millis(100);
/// The width of the sidebar.
const SIDEBAR: u32 = 244;
/// The height of a row in it.
const ROW: u32 = 32;

#[derive(Clone, Debug)]
pub enum Msg {
    Export,
    Import,
    Try(Look),
    Poll,
    /// Go to this page.
    Open(Section),
    /// Enter in the sidebar.
    Enter,
    /// The desktop shows this theme's colours; `None`: a theme of the user's own.
    Shown(Option<Theme>),
    Display(display::Msg),
    Logs(logs::Request),
    Time(time::Msg),
    Locale(locale::Msg),
    Network(network::Msg),
    Security(security::Msg),
    Updates(updates::Msg),
    Drivers(drivers::Msg),
    /// Open the list of what every app may do, and whether it opened.
    ShowRights,
    RightsShown(Result<(), PickError>),
    Picked(Result<PickedFile, PickError>),
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Section {
    Appearance,
    Display,
    Time,
    Locale,
    Network,
    Security,
    Updates,
    Drivers,
    Permissions,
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
    Warning(MsgId),
}

/// What the open file dialog is for.
enum Picking {
    No,
    /// The look when the user pressed Export.
    Export(Box<Values>),
    Import,
}

/// Network, Security and Updates. `None` without the log worker.
pub type SystemPages<G> = (Option<Network<G>>, Option<Security<G>>, Option<Updates<G>>);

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
    /// Also from the log worker.
    network: Option<Network<G>>,
    /// Also from the log worker.
    security: Option<Security<G>>,
    /// Also from the log worker.
    updates: Option<Updates<G>>,
    /// `None` where no device needs a driver that is fetched.
    drivers: Option<Drivers>,
    /// `None` without the import worker: then the page only exports.
    worker: Option<W>,
    /// A job is running. The buttons stay on, so that they keep the focus.
    busy: bool,
    /// That job only reads the list of saved themes, which the page asked for itself.
    listing: bool,
    /// A press during that: done when the list is there, not lost.
    waiting: Option<Msg>,
    saved: Vec<ThemeId>,
    /// The bundled theme in use, also on trial.
    shown: Option<Theme>,
    picking: Picking,
    status: Status,
    /// Of the page Permissions.
    rights: Status,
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
        (network, security, updates): SystemPages<G>,
        (logs, drivers): (Option<G>, Option<Drivers>),
    ) -> Self {
        let mut page = Self {
            look,
            section: Section::Appearance,
            display,
            logs: logs.map(Logs::new),
            time,
            locale,
            network,
            security,
            updates,
            drivers,
            worker,
            busy: false,
            listing: false,
            waiting: None,
            saved: Vec::new(),
            shown: None,
            picking: Picking::No,
            status: Status::None,
            rights: Status::None,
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
        let mut page = Vec::new();
        let mut files = Vec::new();
        if self.worker.is_some() {
            page.extend(self.themes());
            files.push(line(ids::IMPORT, ids::IMPORT_HINT, Msg::Import).id("import"));
            files.push(divider());
        }
        files.push(line(ids::EXPORT, ids::EXPORT_HINT, Msg::Export).id("export"));
        page.extend([
            heading(ids::THEME_FILES),
            column(files).length(Length::Shrink).panel(),
        ]);
        page
    }

    /// Without its workers the app only shows and exports the look.
    fn has_pages(&self) -> bool {
        self.logs.is_some() || self.display.is_some() || self.drivers.is_some()
    }

    /// The pages there are, with their names.
    fn pages(&self) -> Vec<(Section, MsgId)> {
        let mut pages = vec![(Section::Appearance, ids::APPEARANCE)];
        if self.display.is_some() {
            pages.push((Section::Display, ids::DISPLAY));
        }
        if self.time.is_some() {
            pages.push((Section::Time, ids::TIME));
        }
        if self.locale.is_some() {
            pages.push((Section::Locale, ids::LANGUAGE_AND_KEYBOARD));
        }
        if self.network.is_some() {
            pages.push((Section::Network, ids::NETWORK));
        }
        if self.security.is_some() {
            pages.push((Section::Security, ids::SECURITY));
        }
        if self.updates.is_some() {
            pages.push((Section::Updates, ids::UPDATES));
        }
        if self.drivers.is_some() {
            pages.push((Section::Drivers, ids::DRIVERS));
        }
        if self.has_pages() {
            pages.push((Section::Permissions, ids::PERMISSIONS));
        }
        if self.logs.is_some() {
            pages.push((Section::Logs, ids::LOGS));
        }
        pages
    }

    fn sidebar(&self) -> Element<'_, Msg> {
        let pages = self.pages();
        let sections: Vec<Section> = pages.iter().map(|(section, _)| *section).collect();
        let open = sections.iter().position(|section| *section == self.section);
        let pages = list(pages.len(), move |at| {
            let (section, name) = pages[at];
            row(vec![
                Element::from(icon(section))
                    .padding(4)
                    .length(Length::Fixed(28)),
                label(Text::id(name)).align(Align::Start).truncate(),
            ])
            .spacing(4)
        })
        .row_height(ROW)
        .name(Text::id(ids::PAGES))
        .selected(open)
        .on_select(move |at| Msg::Open(sections[at]))
        .on_activate(|_| Msg::Enter);
        Element::from(pages)
            .flat()
            .id("pages")
            .length(Length::Fixed(SIDEBAR))
    }

    fn themes(&self) -> Vec<Element<'_, Msg>> {
        let bundled = [
            (ids::THEME_NIGHT, Theme::Night),
            (ids::THEME_DAY, Theme::Day),
            (ids::THEME_HIGH_CONTRAST, Theme::HighContrast),
        ]
        .map(|(name, theme)| {
            let shown = self.shown == Some(theme);
            Element::from(card::card(Text::id(name), theme, shown))
        });
        let mut out = vec![
            heading(ids::THEME),
            hint(ids::TRY_HINT),
            row(bundled.into())
                .spacing(8)
                .length(Length::Fixed(card::HEIGHT)),
        ];
        if !self.saved.is_empty() {
            let saved = self.saved.iter().map(|id| {
                // i18n: data (the theme's own ID)
                button(Text::data(id.name())).on_press(Msg::Try(Look::Saved(*id)))
            });
            // Room for two lines: an ID may have 32 letters.
            let rows = self.saved.len().div_ceil(3) as u32;
            let height = Length::Fixed(rows * 52 - 8);
            out.push(grid(3, saved.collect()).spacing(8).length(height));
        }
        out
    }
}

pub fn heading<'a>(id: MsgId) -> Element<'a, Msg> {
    label(Text::id(id))
        .align(Align::Start)
        .color(Role::TextBright)
        .bold()
}

/// One line of a panel: what it does, and more about it below.
pub fn line<'a>(name: MsgId, more: MsgId, press: Msg) -> Element<'a, Msg> {
    button(Text::id(name))
        .detail(Text::id(more))
        .flat()
        .padding(10)
        .on_press(press)
}

fn hint<'a>(id: MsgId) -> Element<'a, Msg> {
    label(Text::id(id)).align(Align::Start).color(Role::TextDim)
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
            WindowSpec::new(824, 590).min(784, 590)
        } else {
            WindowSpec::new(520, 330).min(420, 300)
        }
    }

    fn timers(&self) -> Vec<Timer<Msg>> {
        let asked = self.busy
            || self.display.as_ref().is_some_and(Display::busy)
            || self.logs.as_ref().is_some_and(Logs::busy)
            || self.time.as_ref().is_some_and(Time::busy)
            || self.locale.as_ref().is_some_and(Locale::busy)
            || self.network.as_ref().is_some_and(|n| n.wishes.busy())
            || self.security.as_ref().is_some_and(|s| s.wishes.busy())
            || self.updates.as_ref().is_some_and(Updates::busy)
            || self.drivers.as_ref().is_some_and(Drivers::busy);
        let mut timers = Vec::new();
        if asked {
            timers.push(every("worker", POLL, Msg::Poll));
        }
        if self.section == Section::Display {
            let tick = Msg::Display(display::Msg::Tick);
            timers.push(every("scale", Duration::from_secs(1), tick));
        }
        if self.network.as_ref().is_some_and(|n| n.wishes.ticks()) {
            let tick = Msg::Network(network::Msg::Tick);
            timers.push(every("network", protections::TICK, tick));
        }
        if self.security.as_ref().is_some_and(|s| s.wishes.ticks()) {
            let tick = Msg::Security(security::Msg::Tick);
            timers.push(every("security", protections::TICK, tick));
        }
        if self.section == Section::Drivers {
            timers.push(every(
                "drivers",
                drivers::TICK,
                Msg::Drivers(drivers::Msg::Tick),
            ));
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
                    time.update(time::Msg::Open);
                }
                if section == Section::Locale
                    && let Some(locale) = &mut self.locale
                {
                    locale.update(locale::Msg::Open);
                }
                if section == Section::Network
                    && let Some(network) = &mut self.network
                {
                    network.update(network::Msg::Open);
                }
                if section == Section::Security
                    && let Some(security) = &mut self.security
                {
                    security.update(security::Msg::Open);
                }
                if section == Section::Updates
                    && let Some(updates) = &mut self.updates
                {
                    updates.update(updates::Msg::Open);
                }
                if section == Section::Drivers
                    && let Some(drivers) = &mut self.drivers
                {
                    drivers.update(drivers::Msg::Open);
                }
            }
            Msg::Enter => {
                if self.section == Section::Time {
                    return Task::Focus(time::CITIES);
                }
            }
            Msg::Shown(theme) => self.shown = theme,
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
            Msg::Network(message) => {
                if let Some(network) = &mut self.network {
                    network.update(message);
                }
            }
            Msg::Security(message) => {
                if let Some(security) = &mut self.security {
                    security.update(message);
                }
            }
            Msg::Updates(message) => {
                if let Some(updates) = &mut self.updates {
                    updates.update(message);
                }
            }
            Msg::Drivers(message) => {
                if let Some(drivers) = &mut self.drivers {
                    drivers.update(message);
                }
            }
            Msg::ShowRights => {
                self.rights = Status::None;
                return Task::ShowRights;
            }
            Msg::RightsShown(shown) => {
                self.rights = match shown {
                    Ok(()) => Status::None,
                    Err(_) => Status::Failed(ids::ERROR_PERMISSIONS, String::new()),
                };
            }
            Msg::Poll => {
                if let Some(display) = &mut self.display {
                    display.poll();
                }
                if let Some(locale) = &mut self.locale {
                    locale.poll();
                }
                if let Some(network) = &mut self.network {
                    network.wishes.poll();
                }
                if let Some(security) = &mut self.security {
                    security.poll();
                }
                if let Some(updates) = &mut self.updates {
                    updates.poll();
                }
                if let Some(drivers) = &mut self.drivers {
                    drivers.poll();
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

    fn opened_in_app(&self, result: Result<(), PickError>) -> Option<Msg> {
        Some(Msg::RightsShown(result))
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

    fn header(&self) -> Option<Header<'_, Msg>> {
        let header = Header::new();
        if !self.has_pages() {
            return Some(header);
        }
        let mut pages = self.pages().into_iter();
        let open = pages.find(|(section, _)| *section == self.section);
        let header = header.sidebar(SIDEBAR);
        Some(match open {
            Some((_, name)) => header.page(Text::id(name)),
            None => header,
        })
    }

    fn palette(&self, palette: &Palette) -> Option<Msg> {
        Some(Msg::Shown(card::theme_of(palette)))
    }

    fn view(&self) -> Element<'_, Msg> {
        let mut page = Vec::new();
        // The rest of the window, so a long message can take two lines.
        let mut room = Length::Fill;
        let status = match (self.section, &self.time, &self.locale, &self.logs) {
            (Section::Display, ..) if let Some(display) = &self.display => {
                page.extend(display.view());
                &display.status
            }
            (Section::Network, ..) if let Some(network) = &self.network => {
                page.extend(network.view());
                &network.wishes.status
            }
            (Section::Security, ..) if let Some(security) = &self.security => {
                page.extend(security.view());
                security.status()
            }
            (Section::Updates, ..) if let Some(updates) = &self.updates => {
                page.extend(updates.view());
                &updates.status
            }
            (Section::Drivers, ..) if let Some(drivers) = &self.drivers => {
                page.extend(drivers.view());
                &drivers.status
            }
            (Section::Permissions, ..) => {
                let show = line(ids::SHOW_RIGHTS, ids::SHOW_RIGHTS_HINT, Msg::ShowRights);
                page.extend([
                    label(Text::id(ids::PERMISSIONS_HINT))
                        .align(Align::Start)
                        .length(Length::Fixed(66)),
                    column(vec![show.id("show-rights")])
                        .length(Length::Shrink)
                        .panel(),
                ]);
                &self.rights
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
            Status::Warning(id) => label(Text::id(*id)).color(Role::Warning),
        };
        page.push(status.align(Align::Start).length(room).status());
        let page = column(page).spacing(10).padding(16);
        if self.has_pages() {
            row(vec![self.sidebar(), page])
        } else {
            page
        }
    }
}
