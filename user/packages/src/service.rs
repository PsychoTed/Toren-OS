// SPDX-License-Identifier: MIT OR Apache-2.0
//! The package service: does what the window of the app library asks for (`toren_gui_proto::library`), one thing at a time.
//!
//! The first thread answers at once from the [`Board`]. The second does the work and writes on the board how far it is. It
//! has the folder `/apps` only while it does something, so that the shell's `apps` can have it in between.
//!
//! The service lives as long as the desktop. What is being installed goes on when the window closes; with the desktop it ends,
//! and what is not whole then does not count as installed (`toren_packages`).

extern crate alloc;

use crate::disk::Folder;
use crate::files;
use crate::lock::Lock;
use crate::target::{Flathub, KEY, SPARE, code, now, start_worker};
use alloc::string::String;
use alloc::vec::Vec;
use core::sync::atomic::{AtomicBool, AtomicU32, Ordering};
use libtoren::startup::Startup;
use libtoren::{
    Deadline, Endpoint, Error as SystemError, Handle, Message, Notification, OwnedHandle,
    clock_get, flags, mem_create, mem_map_object, mem_unmap, rights, window,
};
use toren_flatpak::Keys;
use toren_gui_proto::library::{MAX_ENCODED, Request, State, Work};
use toren_net::{protocol::ERR_OFFLINE, why};
use toren_packages::{Error, PROTON, Packages, Progress, Result};

/// How long the list of apps is good without asking the server. Flathub's changes many times a day, and is 14 MB.
const FRESH: u64 = 24 * 60 * 60;
const PAGE: u64 = 4096;
/// Between two attempts to fetch what the user wanted when Toren was installed: at first, and at most. There may be no
/// network yet, or for a long time.
const PAUSE: u64 = 15_000_000_000;
const PAUSE_MAX: u64 = 600_000_000_000;
/// Before it tries again to read what is installed.
const READ_AGAIN: u64 = 2_000_000_000;
/// Before the next step when the last one went well.
const SOON: u64 = 1_000_000_000;
/// Where a text is written before others can read it.
const TEXT_AT: u64 = 0x6000_0000;

/// A text or the pictures for the window, and how long it is.
type Text = (OwnedHandle, u64);

struct Board {
    shelf: Option<Text>,
    installed: Option<Text>,
    icons: Option<Text>,
    /// How often they were replaced.
    shelves: u32,
    changes: u32,
    pictures: u32,
    work: Work,
    /// Whether the second thread has seen what `work` says.
    is_new: bool,
    /// Whether there can be newer pictures. They are fetched when there is nothing else to do.
    wants_icons: bool,
    /// Ask the server although the list is fresh.
    now: bool,
    trouble: u32,
    done: u64,
    of: u64,
    id: String,
    /// The user's, from the window when it opens.
    language: String,
    /// The service itself ordered what is being done ([`Wanted`]), so what the user wants goes first.
    gives_way: bool,
    /// It was stopped for that.
    gave_way: bool,
    /// The two parts of `installed`: what is, and what will be by itself.
    there: String,
    to_come: String,
}

static BOARD: Lock<Board> = Lock::new(Board {
    shelf: None,
    installed: None,
    icons: None,
    shelves: 0,
    changes: 0,
    pictures: 0,
    work: Work::Nothing,
    is_new: false,
    wants_icons: false,
    now: false,
    trouble: 0,
    done: 0,
    of: 0,
    id: String::new(),
    language: String::new(),
    gives_way: false,
    gave_way: false,
    there: String::new(),
    to_come: String::new(),
});
static STOP: AtomicBool = AtomicBool::new(false);
static WAKE: AtomicU32 = AtomicU32::new(0);
static NET: AtomicU32 = AtomicU32::new(0);
static FILES: AtomicU32 = AtomicU32::new(0);

/// Whether the user wants no more of what is being fetched.
pub fn is_stopped() -> bool {
    STOP.load(Ordering::Acquire)
}

