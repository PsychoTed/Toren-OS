// SPDX-License-Identifier: MIT OR Apache-2.0
//! File picks (ADR-0037 section 2): who may ask, and the open picks.
//!
//! The compositor admits a pick only for an app whose manifest declared
//! `files` (and `files-rw` for read-write opens and folders), only within a
//! second of user input to that window (the `RequestState` rule) unless no
//! dialog is shown, and only one per window. Admitted picks wait here for
//! the `powerbox` service, which draws the dialog and mints the
//! capabilities (ADR-0037 step 4). Until it has connected every admitted
//! kind of request is answered `Unavailable`.
//!
//! Besides the open picks this keeps what the powerbox must hear about
//! (apps that exited, so their grants go; Permissions pages to open) and
//! the dialog windows the compositor must take away (their pick ended on
//! the compositor's side).
#![forbid(unsafe_code)]

use crate::installed::AppId;
use crate::slots::{NoRoom, Slots};
use toren_gui_proto::installed::is_windows_program;
use toren_gui_proto::pick::{
    MAX_FILTER_BYTES, MAX_FILTER_LABEL_BYTES, MAX_PICK_NAME_BYTES, MAX_PICK_PATH_BYTES, valid_path,
};
use toren_gui_proto::{PickKind, PickRequest, PickTexts, Rejection};

/// A pick's texts (suggested name, filter label, extension list), kept
/// with its job: they stay out of [`Job`], which is copied on the
/// compositor's small stack.
const TEXT_BYTES: usize = MAX_PICK_NAME_BYTES + MAX_FILTER_LABEL_BYTES + MAX_FILTER_BYTES;

#[derive(Clone, Copy)]
struct Texts {
    bytes: [u8; TEXT_BYTES],
    lens: [u16; 3],
}

impl Default for Texts {
    fn default() -> Self {
        Self::NONE
    }
}

impl Texts {
    const NONE: Self = Self {
        bytes: [0; TEXT_BYTES],
        lens: [0; 3],
    };

    fn store(&mut self, texts: &PickTexts<'_>) -> bool {
        let parts = [texts.name, texts.label, texts.filter];
        if parts.iter().map(|t| t.len()).sum::<usize>() > TEXT_BYTES {
            return false;
        }
        let mut at = 0;
        for (len, part) in self.lens.iter_mut().zip(parts) {
            self.bytes[at..at + part.len()].copy_from_slice(part.as_bytes());
            *len = part.len() as u16;
            at += part.len();
        }
        true
    }

    fn get(&self) -> PickTexts<'_> {
        let mut at = 0;
        let mut part = |len: u16| {
            let text = &self.bytes[at..at + len as usize];
            at += len as usize;
            // Stored from `&str`s, whole.
            core::str::from_utf8(text).unwrap_or("")
        };
        PickTexts {
            name: part(self.lens[0]),
            label: part(self.lens[1]),
            filter: part(self.lens[2]),
        }
    }
}

/// Exited apps the powerbox has not heard about yet. When more exit
/// before it asks, the oldest is dropped: its capabilities died with its
/// process, only its grant rows wait for the powerbox's next cleanup.
const GONE: usize = 16;

/// A file that Files asked to open in the app for its type (`OpenInApp`),
/// or in one that the user chooses (`OpenWith`), until that app's window is
/// there, or the powerbox has the job for a Windows program, or the start
/// failed.
struct Opening {
    texts: Texts,
    step: Step,
    /// The window that asked, and its app.
    client: u64,
    from: AppIdentity,
}

/// What Files wants with a program (ADR-0082).
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
#[allow(clippy::large_enum_variant, reason = "there is no heap, and only one")]
pub enum Wanted {
    /// Start the one with this id, which a shortcut has.
    Start(AppId),
    /// Have the user choose one for a new shortcut.
    Choice,
}

/// A folder in Downloads that an installed app wants to show the user
/// (`ShowFolder`): Files starts for it, and hears which one it is with the home.
struct Showing {
    texts: Texts,
    /// The Files that it is for ([`AppIdentity::instance`]), once that has started.
    files: Option<u64>,
    /// What Files shows first then: [`DOWNLOADS`], or [`HOME`] when Files itself asked.
    place: &'static str,
}

/// Places of Files. What follows one is a folder there.
pub const DOWNLOADS: &str = "downloads";
const HOME: &str = "home";

/// `place` with the folder there, as Files is told it. `None` if there is no folder, or it does not fit.
fn folder_place<'a>(
    place: &str,
    folder: &str,
    buf: &'a mut [u8; MAX_PICK_NAME_BYTES],
) -> Option<&'a str> {
    if folder.is_empty() {
        return None;
    }
    let mut len = 0;
    for part in [place, ":", folder] {
        let end = len + part.len();
        buf.get_mut(len..end)?.copy_from_slice(part.as_bytes());
        len = end;
    }
    core::str::from_utf8(&buf[..len]).ok()
}

/// The user's Downloads, below the home.
const FETCHED: &str = "Downloads/";

/// `parts` in a row, if they fit.
fn join<'a>(parts: [&str; 2], buf: &'a mut [u8]) -> Option<&'a str> {
    let [start, rest] = parts;
    let len = start.len() + rest.len();
    let (to, after) = buf.get_mut(..len)?.split_at_mut(start.len());
    to.copy_from_slice(start.as_bytes());
    after.copy_from_slice(rest.as_bytes());
    core::str::from_utf8(&buf[..len]).ok()
}

/// Whether an installed app may have the file at `path` in [`FETCHED`] opened (`kind`): one in a folder there, and nothing that is hidden.
/// A program for Windows can only start, which the powerbox asks about, and nothing else can: the app does not choose which of the two it is.
fn may_open(kind: PickKind, path: &str) -> bool {
    let is_program = is_windows_program(path);
    valid_path(path)
        && path.len() <= MAX_PICK_PATH_BYTES - FETCHED.len()
        && path.contains('/')
        && !path.split('/').any(|name| name.starts_with('.'))
        && is_program == (kind == PickKind::StartFile)
}

/// What is next for a file to open.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Step {
    /// Look whether the user has chosen a Windows program for files like this.
    Look,
    /// The worker looks for it.
    Looks,
    /// Get the list of programs, to ask the user.
    List,
    /// The worker makes the list.
    Lists,
    /// The Apps menu asks the user.
    Asks,
    /// Start this one of Toren's apps, in `APPS`.
    Start(usize),
}

/// Launch grant bits (docs/ABI.md, "Session launcher"), from `app.conf`.
pub const GRANT_FILES: u32 = 1 << 2;
pub const GRANT_FILES_RW: u32 = 1 << 3;
/// `home` (ADR-0045): the powerbox gives the app the whole home folder. Between
/// the compositor and the powerbox only; the kernel never sees it
/// (`apps::request`).
pub const GRANT_HOME: u32 = 1 << 31;

/// Open picks at a time, besides one for each window. A window has at most
/// one that it asked for, and those that a start brings are soon over.
const SPARE: usize = 2;
/// Permissions pages waiting for the powerbox (one per app).
const PAGES: usize = 4;
/// Most `FileChosen` one `RecentFiles` answer may bring (the powerbox sends
/// the most recently used of the app's kept grants).
pub const MAX_RECENT: u8 = 8;