/// Serves until the desktop has ended.
pub fn run(start: &Startup<'_>, requests: Endpoint) -> u32 {
    let Some(files) = start.capability("tfs") else {
        return 1;
    };
    let Ok(wake) = Notification::create() else {
        return 1;
    };
    FILES.store(files.raw(), Ordering::Release);
    WAKE.store(wake.handle().raw(), Ordering::Release);
    let net = start.capability("net").map_or(0, Handle::raw);
    NET.store(net, Ordering::Release);
    if crate::heap::init().is_err() || start_worker(true).is_err() {
        return 1;
    }
    let ended = answer(requests, Notification(wake.handle()));
    u32::from(ended != SystemError::PeerDead)
}

/// Answers until there is nobody left who could ask.
fn answer(requests: Endpoint, wake: Notification) -> SystemError {
    loop {
        let mut buf = [0; MAX_ENCODED];
        let mut message = match Message::new(&mut buf) {
            Ok(message) => message,
            Err(error) => return error,
        };
        let mut token = match requests.recv(&mut message, Deadline::Never) {
            Ok(token) => token,
            Err(error) => return error,
        };
        for handle in message.caps() {
            let _ = handle.close();
        }
        let mut out = [0; MAX_ENCODED];
        let mut text = None;
        let len = match Request::decode(message.bytes()) {
            Ok(request @ (Request::Shelf | Request::Installed | Request::Icons)) => {
                let shared = BOARD.with(|board| board.share(request));
                let len = shared.as_ref().map(|(_, len)| *len);
                text = shared.map(|(text, _)| text);
                request.encode_text(len, &mut out)
            }
            Ok(Request::State) => BOARD.with(|board| board.state().encode(&mut out)),
            Ok(request) => {
                let yes = BOARD.with(|board| board.order(request));
                if yes {
                    let _ = wake.signal(1);
                }
                request.encode_yes(yes, &mut out)
            }
            // Not a request: an empty answer.
            Err(_) => Ok(0),
        };
        let len = len.ok().filter(|len| *len <= token.capacity());
        if let Ok(mut answer) = Message::new(&mut out)
            && answer.set_len(len.unwrap_or(0)).is_ok()
        {
            if let Some(text) = &text
                && answer.push_cap(text.handle()).is_err()
            {
                continue;
            }
            // A window that is gone does not stop the service: the next `recv` does.
            if token.reply(answer).is_ok() {
                // It moved with the answer.
                core::mem::forget(text);
            }
        }
    }
}

impl Board {
    fn state(&self) -> State<'_> {
        State {
            shelf: self.shelves,
            installed: self.changes,
            icons: self.pictures,
            work: self.work,
            trouble: self.trouble,
            done: self.done,
            of: self.of,
            gives_way: self.gives_way,
            id: &self.id,
        }
    }

    /// A text for the window to read.
    fn share(&self, request: Request<'_>) -> Option<Text> {
        let text = match request {
            Request::Shelf => self.shelf.as_ref(),
            Request::Icons => self.icons.as_ref(),
            _ => self.installed.as_ref(),
        };
        let (text, len) = text?;
        let read = rights::READ | rights::MAP;
        let shared = text.handle().derive(read, flags::TRANSFERABLE).ok()?;
        Some((shared, *len))
    }

    /// Whether the service does what `request` says.
    fn order(&mut self, request: Request<'_>) -> bool {
        if request == Request::Stop {
            let can_stop = !matches!(self.work, Work::Nothing | Work::Removes | Work::CleansUp);
            if self.work == Work::FetchesIcons {
                self.wants_icons = false;
            }
            if can_stop && self.is_new {
                // It has not begun.
                (self.is_new, self.work) = (false, Work::Nothing);
            }
            STOP.store(can_stop, Ordering::Release);
            return can_stop;
        }
        let is_free = matches!(self.work, Work::Nothing | Work::FetchesIcons);
        // A window that only looks at the list does not stop anything.
        let gives_way = self.gives_way && !matches!(request, Request::Look { .. });
        if !is_free && !gives_way {
            return false;
        }
        if gives_way && self.work != Work::CleansUp && request == Request::Install(&self.id) {
            // It is on its way already. From now on it is the user's.
            self.gives_way = false;
            return true;
        }
        let (work, id) = match request {
            Request::Look { now, language } => {
                (self.now, self.language) = (now, language.into());
                (Work::Looks, "")
            }
            Request::Install(id) => (Work::Installs, id),
            Request::Remove(id) => (Work::Removes, id),
            // All that are old.
            Request::Update => (Work::Installs, ""),
            _ => return false,
        };
        // The second thread ends what it does, and clears this when it begins with the next.
        STOP.store(self.work != Work::Nothing, Ordering::Release);
        self.gave_way |= !is_free;
        self.gives_way = false;
        (self.work, self.is_new, self.id) = (work, true, id.into());
        (self.trouble, self.done, self.of) = (0, 0, 0);
        true
    }
}