/// The app behind a window, recorded at launch. The instance ID names the
/// running app to the powerbox (its grants end when the app exits); it
/// counts up and is never reused within a session.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct AppIdentity {
    pub instance: u64,
    pub grants: u32,
    /// The manifest ID (ADR-0036), which names the app across sessions. Empty
    /// for an installed Linux app ([`Self::installed`]), whose names the
    /// desktop knows by its window.
    pub id: &'static str,
    /// Its menu label: a message ID in the desktop's texts.
    pub label: &'static str,
    /// The place or page it was opened for from the Apps menu, or empty. The
    /// powerbox passes it on with the home (ADR-0045), and the app may ask for
    /// it (`AskPage`).
    pub place: &'static str,
}

impl AppIdentity {
    /// Toren's Settings app. The names of installed apps are never in `id`.
    fn is_settings(self) -> bool {
        self.id == "settings"
    }

    /// The installed Linux app (ADR-0065) whose windows come with `ticket`. It
    /// may ask for files to open, and for a place to save to.
    pub fn installed(ticket: u64) -> Self {
        Self {
            // Toren's own apps count up from 1.
            instance: 1 << 63 | ticket,
            grants: GRANT_FILES,
            id: "",
            label: "",
            place: "",
        }
    }

    /// It can close all its windows and go on, for example to save a file. So
    /// it loses its files only when it has ended.
    pub fn is_installed(&self) -> bool {
        self.id.is_empty()
    }
}

/// Which app a Permissions page is about.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
#[allow(
    clippy::large_enum_variant,
    reason = "there is no heap, and room for a few"
)]
pub enum PageApp {
    /// One of Toren's own: its manifest ID and what the menu calls it.
    Own {
        id: &'static str,
        label: &'static str,
        grants: u32,
    },
    /// The installed app with this id (ADR-0065).
    Installed(AppId),
    /// None: the list of all.
    All,
}

/// A Permissions page to open (ADR-0037 section 5), over the window `parent` (from its title bar) or on its
/// own (from the Settings menu).
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct Page {
    pub app: PageApp,
    pub parent: Option<u64>,
    /// Not the page, but the question whether the installed app may reach the
    /// home network.
    pub asks_home: bool,
}

impl Page {
    /// The list of all apps.
    pub const LIST: Self = Self {
        app: PageApp::All,
        parent: None,
        asks_home: false,
    };

    /// The same window, whoever asked for it.
    fn is_same(&self, other: &Self) -> bool {
        self.app == other.app && self.asks_home == other.asks_home
    }
}

#[cfg(test)]
pub const SETTINGS_FOR_TESTS: AppIdentity = AppIdentity {
    instance: 4,
    grants: 0b11 | GRANT_FILES,
    id: "settings",
    label: "menu-app-settings",
    place: "",
};

/// An admitted pick.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct Job {
    pub serial: u64,
    /// The window (compositor client ID) the dialog is modal for.
    pub client: u64,
    pub app: u64,
    pub id: &'static str,
    pub label: &'static str,
    pub grants: u32,
    pub request: PickRequest,
    /// Handed to the powerbox already.
    pub dispatched: bool,
    /// The dialog window (compositor client ID) the powerbox shows it in.
    pub dialog: Option<u64>,
    /// `FileChosen`s queued for it: one for a dialog (no multiple
    /// selection yet), up to [`MAX_RECENT`] for `RecentFiles`.
    pub chosen: u8,
}

impl Job {
    /// The ticket of the Windows program that the file is for, which has no
    /// window that it goes to. `None` for one of Toren's apps.
    pub fn ticket(&self) -> Option<u64> {
        self.id.is_empty().then_some(self.app & !(1 << 63))
    }
}

/// A dialog window to take away: its pick ended before the powerbox
/// closed it. The serial tells it apart from a later window in the slot.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct Closing {
    pub dialog: u64,
    pub serial: u64,
}

pub struct Picker {
    jobs: Slots<Option<Job>>,
    texts: Slots<Texts>,
    /// The texts of the request being answered, until [`Self::start`].
    staged: Texts,
    next_serial: u64,
    powerbox: bool,
    gone: Slots<u64>,
    gone_len: usize,
    closing: Slots<Option<Closing>>,
    pages: [Option<Page>; PAGES],
    opening: Option<Opening>,
    showing: Option<Showing>,
    wanted: Option<Wanted>,
    /// What the user has copied or cut in a window of Files (ADR-0084): the path, and whether it was cut. The path is never written
    /// to a log.
    clip: Texts,
    cut: bool,
    /// Goes up with each. 0: there was none yet.
    clips: u64,
    /// The worker that starts Linux programs is there, and does not start one
    /// from a file now.
    can_start: bool,
    /// That worker is there: it knows the Windows programs.
    has_openers: bool,
}

impl Picker {
    pub const fn new() -> Self {
        Self {
            jobs: Slots::new(),
            texts: Slots::new(),
            staged: Texts::NONE,
            next_serial: 1,
            powerbox: false,
            gone: Slots::new(),
            gone_len: 0,
            closing: Slots::new(),
            pages: [None; PAGES],
            opening: None,
            showing: None,
            wanted: None,
            clip: Texts::NONE,
            cut: false,
            clips: 0,
            can_start: false,
            has_openers: false,
        }
    }

    /// Have room for the picks of this many windows.
    pub fn make_room(&mut self, windows: usize) -> Result<(), NoRoom> {
        self.gone.make_room(windows + GONE)?;
        self.closing.make_room(windows + SPARE)?;
        self.texts.make_room(windows + SPARE)?;
        self.jobs.make_room(windows + SPARE)
    }

    /// Keep the texts of the pick request being answered (from the
    /// message buffer, before the reply reuses it) for [`Self::start`].
    pub fn stage_texts(&mut self, texts: &PickTexts<'_>) {
        if !self.staged.store(texts) {
            self.staged = Texts::NONE;
        }
    }