/// The second thread.
pub fn work() -> ! {
    let mut wanted = Wanted::default();
    wanted.begin();
    loop {
        let (new, work, now, id) = BOARD.with(|board| {
            let new = core::mem::take(&mut board.is_new);
            if new {
                STOP.store(false, Ordering::Release);
            }
            (new, board.work, board.now, board.id.clone())
        });
        if !new {
            let wake = Handle::from_raw(WAKE.load(Ordering::Acquire));
            match wake.map(|wake| Notification(wake).wait(wanted.until())) {
                Ok(Ok(1)) => {}
                Ok(Err(SystemError::TimedOut)) if !wanted.is_read => wanted.begin(),
                Ok(Err(SystemError::TimedOut)) => wanted.order(),
                _ => libtoren::exit(1),
            }
            continue;
        }
        let result = do_it(work, now, &id);
        if !wanted.is_read {
            wanted.begin();
        }
        let is_quiet = wanted.heard(work, &id, result);
        wanted.tell();
        let goes_on = BOARD.with(|board| {
            board.ends(work, if is_quiet { Ok(()) } else { result });
            board.work == Work::FetchesIcons
        });
        if goes_on && wanted.is_before_pictures() {
            wanted.order();
        }
    }
}

/// The apps that the user wanted when Toren was installed (`toren_packages`, `want`).
#[derive(Default)]
struct Wanted {
    /// It knows what is wanted. Until it does it tries again.
    is_read: bool,
    /// Each with why it did not come so far ([`code`]), or 0.
    ids: Vec<(String, u32)>,
    /// Those that will never come, which the window says until the next start.
    lost: Vec<(String, u32)>,
    /// Why it could not read what is wanted, the last time.
    unread: Option<Error>,
    /// How long it waits now. 0: [`PAUSE`].
    pause: u64,
    /// The service itself asked for what is being done.
    asked: bool,
    /// There is a list of apps for the window, or none to be had. It comes first: the window has nothing to show without it, and
    /// an app can take a long time.
    has_list: bool,
    /// The user's language when Toren was installed.
    language: String,
}

impl Wanted {
    /// Reads what is installed and what is wanted, and removes what was never finished.
    fn begin(&mut self) {
        let read = || {
            let keys = Keys::parse(KEY)?;
            // The time is for what the server says, and a computer can learn it from the network only.
            // A window can have said the language by now, and an app that lacks it has more to fetch.
            let language = BOARD.with(|board| board.language.clone());
            let mut packages = packages_at(&keys, &language, now().unwrap_or(0))?;
            show_installed(&mut packages)?;
            let wanted = packages.still_wanted()?;
            let _ = packages.clean();
            Ok(wanted)
        };
        match read() {
            Ok(all) => {
                self.is_read = true;
                if let Some(error) = self.unread.take() {
                    BOARD.with(|board| {
                        if board.trouble == code(error) {
                            board.trouble = 0;
                        }
                    });
                }
                self.take(all);
                self.tell();
            }
            // Said, because nothing that was chosen when Toren was installed comes before this works.
            Err(error) => {
                BOARD.with(|board| {
                    if board.work == Work::Nothing {
                        board.trouble = code(error);
                    }
                });
                if self.unread.replace(error) != Some(error) {
                    crate::target::write(&alloc::format!(
                        "packages: what is installed cannot be read ({error:?}); will try again\n"
                    ));
                }
            }
        }
    }

    /// Shows the window what is still to come.
    fn tell(&self) {
        let mut text = String::new();
        for (id, why) in self.ids.iter().chain(&self.lost) {
            toren_shelf::begin(&mut text, id);
            toren_shelf::write(&mut text, toren_shelf::WAITS, why);
        }
        let is_new = BOARD.with(|board| {
            let is_new = board.to_come != text;
            board.to_come = text;
            is_new
        });
        if is_new {
            let _ = publish_installed();
        }
    }

    fn until(&self) -> Deadline {
        let now = clock_get().unwrap_or(0);
        if !self.is_read {
            return Deadline::At(now.saturating_add(READ_AGAIN));
        }
        if self.ids.is_empty() {
            return Deadline::Never;
        }
        let pause = if self.pause == 0 { PAUSE } else { self.pause };
        Deadline::At(now.saturating_add(pause))
    }

    /// The next one comes before the pictures of all apps, which take as long as a small app. Only Proton is for later.
    fn is_before_pictures(&self) -> bool {
        self.pause == SOON && self.ids.first().is_some_and(|(id, _)| id != PROTON)
    }

    fn take(&mut self, all: Vec<(String, String)>) {
        for (id, language) in all {
            self.language = language;
            self.ids.push((id, 0));
        }
        // It is by far the largest, and the user can look for the others in the menu.
        self.ids.sort_by_key(|(id, _)| id == PROTON);
    }

    /// Orders the list of apps or the first app, as the window does.
    fn order(&mut self) {
        let Some((id, _)) = self.ids.first() else {
            return;
        };
        self.asked = BOARD.with(|board| {
            if board.language.is_empty() {
                board.language.clone_from(&self.language);
            }
            self.has_list |= board.shelf.is_some();
            let yes = match self.has_list {
                true => board.order(Request::Install(id)),
                false => {
                    let language = board.language.clone();
                    board.order(Request::Look {
                        now: false,
                        language: &language,
                    })
                }
            };
            board.gives_way |= yes && self.has_list;
            yes
        });
    }

    /// What became of `work`, and of `id`, whoever asked for it. `true`: nobody waits for it, and it is tried again.
    fn heard(&mut self, work: Work, id: &str, result: Result<()>) -> bool {
        let asked = core::mem::take(&mut self.asked);
        let (gives_way, gave_way) =
            BOARD.with(|board| (board.gives_way, core::mem::take(&mut board.gave_way)));
        // The time comes with the network, if the computer has no clock.
        let is_offline = matches!(result, Err(Error::Server(ERR_OFFLINE | why::TIME)));
        let trouble = result.err().map_or(0, code);
        if work == Work::Looks && !gave_way {
            // Without a network it costs nothing to ask again soon. Else the app can do without the list, which is tried again
            // after it.
            if result != Err(Error::Stopped) {
                self.ids.iter_mut().for_each(|(_, why)| *why = trouble);
            }
            self.has_list = !is_offline;
            self.pause = if is_offline { PAUSE } else { SOON };
            return asked && matches!(result, Err(Error::Server(_)));
        }
        if work != Work::Installs || gave_way && result.is_err() {
            return false;
        }
        self.lost.retain(|(lost, _)| lost != id);
        // If there is one, `order` sees it.
        self.has_list = false;
        // Not if the user has asked for the same one since.
        let asked = asked && gives_way;
        let Some(at) = self.ids.iter().position(|(wanted, _)| wanted == id) else {
            return false;
        };
        if let Some((_, why)) = self.ids.get_mut(at) {
            *why = trouble;
        }
        match result {
            // It is there, the user stopped it, or it will never come.
            Ok(()) | Err(Error::Stopped | Error::Unknown | Error::Incomplete) => {
                let it = self.ids.remove(at);
                if matches!(result, Err(Error::Unknown | Error::Incomplete)) {
                    self.lost.push(it);
                }
                self.pause = SOON;
                if let Ok(keys) = Keys::parse(KEY)
                    && let Ok(mut packages) = packages_at(&keys, "", 0)
                {
                    // Else it is asked for again after the next start, and is there.
                    let _ = packages.not_wanted(id);
                }
                false
            }
            Err(_) if is_offline => {
                self.pause = PAUSE;
                asked
            }
            Err(_) => {
                self.pause = self.pause.max(PAUSE).saturating_mul(2).min(PAUSE_MAX);
                // The next one may be smaller, or on a server that answers.
                self.ids.rotate_left(1);
                asked && matches!(result, Err(Error::Server(_)))
            }
        }
    }
}