    /// The texts of an open pick.
    pub fn texts(&self, serial: u64) -> Option<PickTexts<'_>> {
        let index = self.index(serial)?;
        Some(self.texts[index].get())
    }

    fn index(&self, serial: u64) -> Option<usize> {
        self.jobs
            .iter()
            .position(|job| job.is_some_and(|job| job.serial == serial))
    }

    /// An open pick by serial.
    pub fn job(&self, serial: u64) -> Option<&Job> {
        self.jobs[self.index(serial)?].as_ref()
    }

    /// Record the dialog window the powerbox got for a dispatched pick.
    pub fn set_dialog(&mut self, serial: u64, dialog: u64) {
        if let Some(index) = self.index(serial)
            && let Some(job) = &mut self.jobs[index]
        {
            job.dialog = Some(dialog);
        }
    }

    /// Mark that one more `FileChosen` of the pick is queued. False past
    /// its limit: one for a dialog (several files per pick are not
    /// supported yet), [`MAX_RECENT`] for `RecentFiles`.
    pub fn mark_chosen(&mut self, serial: u64) -> bool {
        match self
            .index(serial)
            .and_then(|index| self.jobs[index].as_mut())
        {
            Some(job) if job.dispatched => {
                let limit = if job.request.kind == PickKind::RecentFiles {
                    MAX_RECENT
                } else {
                    1
                };
                if job.chosen >= limit {
                    return false;
                }
                job.chosen += 1;
                true
            }
            _ => false,
        }
    }

    /// Ask the powerbox for an app's Permissions page. One per app waits at
    /// a time (asking again changes nothing); false when all are taken or
    /// no powerbox runs.
    pub fn request_page(&mut self, page: Page) -> bool {
        if !self.powerbox {
            return false;
        }
        if self.pages.iter().flatten().any(|p| p.is_same(&page)) {
            return true;
        }
        match self.pages.iter_mut().find(|p| p.is_none()) {
            Some(free) => {
                *free = Some(page);
                true
            }
            None => false,
        }
    }

    /// Whether [`Self::request_page`] would take it.
    fn has_room_for(&self, page: &Page) -> bool {
        let fits = |p: &Option<Page>| p.as_ref().is_none_or(|p| p.is_same(page));
        self.powerbox && self.pages.iter().any(fits)
    }

    /// The oldest Permissions page the powerbox has not seen.
    pub fn next_page(&mut self) -> Option<Page> {
        let page = self.pages[0].take();
        self.pages.rotate_left(1);
        page
    }

    /// The open pick a dialog window shows, if `client` is one.
    #[cfg(test)]
    pub fn dialog_job(&self, client: u64) -> Option<&Job> {
        self.jobs
            .iter()
            .flatten()
            .find(|job| job.dialog == Some(client))
    }

    /// An app exited: the powerbox removes its grants.
    pub fn app_exited(&mut self, app: u64) {
        if self.gone[..self.gone_len].contains(&app) {
            return;
        }
        if self.gone_len == self.gone.len() {
            self.gone.copy_within(1.., 0);
            self.gone_len -= 1;
        }
        self.gone[self.gone_len] = app;
        self.gone_len += 1;
    }

    /// The oldest exited app the powerbox has not heard about.
    pub fn take_gone(&mut self) -> Option<u64> {
        if self.gone_len == 0 {
            return None;
        }
        let app = self.gone[0];
        self.gone.copy_within(1.., 0);
        self.gone_len -= 1;
        Some(app)
    }

    #[cfg(test)]
    pub fn has_gone(&self) -> bool {
        self.gone_len != 0
    }

    /// A dialog window whose pick ended without it.
    pub fn take_closing(&mut self) -> Option<Closing> {
        self.closing.iter_mut().find_map(Option::take)
    }

    fn ended(&mut self, job: &Job) {
        if let Some(dialog) = job.dialog
            && let Some(free) = self.closing.iter_mut().find(|c| c.is_none())
        {
            *free = Some(Closing {
                dialog,
                serial: job.serial,
            });
        }
    }

    /// Check a request. `Ok` carries the serial [`Self::start`] will use;
    /// nothing changes until the answer is delivered.
    pub fn admit(
        &self,
        client: u64,
        app: Option<AppIdentity>,
        input_recent: bool,
        request: &PickRequest,
    ) -> Result<u64, Rejection> {
        let grants = app.map_or(0, |app| app.grants);
        // What an installed app opens, the dialog says it can change, and has a box for "read only".
        let asks_user =
            request.kind == PickKind::OpenFile && app.is_some_and(|app| app.is_installed());
        let needs_rw = request.write && request.kind != PickKind::SaveFile && !asks_user;
        // Every launched app has its own data folder (ADR-0038 section 5):
        // no manifest grant, but never a window the session started itself.
        let allowed = match request.kind {
            // An installed app has its own folder already.
            PickKind::AppData => app.is_some_and(|app| !app.is_installed()),
            // An installed app has one folder to show, by its name. Files may show any in the home.
            PickKind::ShowFolder => {
                let one = !self.staged.get().name.contains('/');
                grants & GRANT_HOME != 0 || (one && app.is_some_and(|app| app.is_installed()))
            }
            PickKind::ShowRights => app.is_some_and(AppIdentity::is_settings),
            // An installed app may have a file opened that it has fetched. The app for it gets the file, and the one that asked hears nothing.
            PickKind::OpenInApp | PickKind::StartFile if grants & GRANT_HOME == 0 => {
                app.is_some_and(|app| app.is_installed())
                    && may_open(request.kind, self.staged.get().name)
            }
            PickKind::Home
            | PickKind::StartProgram
            | PickKind::ChooseProgram
            | PickKind::Clip
            | PickKind::System
            | PickKind::OpenInApp
            | PickKind::OpenWith
            | PickKind::StartFile => grants & GRANT_HOME != 0,
            _ => grants & GRANT_FILES != 0 && (!needs_rw || grants & GRANT_FILES_RW != 0),
        };
        if !allowed || (request.kind.needs_input() && !input_recent) {
            return Err(Rejection::NotAllowed);
        }
        if request.kind == PickKind::Clip {
            // That there is nothing any more can come later than the press.
            let allowed = input_recent || self.staged.get().name.is_empty();
            return allowed
                .then_some(self.next_serial)
                .ok_or(Rejection::NotAllowed);
        }
        if self.active(client).is_some() {
            return Err(Rejection::PickerBusy);
        }
        // The powerbox has nothing to do with it.
        if request.kind == PickKind::ShowFolder {
            return match self.wants_files() {
                true => Err(Rejection::PickerBusy),
                false => Ok(self.next_serial),
            };
        }
        if matches!(
            request.kind,
            PickKind::StartProgram | PickKind::ChooseProgram
        ) {
            return match self.wanted {
                Some(_) => Err(Rejection::PickerBusy),
                None => Ok(self.next_serial),
            };
        }
        if !self.powerbox {
            return Err(Rejection::Unavailable);
        }
        if request.kind == PickKind::ShowRights {
            return match self.has_room_for(&Page::LIST) {
                true => Ok(self.next_serial),
                false => Err(Rejection::PickerBusy),
            };
        }
        if self.jobs.iter().all(Option::is_some) {
            return Err(Rejection::PickerBusy);
        }
        // One at a time: the powerbox takes the file back before the next.
        if request.kind == PickKind::StartFile {
            let starts = |job: &Job| job.request.kind == PickKind::StartFile;
            if self.jobs.iter().flatten().any(starts) {
                return Err(Rejection::PickerBusy);
            }
            if !self.can_start {
                return Err(Rejection::Unavailable);
            }
        }
        if matches!(request.kind, PickKind::OpenInApp | PickKind::OpenWith) {
            if self.opening.is_some() {
                return Err(Rejection::PickerBusy);
            }
            let own = crate::apps::opener(self.staged.get().name);
            if own.is_none() && !self.has_openers {
                return Err(Rejection::NoApp);
            }
        }
        Ok(self.next_serial)
    }

    /// The number of what the user has copied or cut last, the path and whether it was cut. An empty path: nothing any more.
    pub fn clip(&self) -> (u64, &str, bool) {
        (self.clips, self.clip.get().name, self.cut)
    }

    /// What Files wants with a program.
    pub fn take_wanted(&mut self) -> Option<Wanted> {
        self.wanted.take()
    }

    /// A number for a `FileChosen` that is for no pick.
    pub fn take_serial(&mut self) -> u64 {
        let serial = self.next_serial;
        self.next_serial += 1;
        serial
    }

    /// Whether Files has to start, to show a folder.
    pub fn wants_files(&self) -> bool {
        matches!(self.showing, Some(Showing { files: None, .. }))
    }

    /// The place that Files starts at then, if the folder is not to be found.
    pub fn showing_place(&self) -> &'static str {
        self.showing
            .as_ref()
            .map_or(DOWNLOADS, |showing| showing.place)
    }

    /// Files started for the folder, or could not.
    pub fn files_started(&mut self, instance: Option<u64>) {
        if self.wants_files()
            && let Some(showing) = &mut self.showing
        {
            showing.files = instance;
            if instance.is_none() {
                self.showing = None;
            }
        }
    }

    /// Whether a program from a file can start now.
    pub fn set_can_start(&mut self, can: bool) {
        self.can_start = can;
    }

    /// Whether there may be installed apps that open files. Without them Toren's own app opens a file, or none does, and
    /// nobody is asked.
    pub fn set_has_openers(&mut self, has: bool) {
        self.has_openers = has;
    }

    /// What is next for a file from Files, with its path.
    pub fn opening(&self) -> Option<(Step, &str)> {
        let opening = self.opening.as_ref()?;
        Some((opening.step, opening.texts.get().name))
    }

    pub fn set_step(&mut self, step: Step) {
        if let Some(opening) = &mut self.opening {
            opening.step = step;
        }
    }

    /// A Windows program opens it, whose windows come with `ticket`: the
    /// powerbox has the file for it. The desktop's worker brings it there
    /// (`Compositor::take_program`). False: there is no room.
    pub fn open_in_program(&mut self, ticket: u64) -> bool {
        let Some(opening) = self.opening.take() else {
            return false;
        };
        let program = AppIdentity::installed(ticket);
        let request = PickRequest::open_in_app();
        self.give(opening.client, program, &opening, request)
    }

    /// Give the file of `opening` to `app`, as a pick of its own.
    fn give(
        &mut self,
        client: u64,
        app: AppIdentity,
        opening: &Opening,
        request: PickRequest,
    ) -> bool {
        // The compositor's word for who asked, whatever that app sent.
        let mut texts = Texts::NONE;
        texts.store(&PickTexts {
            label: opening.from.id,
            ..opening.texts.get()
        });
        let index = self.add(client, app, request);
        if let Some(index) = index {
            self.texts[index] = texts;
        }
        index.is_some()
    }

    /// That app could not start: the file goes nowhere.
    pub fn cancel_opening(&mut self) {
        self.opening = None;
    }

    /// That app runs in window `client`: the powerbox gives it the file, as
    /// a pick of its own.
    pub fn opened(&mut self, client: u64, app: AppIdentity) {
        let Some(opening) = self.opening.take() else {
            return;
        };
        self.give(client, app, &opening, PickRequest::open_in_app());
    }

    /// Record an admitted pick after its `PickStarted` was delivered,
    /// with the texts staged by [`Self::stage_texts`].
    /// For `OpenInApp` and `OpenWith` the app for the file must be found and
    /// started first ([`Self::opening`]).
    pub fn start(&mut self, client: u64, app: AppIdentity, request: PickRequest) -> Option<u64> {
        if app.grants & GRANT_HOME == 0
            && matches!(request.kind, PickKind::OpenInApp | PickKind::StartFile)
        {
            let mut path = [0; MAX_PICK_PATH_BYTES];
            let name = join([FETCHED, self.staged.get().name], &mut path)?;
            let texts = PickTexts {
                name,
                ..PickTexts::NONE
            };
            let mut whole = Texts::NONE;
            whole.store(&texts);
            self.staged = whole;
        }
        if matches!(request.kind, PickKind::OpenInApp | PickKind::OpenWith) {
            let texts = core::mem::replace(&mut self.staged, Texts::NONE);
            let step = match crate::apps::opener(texts.get().name) {
                Some(index) if !self.has_openers => Step::Start(index),
                _ if request.kind == PickKind::OpenWith => Step::List,
                _ => Step::Look,
            };
            self.opening = Some(Opening {
                texts,
                step,
                client,
                from: app,
            });
            return None;
        }
        if request.kind == PickKind::ShowRights {
            self.request_page(Page::LIST);
            return None;
        }
        if request.kind == PickKind::Clip {
            self.clip = core::mem::replace(&mut self.staged, Texts::NONE);
            self.cut = request.write;
            self.clips += 1;
            return None;
        }
        if request.kind == PickKind::ChooseProgram {
            self.wanted = Some(Wanted::Choice);
            return None;
        }
        if request.kind == PickKind::StartProgram {
            let texts = core::mem::replace(&mut self.staged, Texts::NONE);
            self.wanted = Some(Wanted::Start(AppId::new(texts.get().name)));
            return None;
        }
        if request.kind == PickKind::ShowFolder {
            let texts = core::mem::replace(&mut self.staged, Texts::NONE);
            let place = match app.grants & GRANT_HOME {
                0 => DOWNLOADS,
                _ => HOME,
            };
            self.showing = Some(Showing {
                texts,
                files: None,
                place,
            });
            return None;
        }
        let index = self.add(client, app, request)?;
        self.jobs[index].map(|job| job.serial)
    }

    fn add(&mut self, client: u64, app: AppIdentity, request: PickRequest) -> Option<usize> {
        let serial = self.next_serial;
        let index = self.jobs.iter().position(Option::is_none)?;
        self.jobs[index] = Some(Job {
            serial,
            client,
            app: app.instance,
            id: app.id,
            label: app.label,
            grants: app.grants,
            request,
            dispatched: false,
            dialog: None,
            chosen: 0,
        });
        self.texts[index] = core::mem::replace(&mut self.staged, Texts::NONE);
        if request.kind == PickKind::Home {
            // The compositor's word for the place, whatever the app sent.
            let is_for = |showing: &mut Showing| showing.files == Some(app.instance);
            let shown = self.showing.take_if(is_for);
            let (place, name) = shown
                .as_ref()
                .map_or(("", ""), |shown| (shown.place, shown.texts.get().name));
            let mut long = [0; MAX_PICK_NAME_BYTES];
            let place = PickTexts {
                name: folder_place(place, name, &mut long).unwrap_or(app.place),
                ..PickTexts::NONE
            };
            self.texts[index] = Texts::NONE;
            self.texts[index].store(&place);
        }
        self.next_serial += 1;
        Some(index)
    }

    /// The pick the window asked for. A file it was started with
    /// (`OpenInApp`) does not count: it asked for nothing.
    pub fn active(&self, client: u64) -> Option<&Job> {
        self.jobs
            .iter()
            .flatten()
            .find(|job| job.client == client && job.request.kind != PickKind::OpenInApp)
    }

    /// Whether there is a pick or a page that the powerbox has not seen.
    #[cfg_attr(test, allow(dead_code))]
    pub fn waits(&self) -> bool {
        self.pages.iter().any(Option::is_some)
            || self.jobs.iter().flatten().any(|job| !job.dispatched)
    }

    /// The oldest pick the powerbox has not seen yet, marked as seen. Without
    /// a free window slot only picks that show no dialog (`RecentFiles`).
    pub fn next_undispatched(&mut self, window_free: bool) -> Option<Job> {
        let job = self
            .jobs
            .iter_mut()
            .flatten()
            .filter(|job| !job.dispatched && (window_free || !job.request.kind.shows_dialog()))
            .min_by_key(|job| job.serial)?;
        job.dispatched = true;
        Some(*job)
    }

    /// The pick is over (the powerbox answered, or gave up). A dialog
    /// window still open for it is listed for [`Self::take_closing`].
    pub fn end(&mut self, serial: u64) -> Option<Job> {
        let index = self.index(serial)?;
        let job = self.jobs[index].take()?;
        self.ended(&job);
        Some(job)
    }

    /// The window closed or its app exited: its picks end, and its dialog
    /// window goes (the powerbox sees it close and cancels).
    pub fn close_window(&mut self, client: u64) -> Option<Job> {
        let asked = self.active(client).map(|job| job.serial);
        let given = self.jobs.iter().flatten().find(|job| job.client == client);
        if let Some(serial) = given.map(|job| job.serial).filter(|s| Some(*s) != asked) {
            self.end(serial);
        }
        self.end(asked?)
    }

    /// The powerbox connected or went away. Going away ends every pick;
    /// the caller answers each window `PickEnded(Unavailable)`.
    pub fn set_powerbox(&mut self, connected: bool, mut ended: impl FnMut(Job)) {
        self.powerbox = connected;
        if !connected {
            self.gone_len = 0;
            self.pages = [None; PAGES];
            self.opening = None;
            for index in 0..self.jobs.len() {
                if let Some(job) = self.jobs[index].take() {
                    self.ended(&job);
                    ended(job);
                }
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const EDITOR: AppIdentity = AppIdentity {
        instance: 5,
        grants: 0b11 | GRANT_FILES,
        id: "notepad",
        label: "menu-app-notepad",
        place: "",
    };
    const OPEN: PickRequest = PickRequest::open_file(false, false);

    /// With room for eight picks.
    fn unconnected() -> Picker {
        let mut picker = Picker::new();
        picker.make_room(8 - SPARE).unwrap();
        picker
    }

    fn connected() -> Picker {
        let mut picker = unconnected();
        picker.set_powerbox(true, |_| unreachable!());
        picker
    }

    #[test]
    fn only_declared_apps_may_ask_and_only_right_after_input() {
        let picker = connected();
        assert_eq!(
            picker.admit(1, None, true, &OPEN),
            Err(Rejection::NotAllowed)
        );
        let no_files = AppIdentity {
            grants: 0b11,
            ..EDITOR
        };
        assert_eq!(
            picker.admit(1, Some(no_files), true, &OPEN),
            Err(Rejection::NotAllowed)
        );
        assert_eq!(
            picker.admit(1, Some(EDITOR), false, &OPEN),
            Err(Rejection::NotAllowed)
        );
        assert_eq!(picker.admit(1, Some(EDITOR), true, &OPEN), Ok(1));
        // Recent files show no dialog, so they need no user action.
        assert_eq!(
            picker.admit(1, Some(EDITOR), false, &PickRequest::recent_files()),
            Ok(1)
        );
    }

    #[test]
    fn every_launched_app_may_ask_for_its_data_folder() {
        let picker = connected();
        let data = PickRequest::app_data();
        assert_eq!(
            picker.admit(1, None, false, &data),
            Err(Rejection::NotAllowed)
        );
        let no_files = AppIdentity {
            grants: 0b11,
            ..EDITOR
        };
        assert_eq!(picker.admit(1, Some(no_files), false, &data), Ok(1));
    }

    #[test]
    fn only_the_home_grant_gives_the_home() {
        let picker = connected();
        let home = PickRequest::home();
        let app = |grants| Some(AppIdentity { grants, ..EDITOR });
        // Every other grant together is not enough.
        for asker in [None, app(!GRANT_HOME)] {
            assert_eq!(
                picker.admit(1, asker, true, &home),
                Err(Rejection::NotAllowed)
            );
        }
        // No dialog, so no user action.
        assert_eq!(picker.admit(1, app(GRANT_HOME), false, &home), Ok(1));
        // The powerbox hears which place the menu named.
        let mut picker = connected();
        let files = AppIdentity {
            grants: GRANT_HOME,
            place: "music",
            ..EDITOR
        };
        let serial = picker.start(1, files, home).unwrap();
        assert_eq!(picker.texts(serial).unwrap().name, "music");
        picker.end(serial);
        // And it opens nothing else.
        assert_eq!(
            picker.admit(1, app(GRANT_HOME), true, &OPEN),
            Err(Rejection::NotAllowed)
        );
    }

    #[test]
    fn only_the_home_grant_gives_the_system() {
        let picker = connected();
        let system = PickRequest::system();
        let app = |grants| Some(AppIdentity { grants, ..EDITOR });
        for asker in [None, app(!GRANT_HOME)] {
            assert_eq!(
                picker.admit(1, asker, true, &system),
                Err(Rejection::NotAllowed)
            );
        }
        assert_eq!(picker.admit(1, app(GRANT_HOME), false, &system), Ok(1));
    }

    #[test]
    fn read_write_opens_and_folders_need_files_rw_but_saves_do_not() {
        let picker = connected();
        let save = PickRequest::save_file();
        assert_eq!(picker.admit(1, Some(EDITOR), true, &save), Ok(1));
        for request in [
            PickRequest::open_file(true, false),
            PickRequest::open_folder(true),
        ] {
            assert_eq!(
                picker.admit(1, Some(EDITOR), true, &request),
                Err(Rejection::NotAllowed)
            );
            let rw = AppIdentity {
                grants: GRANT_FILES | GRANT_FILES_RW,
                ..EDITOR
            };
            assert_eq!(picker.admit(1, Some(rw), true, &request), Ok(1));
        }
        assert_eq!(
            picker.admit(1, Some(EDITOR), true, &PickRequest::open_folder(false)),
            Ok(1)
        );
    }

    #[test]
    fn without_the_powerbox_an_allowed_pick_is_unavailable() {
        let picker = unconnected();
        assert_eq!(
            picker.admit(1, Some(EDITOR), true, &OPEN),
            Err(Rejection::Unavailable)
        );
        // The permission answer comes first.
        assert_eq!(
            picker.admit(1, None, true, &OPEN),
            Err(Rejection::NotAllowed)
        );
    }

    #[test]
    fn one_pick_per_window_and_serials_never_repeat() {
        let mut picker = connected();
        assert_eq!(picker.start(1, EDITOR, OPEN), Some(1));
        assert_eq!(
            picker.admit(1, Some(EDITOR), true, &OPEN),
            Err(Rejection::PickerBusy)
        );
        assert_eq!(picker.admit(2, Some(EDITOR), true, &OPEN), Ok(2));
        assert_eq!(picker.start(2, EDITOR, OPEN), Some(2));
        assert_eq!(picker.end(1).map(|job| job.client), Some(1));
        assert_eq!(picker.admit(1, Some(EDITOR), true, &OPEN), Ok(3));
        assert_eq!(picker.close_window(2).map(|job| job.serial), Some(2));
        assert_eq!(picker.close_window(2), None);
        assert_eq!(picker.end(2), None);
    }

    #[test]
    fn the_table_is_bounded_and_dispatch_goes_oldest_first() {
        let mut picker = connected();
        for client in 0..8 {
            assert!(picker.start(client, EDITOR, OPEN).is_some());
        }
        assert_eq!(
            picker.admit(99, Some(EDITOR), true, &OPEN),
            Err(Rejection::PickerBusy)
        );
        assert_eq!(picker.start(99, EDITOR, OPEN), None);
        picker.end(1);
        assert_eq!(picker.start(42, EDITOR, OPEN), Some(9));
        let order: Vec<u64> = core::iter::from_fn(|| picker.next_undispatched(true))
            .map(|job| job.serial)
            .collect();
        assert_eq!(order, [2, 3, 4, 5, 6, 7, 8, 9]);
        assert_eq!(
            picker.active(42).map(|job| (job.app, job.dispatched)),
            Some((5, true))
        );
    }

    #[test]
    fn texts_stay_with_their_pick() {
        let mut picker = connected();
        picker.stage_texts(&PickTexts {
            name: "a.txt",
            label: "Text",
            filter: "txt",
        });
        let serial = picker.start(1, EDITOR, PickRequest::save_file()).unwrap();
        picker.stage_texts(&PickTexts::NONE);
        let other = picker.start(2, EDITOR, OPEN).unwrap();
        assert_eq!(
            picker.texts(serial),
            Some(PickTexts {
                name: "a.txt",
                label: "Text",
                filter: "txt"
            })
        );
        assert_eq!(picker.texts(other), Some(PickTexts::NONE));
        // A longest-possible set fits.
        let name = "n".repeat(MAX_PICK_NAME_BYTES);
        let label = "l".repeat(MAX_FILTER_LABEL_BYTES);
        let filter = ["abcdefg"; 8].join(" ");
        let texts = PickTexts {
            name: &name,
            label: &label,
            filter: &filter,
        };
        picker.stage_texts(&texts);
        let long = picker.start(3, EDITOR, PickRequest::save_file()).unwrap();
        assert_eq!(picker.texts(long), Some(texts));
    }

    #[test]
    fn a_pick_ending_without_its_dialog_takes_the_dialog_away() {
        let mut picker = connected();
        let serial = picker.start(1, EDITOR, OPEN).unwrap();
        let job = picker.next_undispatched(true).unwrap();
        picker.set_dialog(job.serial, 6);
        assert_eq!(picker.dialog_job(6).map(|job| job.client), Some(1));
        assert!(picker.mark_chosen(serial));
        assert!(!picker.mark_chosen(serial));
        assert_eq!(picker.job(serial).map(|job| job.id), Some("notepad"));
        assert_eq!(picker.take_closing(), None);
        picker.close_window(1);
        assert_eq!(picker.take_closing(), Some(Closing { dialog: 6, serial }));
        assert_eq!(picker.take_closing(), None);
        assert_eq!(picker.dialog_job(6), None);
        // An undispatched pick has no dialog yet.
        picker.start(1, EDITOR, OPEN);
        assert!(!picker.mark_chosen(2));
        picker.close_window(1);
        assert_eq!(picker.take_closing(), None);
    }

    #[test]
    fn recent_files_bring_several_files_up_to_the_limit() {
        let mut picker = connected();
        let serial = picker
            .start(1, EDITOR, PickRequest::recent_files())
            .unwrap();
        // Not before the powerbox has it.
        assert!(!picker.mark_chosen(serial));
        // It needs no window slot.
        picker.start(2, EDITOR, OPEN);
        assert_eq!(
            picker.next_undispatched(false).map(|j| j.serial),
            Some(serial)
        );
        assert_eq!(picker.next_undispatched(false), None);
        for _ in 0..MAX_RECENT {
            assert!(picker.mark_chosen(serial));
        }
        assert!(!picker.mark_chosen(serial));
    }

    #[test]
    fn permissions_pages_wait_one_per_app_and_go_with_the_powerbox() {
        let own = |id| PageApp::Own {
            id,
            label: "menu-app-x",
            grants: GRANT_FILES,
        };
        let page = |id| Page {
            app: own(id),
            parent: None,
            asks_home: false,
        };
        let mut picker = unconnected();
        assert!(!picker.request_page(page("a")));
        picker.set_powerbox(true, |_| {});
        assert!(picker.request_page(page("a")));
        assert!(picker.request_page(Page {
            parent: Some(3),
            ..page("a")
        }));
        for id in ["b", "c", "d"] {
            assert!(picker.request_page(page(id)));
        }
        assert!(!picker.request_page(page("e")));
        assert_eq!(
            picker.next_page().map(|p| (p.app, p.parent)),
            Some((own("a"), None))
        );
        assert_eq!(picker.next_page().map(|p| p.app), Some(own("b")));
        assert!(picker.request_page(page("e")));
        assert_eq!(picker.next_page().map(|p| p.app), Some(own("c")));
        let installed = Page {
            app: PageApp::Installed(AppId::new("org.kde.kmines")),
            parent: Some(2),
            asks_home: false,
        };
        assert!(picker.request_page(installed) && picker.request_page(installed));
        assert_eq!(picker.pages.iter().flatten().count(), 3);
        // The question about the same app is another window.
        let question = Page {
            asks_home: true,
            ..installed
        };
        assert!(picker.request_page(question) && picker.request_page(question));
        assert_eq!(picker.pages.iter().flatten().count(), 4);
        // The list of all is one more, and only one.
        let list = Page::LIST;
        let show = PickRequest::show_rights();
        let busy = Err(Rejection::PickerBusy);
        assert_eq!(picker.admit(1, Some(SETTINGS_FOR_TESTS), true, &show), busy);
        assert!(!picker.request_page(list));
        picker.next_page();
        assert!(picker.request_page(list) && picker.request_page(list));
        assert_eq!(picker.pages.iter().flatten().count(), 4);
        picker.set_powerbox(false, |_| {});
        assert_eq!(picker.next_page(), None);
    }

    #[test]
    fn exited_apps_queue_for_the_powerbox_oldest_dropped_first() {
        let mut picker = connected();
        assert!(!picker.has_gone());
        picker.app_exited(4);
        picker.app_exited(4);
        assert_eq!(picker.take_gone(), Some(4));
        assert_eq!(picker.take_gone(), None);
        for app in 0..picker.gone.len() as u64 + 2 {
            picker.app_exited(app);
        }
        assert_eq!(picker.take_gone(), Some(2));
        picker.set_powerbox(false, |_| {});
        assert!(!picker.has_gone());
    }

    #[test]
    fn losing_the_powerbox_ends_every_pick() {
        let mut picker = connected();
        picker.start(1, EDITOR, OPEN);
        picker.start(2, EDITOR, PickRequest::recent_files());
        let mut ended = Vec::new();
        picker.set_powerbox(false, |job| ended.push(job.client));
        assert_eq!(ended, [1, 2]);
        assert_eq!(picker.active(1), None);
        assert_eq!(
            picker.admit(1, Some(EDITOR), true, &OPEN),
            Err(Rejection::Unavailable)
        );
    }

    #[test]
    fn a_file_from_files_goes_to_the_app_for_its_type_and_to_no_other() {
        let mut picker = connected();
        let open = PickRequest::open_in_app();
        let files = AppIdentity {
            grants: GRANT_HOME,
            id: "files",
            ..EDITOR
        };
        let path = |name| PickTexts {
            name,
            ..PickTexts::NONE
        };
        picker.stage_texts(&path("Photos/a.png"));
        // Only the file manager, and only right after a click or key.
        assert_eq!(
            picker.admit(1, Some(EDITOR), true, &open),
            Err(Rejection::NotAllowed)
        );
        assert_eq!(
            picker.admit(1, Some(files), false, &open),
            Err(Rejection::NotAllowed)
        );
        picker.stage_texts(&path("Photos/a.exe"));
        assert_eq!(
            picker.admit(1, Some(files), true, &open),
            Err(Rejection::NoApp)
        );
        picker.stage_texts(&path("Photos/a.png"));
        assert!(picker.admit(1, Some(files), true, &open).is_ok());
        assert_eq!(picker.start(1, files, open), None);
        // Nothing for the powerbox before the other app runs.
        assert!(picker.next_undispatched(true).is_none());
        let viewer = crate::apps::opener("a.png").unwrap();
        assert_eq!(
            picker.opening(),
            Some((Step::Start(viewer), "Photos/a.png"))
        );
        picker.stage_texts(&path("b.png"));
        assert_eq!(
            picker.admit(1, Some(files), true, &open),
            Err(Rejection::PickerBusy)
        );
        let viewer = AppIdentity {
            instance: 9,
            ..EDITOR
        };
        picker.opened(2, viewer);
        assert_eq!(picker.opening(), None);
        let job = picker.next_undispatched(false).unwrap();
        assert_eq!((job.client, job.app, job.request), (2, 9, open));
        let texts = picker.texts(job.serial).unwrap();
        assert_eq!((texts.name, texts.label), ("Photos/a.png", "files"));
        // The app may ask for a pick of its own meanwhile; both end with it.
        assert!(picker.admit(2, Some(viewer), true, &OPEN).is_ok());
        picker.stage_texts(&PickTexts::NONE);
        let own = picker.start(2, viewer, OPEN).unwrap();
        assert!(picker.mark_chosen(job.serial) && !picker.mark_chosen(job.serial));
        picker.close_window(2);
        assert!(picker.job(own).is_none() && picker.job(job.serial).is_none());
    }

    #[test]
    fn an_installed_app_opens_what_it_fetched() {
        let mut picker = connected();
        picker.set_can_start(true);
        picker.set_has_openers(true);
        let app = AppIdentity::installed(5);
        let (open, start) = (PickRequest::open_in_app(), PickRequest::start_file());
        let path = |name| PickTexts {
            name,
            ..PickTexts::NONE
        };
        let no = Err(Rejection::NotAllowed);
        let most = MAX_PICK_PATH_BYTES - FETCHED.len();
        let longest = format!("F/{}/", "x".repeat(200));
        let longest = format!("{longest}{}", "y".repeat(most - longest.len()));
        let too_long = format!("{longest}y");
        for name in [
            "",
            "a.zip",
            "/a.zip",
            "Firefox/",
            "Firefox/../../Documents/a.zip",
            "Firefox/.hidden/a.zip",
            "Firefox/a.exe",
            &too_long,
        ] {
            picker.stage_texts(&path(name));
            assert_eq!(picker.admit(1, Some(app), true, &open), no, "{name}");
        }
        picker.stage_texts(&path("Firefox/a.zip"));
        // That it is a program is not the app's word.
        assert_eq!(picker.admit(1, Some(app), true, &start), no);
        assert_eq!(picker.admit(1, Some(app), false, &open), no);
        assert_eq!(picker.admit(1, Some(EDITOR), true, &open), no);
        let with = PickRequest::open_with();
        assert_eq!(picker.admit(1, Some(app), true, &with), no);
        assert!(picker.admit(1, Some(app), true, &open).is_ok());
        assert_eq!(picker.start(1, app, open), None);
        let opening = picker.opening().unwrap();
        assert_eq!(opening, (Step::Look, "Downloads/Firefox/a.zip"));
        picker.cancel_opening();

        picker.stage_texts(&path("Firefox/a.EXE"));
        assert_eq!(picker.admit(1, Some(app), false, &start), no);
        assert!(picker.admit(1, Some(app), true, &start).is_ok());
        let serial = picker.start(1, app, start).unwrap();
        let texts = picker.texts(serial).unwrap();
        assert_eq!((texts.name, texts.label), ("Downloads/Firefox/a.EXE", ""));
        // One question at a time.
        let busy = Err(Rejection::PickerBusy);
        picker.stage_texts(&path("Firefox/b.exe"));
        assert_eq!(picker.admit(1, Some(app), true, &start), busy);

        picker.stage_texts(&path(&longest));
        assert!(picker.admit(2, Some(app), true, &open).is_ok());
        picker.start(2, app, open);
        assert!(picker.opening().unwrap().1.ends_with(&longest));
    }

    #[test]
    fn a_file_for_a_windows_program_goes_to_the_desktop() {
        let mut picker = connected();
        let files = AppIdentity {
            grants: GRANT_HOME,
            id: "files",
            ..EDITOR
        };
        let (open, with) = (PickRequest::open_in_app(), PickRequest::open_with());
        for (request, name, has_openers, step) in [
            // Without programs there is nothing to choose from.
            (open, "a.xyz", false, None),
            (with, "a.xyz", false, None),
            (open, "a", true, Some(Step::Look)),
            (open, "a.png", true, Some(Step::Look)),
            (with, "a.png", true, Some(Step::List)),
        ] {
            picker.set_has_openers(has_openers);
            let texts = PickTexts {
                name,
                ..PickTexts::NONE
            };
            picker.stage_texts(&texts);
            let admitted = picker.admit(1, Some(files), true, &request);
            assert_eq!(admitted.is_ok(), step.is_some(), "{name}");
            let Some(step) = step else { continue };
            assert_eq!(picker.start(1, files, request), None);
            assert_eq!(picker.opening(), Some((step, name)));
            for next in [Step::Looks, Step::Lists, Step::Asks] {
                picker.set_step(next);
                assert_eq!(picker.opening(), Some((next, name)));
            }
            assert!(picker.next_undispatched(true).is_none());
            assert!(picker.open_in_program(5));
            assert_eq!(picker.opening(), None);
            let job = picker.next_undispatched(false).unwrap();
            assert_eq!((job.ticket(), job.request), (Some(5), open));
            assert_eq!(job.app, AppIdentity::installed(5).instance);
            let texts = picker.texts(job.serial).unwrap();
            assert_eq!((texts.name, texts.label), (name, "files"));
            picker.end(job.serial);
        }
        assert!(!picker.open_in_program(5));
        // One of Toren's apps has a window that the file goes to.
        picker.start(1, files, OPEN);
        assert_eq!(picker.next_undispatched(true).unwrap().ticket(), None);
    }

    #[test]
    fn an_app_that_did_not_start_gets_no_file() {
        let mut picker = connected();
        let files = AppIdentity {
            grants: GRANT_HOME,
            ..EDITOR
        };
        picker.stage_texts(&PickTexts {
            name: "a.png",
            ..PickTexts::NONE
        });
        picker.start(1, files, PickRequest::open_in_app());
        picker.cancel_opening();
        picker.opened(2, EDITOR);
        assert!(picker.next_undispatched(true).is_none());
    }

    #[test]
    fn only_settings_opens_the_list_of_rights_and_only_after_a_press() {
        let mut picker = connected();
        let show = PickRequest::show_rights();
        let no = Err(Rejection::NotAllowed);
        let installed = AppIdentity::installed(5);
        for app in [None, Some(EDITOR), Some(installed)] {
            assert_eq!(picker.admit(1, app, true, &show), no);
        }
        let settings = Some(SETTINGS_FOR_TESTS);
        assert_eq!(picker.admit(1, settings, false, &show), no);
        assert!(picker.admit(1, settings, true, &show).is_ok());
        assert_eq!(picker.start(1, SETTINGS_FOR_TESTS, show), None);
        assert!(picker.next_undispatched(true).is_none());
        assert_eq!(picker.next_page(), Some(Page::LIST));
        picker.set_powerbox(false, |_| {});
        let none = Err(Rejection::Unavailable);
        assert_eq!(picker.admit(1, settings, true, &show), none);
    }

    #[test]
    fn only_files_has_programs_started_and_chosen_one_at_a_time() {
        let mut picker = Picker::new();
        let start = PickRequest::start_program();
        let choose = PickRequest::choose_program();
        let files = AppIdentity {
            grants: GRANT_HOME,
            ..EDITOR
        };
        for request in [start, choose] {
            for app in [None, Some(EDITOR), Some(AppIdentity::installed(5))] {
                let no = Err(Rejection::NotAllowed);
                assert_eq!(picker.admit(1, app, true, &request), no);
            }
            let late = picker.admit(1, Some(files), false, &request);
            assert_eq!(late, Err(Rejection::NotAllowed));
        }
        picker.stage_texts(&PickTexts {
            name: "org.example.Mines",
            ..PickTexts::default()
        });
        assert!(picker.admit(1, Some(files), true, &start).is_ok());
        assert_eq!(picker.start(1, files, start), None);
        let busy = Err(Rejection::PickerBusy);
        assert_eq!(picker.admit(1, Some(files), true, &choose), busy);
        let id = AppId::new("org.example.Mines");
        assert_eq!(picker.take_wanted(), Some(Wanted::Start(id)));
        assert_eq!(picker.start(1, files, choose), None);
        assert_eq!(picker.take_wanted(), Some(Wanted::Choice));
        assert_eq!(picker.take_wanted(), None);
    }

    #[test]
    fn files_starts_at_the_folder_that_an_app_shows() {
        let mut picker = connected();
        let show = PickRequest::show_folder();
        let app = AppIdentity::installed(5);
        let files = AppIdentity {
            instance: 7,
            grants: GRANT_HOME,
            place: DOWNLOADS,
            ..EDITOR
        };
        let long = "x".repeat(MAX_PICK_NAME_BYTES);
        let no = Err(Rejection::NotAllowed);
        assert_eq!(picker.admit(1, Some(EDITOR), true, &show), no);
        assert_eq!(picker.admit(1, Some(files), false, &show), no);
        assert_eq!(picker.admit(1, Some(app), false, &show), no);
        // An installed app names a folder in Downloads; only Files has paths.
        picker.stage_texts(&PickTexts {
            name: "Firefox/../Documents",
            ..PickTexts::NONE
        });
        assert_eq!(picker.admit(1, Some(app), true, &show), no);
        picker.stage_texts(&PickTexts {
            name: "Desktop/Letters",
            ..PickTexts::NONE
        });
        assert!(picker.admit(1, Some(files), true, &show).is_ok());
        picker.start(1, files, show);
        assert_eq!(picker.showing_place(), "home");
        picker.files_started(Some(files.instance));
        let serial = picker.start(2, files, PickRequest::home()).unwrap();
        assert_eq!(picker.texts(serial).unwrap().name, "home:Desktop/Letters");
        picker.end(serial);
        for (name, place) in [("Firefox", "downloads:Firefox"), (&long, DOWNLOADS)] {
            assert!(picker.admit(1, Some(app), true, &show).is_ok());
            picker.stage_texts(&PickTexts {
                name,
                ..PickTexts::NONE
            });
            assert_eq!(picker.start(1, app, show), None);
            assert!(picker.wants_files() && picker.next_undispatched(true).is_none());
            let busy = Err(Rejection::PickerBusy);
            assert_eq!(picker.admit(1, Some(app), true, &show), busy);
            picker.files_started(Some(files.instance));
            assert!(!picker.wants_files());
            // Another Files, which was there before, and that one twice.
            let other = AppIdentity {
                instance: 6,
                ..files
            };
            for (app, place) in [(other, DOWNLOADS), (files, place), (files, DOWNLOADS)] {
                let serial = picker.start(2, app, PickRequest::home()).unwrap();
                assert_eq!(picker.texts(serial).unwrap().name, place);
                picker.end(serial);
            }
        }
        // It could not start.
        picker.start(1, app, show);
        picker.files_started(None);
        assert!(!picker.wants_files());
        assert!(picker.admit(1, Some(app), true, &show).is_ok());
    }

    /// A Linux app from Flathub: files to open and a place to save to, and only
    /// right after a click or a key, as for the others.
    #[test]
    fn an_installed_app_may_ask_for_files_but_not_for_folders_to_change() {
        let picker = connected();
        let app = AppIdentity::installed(5);
        assert!(app.is_installed() && !EDITOR.is_installed());
        assert_ne!(app.instance, AppIdentity::installed(6).instance);
        assert_ne!(app.instance, EDITOR.instance);
        let save = PickRequest::save_file();
        let open = PickRequest::open_file(true, false);
        for request in [OPEN, open, save] {
            assert!(picker.admit(1, Some(app), true, &request).is_ok());
            assert_eq!(
                picker.admit(1, Some(app), false, &request),
                Err(Rejection::NotAllowed)
            );
        }
        for request in [
            PickRequest::open_folder(true),
            PickRequest::app_data(),
            PickRequest::home(),
            PickRequest::system(),
            PickRequest::open_in_app(),
        ] {
            let answer = picker.admit(1, Some(app), true, &request);
            assert_eq!(answer, Err(Rejection::NotAllowed), "{request:?}");
        }
    }
}