type Service<'a> = Packages<'a, Flathub, Folder<files::Service>>;

/// With the folder, which nobody else gets as long as this is there.
fn packages<'a>(keys: &'a Keys, language: &'a str) -> Result<Service<'a>> {
    packages_at(keys, language, now()?)
}

/// The same for what asks no server, which does not need the time.
fn packages_at<'a>(keys: &'a Keys, language: &'a str, now: u64) -> Result<Service<'a>> {
    let handle = |raw: &AtomicU32| Handle::from_raw(raw.load(Ordering::Acquire)).map(Endpoint);
    Ok(Packages {
        server: Flathub::new(handle(&NET).ok())?,
        disk: files::open(handle(&FILES).map_err(|_| Error::Disk(0))?, &[b"/apps"])?,
        keys,
        now,
        spare: SPARE,
        language,
    })
}

fn do_it(work: Work, now: bool, id: &str) -> Result<()> {
    let keys = Keys::parse(KEY)?;
    let language = BOARD.with(|board| board.language.clone());
    let mut packages = packages(&keys, &language)?;
    match work {
        Work::FetchesIcons => show_icons(&mut packages),
        Work::Looks => {
            // An app that was removed or updated while it ran can have ended.
            packages.clean()?;
            // The terminal can have installed something.
            show_installed(&mut packages)?;
            if look(&mut packages, now)? {
                // A new list can have newer versions.
                show_installed(&mut packages)?;
            }
            Ok(())
        }
        Work::Removes => {
            let removed = packages.remove(id);
            show_installed(&mut packages)?;
            removed
        }
        _ => {
            let installed = match id {
                "" => update(&mut packages),
                _ => install(&mut packages, id),
            };
            if installed.is_err() {
                // What came is kept for the next attempt, unless the user stopped it: hundreds of megabytes, perhaps. If this
                // fails, the next command does it.
                let is_unwanted = BOARD.with(|board| {
                    let is_unwanted = installed == Err(Error::Stopped) && !board.is_new;
                    if is_unwanted {
                        board.work = Work::CleansUp;
                    }
                    is_unwanted
                });
                let _ = match is_unwanted {
                    true => packages.forget(),
                    false => packages.clean(),
                };
            }
            show_installed(&mut packages)?;
            installed
        }
    }
}

fn install(packages: &mut Service<'_>, id: &str) -> Result<()> {
    let installed = packages.install(id, &mut |progress| BOARD.with(|b| b.show(progress)));
    installed.map(drop)
}

/// Fetches the newest version of every app that is old.
fn update(packages: &mut Service<'_>) -> Result<()> {
    for id in packages.outdated()? {
        BOARD.with(|board| {
            board.id.clone_from(&id);
            board.work = Work::Installs;
        });
        install(packages, &id)?;
        show_installed(packages)?;
    }
    Ok(())
}

impl Board {
    /// The second thread has done `work`.
    fn ends(&mut self, work: Work, result: Result<()>) {
        match work {
            // Else they were stopped for something else, and go on after it. Nobody waits for them, so why they did not come
            // is not said.
            Work::FetchesIcons => self.wants_icons &= result == Err(Error::Stopped),
            Work::Looks => self.wants_icons = true,
            _ => {}
        }
        if self.is_new {
            return;
        }
        self.gives_way = false;
        if work != Work::FetchesIcons {
            self.trouble = match result {
                Ok(()) | Err(Error::Stopped) => 0,
                Err(error) => code(error),
            };
        }
        (self.work, self.is_new) = match self.wants_icons {
            true => (Work::FetchesIcons, true),
            false => (Work::Nothing, false),
        };
        (self.done, self.of) = (0, 0);
    }

    fn show(&mut self, progress: Progress<'_>) {
        if self.is_new {
            // It is being stopped for something else, which the board tells of already.
            return;
        }
        match progress {
            Progress::Begins { name, bytes } => {
                // What the app has apart from it is named after it.
                let of_app = name.strip_prefix("runtime/");
                let of_app = of_app.and_then(|name| name.strip_prefix(&*self.id));
                let is_part = of_app.is_some_and(|rest| rest.starts_with(['.', '/']));
                self.work = match is_part || name.starts_with("app/") {
                    true => Work::FetchesApp,
                    false => Work::FetchesRuntime,
                };
                (self.done, self.of) = (0, bytes);
            }
            Progress::Done(bytes) => {
                self.done = bytes;
                if bytes >= self.of {
                    // What is left is to put it in its place.
                    self.work = Work::Installs;
                }
            }
            // The window has both from the list.
            Progress::Publisher { .. } | Progress::EndOfLife { .. } => {}
        }
    }
}

/// The list as it was last time, at once, and a newer one if that is old or `now`: then `true`.
fn look(packages: &mut Service<'_>, now: bool) -> Result<bool> {
    let has_one = BOARD.with(|board| board.shelf.is_some());
    let kept = packages.kept_shelf()?;
    // Not one from the future either: then the clock was wrong.
    let age = |made: u64| packages.now.checked_sub(made);
    let is_fresh = kept
        .as_ref()
        .and_then(|(made, _)| age(*made))
        .is_some_and(|age| age < FRESH);
    if let Some((_, shelf)) = &kept
        && !has_one
    {
        show_shelf(shelf)?;
    }
    if is_fresh && !now {
        return Ok(false);
    }
    drop(kept);
    let shelf = packages.shelf()?;
    show_shelf(&shelf)?;
    Ok(true)
}

/// The pictures as they were last time, and then those that are new.
fn show_icons(packages: &mut Service<'_>) -> Result<()> {
    let has_some = BOARD.with(|board| board.icons.is_some());
    if has_some && packages.has_all_icons()? {
        return Ok(());
    }
    if !has_some && let Some(kept) = packages.kept_icons()? {
        put_icons(&kept)?;
    }
    let new = packages.icons(&mut |done, of| {
        BOARD.with(|board| {
            if board.work == Work::FetchesIcons {
                (board.done, board.of) = (done, of);
            }
        });
    })?;
    new.map_or(Ok(()), |new| put_icons(&new))
}

fn put_icons(icons: &[u8]) -> Result<()> {
    let icons = publish(icons)?;
    let _old = BOARD.with(|board| {
        board.pictures = board.pictures.wrapping_add(1).max(1);
        board.icons.replace(icons)
    });
    Ok(())
}

fn show_shelf(shelf: &str) -> Result<()> {
    let text = publish(shelf.as_bytes())?;
    // The old one closes after the board is free again.
    let _old = BOARD.with(|board| {
        board.shelves = board.shelves.wrapping_add(1).max(1);
        board.shelf.replace(text)
    });
    Ok(())
}

fn show_installed(packages: &mut Service<'_>) -> Result<()> {
    let there = packages.installed_shelf()?;
    BOARD.with(|board| board.there = there);
    publish_installed()
}

/// What is installed, and then what will be.
fn publish_installed() -> Result<()> {
    let (there, to_come) = BOARD.with(|board| (board.there.clone(), board.to_come.clone()));
    let mut all = there.clone();
    for app in toren_shelf::apps(&to_come) {
        // It has just come.
        if toren_shelf::apps(&there).all(|one| one.id != app.id) {
            toren_shelf::begin(&mut all, app.id);
            all.push_str(app.lines());
        }
    }
    let text = publish(all.as_bytes())?;
    let _old = BOARD.with(|board| {
        board.changes = board.changes.wrapping_add(1).max(1);
        board.installed.replace(text)
    });
    Ok(())
}

/// Puts a text or the pictures where the window can read it.
fn publish(text: &[u8]) -> Result<Text> {
    let len = text.len() as u64;
    let object = mem_create(len.div_ceil(PAGE).max(1)).map_err(|_| Error::NoMemory)?;
    let at = window(TEXT_AT);
    // SAFETY: only the second thread comes here, nothing else uses this place, and the heap ends far below it. Nobody else has
    // the object yet, and it is as long as the text.
    unsafe {
        let pages = mem_map_object(object.handle(), at, true).map_err(|_| Error::NoMemory)?;
        core::ptr::copy_nonoverlapping(text.as_ptr(), at as *mut u8, text.len());
        mem_unmap(at, pages * PAGE).map_err(|_| Error::NoMemory)?;
    }
    Ok((object, len))
}
