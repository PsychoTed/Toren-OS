// SPDX-License-Identifier: MIT OR Apache-2.0
//! The service: take a pick or a Permissions page from the compositor,
//! show it, grant what the user chose, report it, keep what the user made
//! permanent, and clean up after apps that exited (ADR-0037 sections 2, 4
//! and 5).
//!
//! Two threads. The UI thread asks for work with `NEXT` and shows one
//! window at a time. The exit thread holds `WAIT_GONE` open and takes an
//! exited app's grants away the moment the compositor reports it, so that
//! never waits behind an open dialog or page.

use crate::appdata::{APP_DATA, HOME, app_data_path, never_granted, opened_file};
use crate::ask::Ask;
use crate::dialog::{self, Dialog, Entry, Folders, Offer, Outcome};
use crate::home::AskHome;
use crate::list::{AppList, Item};
use crate::page::{self, GRANT_FILES_RW, GRANT_HOME, Grants, Page};
use crate::state::{Session, Shared};
use crate::store::{Kept, Store};
use alloc::string::String;
use alloc::vec::Vec;
use core::cell::RefCell;
use libtoren::{Deadline, Endpoint, Error, Handle, Message, Notification, OwnedHandle, clock_get};
use toren_app::Host;
use toren_fs::{Access, FileError, Granted, Grantor, Kind};
use toren_gui_proto::installed::{is_windows_program, rights};
use toren_gui_proto::powerbox::{
    AppInfo, Event, Failure, Job, MAX_ENCODED, Request, decode_answer, decode_app, decode_rights,
};
use toren_gui_proto::{ObjectKind, PickEnd, PickKind};

/// The app ID the powerbox uses for its own short-lived grants (creating a
/// new file for a save, reading a folder's number for "Add folder"). The
/// compositor's instances start at 1.
const SELF: u64 = 0;
/// Where the kept grants live: the powerbox's private directory
/// (tfs-server `access::POWERBOX_ROOT`, ADR-0038's `/config`).
const CONFIG: &[u8] = b"/config";
const PRIVATE: &[u8] = b"/config/powerbox";
const STORE: &[u8] = b"/config/powerbox/grants";
const STORE_NEW: &[u8] = b"/config/powerbox/grants.new";
/// Most files one `RecentFiles` answer brings (the compositor's limit).
const MAX_RECENT: usize = 8;
/// How long a `CHOSEN` waits for room in the compositor's queue (the app
/// reads its events), in 50 ms steps.
const BUSY_TRIES: u32 = 40;

/// The grants of running apps, shared with the exit thread.
static SESSIONS: Shared = Shared::new();

/// The folders the dialog browses: path listing on the unbadged sender.
#[derive(Clone, Copy)]
struct Volume<'a>(&'a Grantor);

impl Folders for Volume<'_> {
    fn list(&self, path: &[u8]) -> Result<Vec<Entry>, ()> {
        let mut entries = Vec::new();
        let mut start = 0;
        loop {
            let (total, given) = self
                .0
                .list(path, start, |e| {
                    // A link cannot be opened, so there is nothing to choose.
                    if e.kind != Kind::Link {
                        entries.push(Entry {
                            name: e.name.to_vec(),
                            folder: e.kind == Kind::Folder,
                        })
                    }
                })
                .map_err(drop)?;
            start += given;
            if given == 0 || start >= total || entries.len() >= dialog::MAX_ENTRIES {
                return Ok(entries);
            }
        }
    }
}

/// The UI thread's state: the file service and the kept grants.
struct Ctx<'a> {
    files: &'a Grantor,
    link: Endpoint,
    store: Store,
    /// The grant on the last program from a file ([`start_file`]).
    program: Option<u64>,
}

impl Ctx<'_> {
    /// Ask the compositor, and `read` its answer.
    fn ask<R>(&self, request: Request<'_>, read: impl Fn(&[u8]) -> Option<R>) -> Option<R> {
        let mut storage = [0u8; MAX_ENCODED];
        let mut message = Message::new(&mut storage).ok()?;
        let len = request.encode(message.buffer_mut()).ok()?;
        message.set_len(len).ok()?;
        self.link.call(&mut message, Deadline::Never).ok()?;
        read(message.bytes())
    }

    fn load(files: &Grantor) -> Store {
        match files.read_file(STORE) {
            Ok(bytes) => Store::decode(&bytes).unwrap_or_else(|| {
                let _ = libtoren::debug_write("powerbox: kept grants unreadable, starting empty\n");
                Store::default()
            }),
            Err(_) => Store::default(),
        }
    }

    fn save(&self) {
        let saved = self
            .files
            .make_folder(CONFIG)
            .and_then(|()| self.files.make_folder(PRIVATE))
            .and_then(|()| {
                self.files
                    .write_file(STORE, STORE_NEW, &self.store.encode())
            });
        if saved.is_err() {
            let _ = libtoren::debug_write("powerbox: FAIL cannot save kept grants\n");
        } else {
            #[cfg(feature = "test-trace")]
            let _ = libtoren::debug_write("powerbox: kept grants saved\n");
        }
    }

    fn revoke(&self, badges: Vec<u64>) {
        for badge in badges {
            let _ = self.files.revoke(badge);
        }
    }

    /// Record a grant to a running app; one whose app exited meanwhile is
    /// taken back at once.
    fn record(&self, job: &Job<'_>, sent: &Sent, folder: bool, write: bool) {
        let row = Session {
            instance: job.app,
            app: String::from(job.info.id),
            badge: sent.id,
            object: sent.object,
            folder,
            write,
            name: sent.name.clone(),
        };
        if !SESSIONS.add(row) {
            let _ = self.files.revoke(sent.id);
        }
    }
}

impl Grants for Ctx<'_> {
    fn switches(&self, app: &str) -> (bool, bool) {
        self.store
            .app(app)
            .map_or((false, false), |a| (a.files_off, a.write_off))
    }

    fn set_switches(&mut self, app: &str, files_off: bool, write_off: bool) {
        self.store.set_switches(app, files_off, write_off);
        self.save();
        // Off means off now, not after the app's next start.
        if files_off {
            self.revoke(SESSIONS.take(app, |_| true));
        } else if write_off {
            self.revoke(SESSIONS.take(app, |s| s.write));
        }
    }

    fn rows(&self, app: &str) -> Vec<page::Row> {
        page::merge(&SESSIONS.of(app), &self.store.recent(app))
    }

    fn remove(&mut self, app: &str, row: &page::Row) {
        let badges = SESSIONS.take(app, |s| {
            Some(s.badge) == row.session || (row.kept && s.object == row.object)
        });
        self.revoke(badges);
        if row.kept && self.store.forget(app, row.object) {
            self.save();
        }
    }

    fn remove_all(&mut self, app: &str) {
        self.revoke(SESSIONS.take(app, |_| true));
        self.store.forget_all(app);
        self.save();
    }

    fn add_folder(&mut self, app: &str, path: &[u8], write: bool) -> Result<(), ()> {
        let access = if write {
            Access::ReadWrite
        } else {
            Access::Read
        };
        // A grant to nobody, only to learn the folder's number.
        let granted = self.files.grant(path, access, SELF).map_err(drop)?;
        let _ = self.files.revoke(granted.id);
        self.store.keep(
            app,
            Kept {
                object: granted.object,
                parent: granted.parent,
                folder: true,
                write,
                name: granted.name().to_vec(),
                used: 0,
            },
        );
        self.save();
        Ok(())
    }

    fn apps(&self) -> Vec<Item> {
        let app = |index| {
            self.ask(Request::App { index }, |bytes| {
                decode_app(bytes).ok()?.map(|(info, rights)| Item {
                    id: String::from(info.id),
                    label: String::from(info.label),
                    grants: info.grants,
                    rights,
                })
            })
        };
        (0..).map_while(app).collect()
    }

    fn rights(&self, app: &str) -> Option<[u8; 2]> {
        self.ask(Request::Rights { id: app }, |bytes| {
            decode_rights(bytes).ok()?
        })
    }

    fn set_rights(&mut self, app: &str, has: u8) -> Result<(), ()> {
        let request = Request::SetRights { id: app, has };
        match send(&self.link, &request, None) {
            Ok(Ok(())) => Ok(()),
            _ => Err(()),
        }
    }
}

/// Serve picks and pages until the compositor goes away. Returns the exit
/// code.
pub fn run(host: &Host, link: Endpoint, files: Grantor) -> u32 {
    let mut ctx = Ctx {
        files: &files,
        link,
        store: Ctx::load(&files),
        program: None,
    };
    if start_exit_thread(link, &files).is_err() {
        let _ = libtoren::debug_write("powerbox: FAIL no exit thread\n");
        return 1;
    }
    let _ = libtoren::debug_write("powerbox: serving picks\n");
    let Ok(pause) = Notification::create() else {
        return 1;
    };
    let pause = Notification(pause.handle());
    let code = loop {
        let mut storage = [0u8; MAX_ENCODED];
        let Ok(mut message) = Message::new(&mut storage) else {
            break 1;
        };
        let Ok(len) = Request::Next.encode(message.buffer_mut()) else {
            break 1;
        };
        if message.set_len(len).is_err() {
            break 1;
        }
        match link.call(&mut message, Deadline::Never) {
            Ok(()) => {}
            Err(Error::PeerDead | Error::InvalidHandle | Error::CapRevoked) => break 0,
            Err(_) => break 1,
        }
        let mut caps = message.caps().map(OwnedHandle::from_received);
        let cap = caps.next();
        let extra = caps.next();
        drop(caps);
        if extra.is_some() {
            continue;
        }
        let Ok(event) = Event::decode(message.bytes()) else {
            continue;
        };
        if event.takes_capability() != cap.is_some() {
            continue;
        }
        match event {
            Event::Job(job) => {
                let reason = pick(host, &link, &mut ctx, &job, cap, pause);
                if send(
                    &link,
                    &Request::End {
                        serial: job.serial,
                        reason,
                    },
                    None,
                )
                .is_err()
                {
                    break 0;
                }
            }
            Event::Page(info) => {
                if let Some(window) = cap {
                    show_page(host, &mut ctx, &info, window);
                }
            }
            Event::List => {
                if let Some(window) = cap {
                    let folders = Volume(&files);
                    let own = RefCell::new(&mut ctx);
                    let _ = host.window(window, None, AppList::new(&own, folders));
                }
            }
            Event::AskHome(info) => {
                if let Some(window) = cap {
                    ask_home(host, &mut ctx, &info, window);
                }
            }
            // Only the exit thread asks for these.
            Event::AppGone(_) => {}
        }
    };
    ctx.revoke(ctx.program.into_iter().collect());
    for instance in SESSIONS.instances() {
        let _ = files.revoke_app(instance);
    }
    code
}

/// One pick: refused if the user switched it off, answered from the kept
/// grants for `RecentFiles`, else shown in the dialog.
fn pick(
    host: &Host,
    link: &Endpoint,
    ctx: &mut Ctx<'_>,
    job: &Job<'_>,
    window: Option<OwnedHandle>,
    pause: Notification,
) -> PickEnd {
    let mut request = job.request;
    // The app's own data is not a user file: no switch and no dialog.
    if request.kind == PickKind::AppData {
        return app_data(link, ctx, job, pause);
    }
    let (files_off, write_off) = ctx.switches(job.info.id);
    if request.kind == PickKind::Home {
        return if files_off || job.info.grants & GRANT_HOME == 0 {
            PickEnd::NotAllowed
        } else {
            home(link, ctx, job, write_off, pause)
        };
    }
    // One switch for both: it says what the app may see at all.
    if request.kind == PickKind::System {
        return if files_off || job.info.grants & GRANT_HOME == 0 {
            PickEnd::NotAllowed
        } else {
            system(link, ctx, job, pause)
        };
    }
    // One that is installed always asks to change what it opens, since the
    // bus does not tell which it needs, and can do without.
    let can_do_without = job.info.is_installed() && request.kind == PickKind::OpenFile;
    request.write &= !(can_do_without && write_off);
    let wants_write = request.write && request.kind != PickKind::SaveFile;
    if files_off || (wants_write && write_off) {
        return PickEnd::NotAllowed;
    }
    if request.kind == PickKind::RecentFiles {
        recent(link, ctx, job, write_off, pause);
        return PickEnd::Done;
    }
    if request.kind == PickKind::OpenInApp {
        return open_in_app(link, ctx, job, write_off, pause);
    }
    let Some(window) = window else {
        return PickEnd::Unavailable;
    };
    if request.kind == PickKind::StartFile {
        return start_file(host, link, ctx, job, window, pause);
    }
    let start = match job.info.is_installed() {
        true => {
            // It is among the places in Files before it is there. If it cannot be made, the folder above is shown.
            let _ = ctx.files.make_folder(crate::START_INSTALLED);
            crate::START_INSTALLED
        }
        false => crate::START,
    };
    let dialog = Dialog::new(
        Volume(ctx.files),
        request,
        job.texts.name,
        job.texts.label,
        job.texts.filter,
        start,
        job.info.label,
        match job.info.is_installed() {
            false => Offer::Keep,
            true if can_do_without && request.write => Offer::ReadOnly,
            // It cannot ask for what the user let it keep.
            true => Offer::Nothing,
        },
    );
    let (outcome, write, keep) = match host.window(window, None, dialog) {
        Ok(dialog) => (dialog.outcome().cloned(), dialog.write(), dialog.keep()),
        Err(_) => (None, false, false),
    };
    // A save always writes; an open or a folder as the app asked and the user
    // allowed (the compositor checked `files-rw` for that, the powerbox the
    // switch).
    let write = write || request.kind == PickKind::SaveFile;
    match outcome {
        // The window went away first: the compositor ended the pick.
        None | Some(Outcome::Cancelled) => PickEnd::Cancelled,
        Some(outcome) => match deliver(link, ctx, job, &outcome, write, keep, pause) {
            Ok(()) => PickEnd::Done,
            Err(why) => {
                let _ = libtoren::debug_write("powerbox: grant failed: ");
                let _ = libtoren::debug_write(why);
                let _ = libtoren::debug_write("\n");
                PickEnd::Unavailable
            }
        },
    }
}

/// `AppData` (GUI-115, ADR-0038 section 5): the app's private folder
/// `APP_DATA/<id>/data`, made on first use, granted read-write to this
/// app instance only. Not kept and not on the Permissions page: it is the
/// app's own, and the grant ends when the app does.
fn app_data(link: &Endpoint, ctx: &mut Ctx<'_>, job: &Job<'_>, pause: Notification) -> PickEnd {
    let Some(path) = app_data_path(job.info.id) else {
        return PickEnd::NotAllowed;
    };
    let files = ctx.files;
    // The home (normally there already), `/user/apps`, `/user/apps/<id>`,
    // then `/user/apps/<id>/data`.
    let app = &path[..path.len() - b"/data".len()];
    let made = [HOME, APP_DATA, app, &path]
        .into_iter()
        .try_for_each(|folder| files.make_folder(folder));
    let offered = made.map_err(Some).and_then(|()| {
        offer(
            link,
            files,
            job.serial,
            ObjectKind::Folder,
            Some("data"),
            pause,
            || files.grant(&path, Access::ReadWrite, job.app),
        )
    });
    match offered {
        Ok(_) => PickEnd::Done,
        Err(Some(FileError::Locked)) => PickEnd::Unavailable,
        Err(why) => {
            let _ = libtoren::debug_write("powerbox: app data failed: ");
            let _ = libtoren::debug_write(why.map_or("compositor", FileError::text));
            let _ = libtoren::debug_write("\n");
            PickEnd::Unavailable
        }
    }
}

/// The file at `path`. Nothing else than a file.
fn grant_file(
    files: &Grantor,
    path: &[u8],
    access: Access,
    app: u64,
) -> Result<Granted, FileError> {
    let granted = files.grant(path, access, app)?;
    if granted.kind != Kind::File {
        let _ = files.revoke(granted.id);
        return Err(FileError::Denied);
    }
    Ok(granted)
}

/// A file that the user opened in Files (ADR-0045 section 7): the app for its
/// type gets that one file, one of Toren's read only. The path came from Files, which may do
/// no more this way than it can with its own grants (`Home`, `System`).
fn open_in_app(
    link: &Endpoint,
    ctx: &mut Ctx<'_>,
    job: &Job<'_>,
    write_off: bool,
    pause: Notification,
) -> PickEnd {
    let (asker_off, asker_write_off) = ctx.switches(job.texts.label);
    // A Windows program saves to it, as to one that the user opens in its own dialog. What the user has chosen it for says so.
    let write = job.info.is_installed() && !write_off && !asker_write_off;
    let access = match write {
        true => Access::ReadWrite,
        false => Access::Read,
    };
    let Some(path) = opened_file(job.texts.name).filter(|_| !asker_off) else {
        return PickEnd::NotAllowed;
    };
    let files = ctx.files;
    let offered = offer(
        link,
        files,
        job.serial,
        ObjectKind::File,
        None,
        pause,
        || grant_file(files, &path, access, job.app),
    );
    match offered {
        Ok(given) => {
            ctx.record(job, &given, false, write);
            PickEnd::Done
        }
        Err(why) => {
            let _ = libtoren::debug_write("powerbox: open from Files failed: ");
            let _ = libtoren::debug_write(why.map_or("compositor", FileError::text));
            let _ = libtoren::debug_write("\n");
            PickEnd::Unavailable
        }
    }
}

/// A program that the user wants to start from Files (ADR-0045 section 8):
/// after a yes the desktop's worker gets that one file, read only, to make a
/// copy of. It has done so when the next one starts, which takes the grant back.
fn start_file(
    host: &Host,
    link: &Endpoint,
    ctx: &mut Ctx<'_>,
    job: &Job<'_>,
    window: OwnedHandle,
    pause: Notification,
) -> PickEnd {
    let Some(path) = opened_file(job.texts.name) else {
        return PickEnd::NotAllowed;
    };
    let name = path.rsplit(|&b| b == b'/').next().unwrap_or_default();
    // The desktop's worker goes by the same name.
    let for_windows = core::str::from_utf8(name).is_ok_and(is_windows_program);
    let ask = Ask::new(dialog::display(name), for_windows);
    match host.window(window, None, ask) {
        Ok(ask) if ask.yes() => {}
        _ => return PickEnd::Cancelled,
    }
    let last = ctx.program.take();
    ctx.revoke(last.into_iter().collect());
    let files = ctx.files;
    let kind = ObjectKind::File;
    let offered = offer(link, files, job.serial, kind, None, pause, || {
        grant_file(files, &path, Access::Read, SELF)
    });
    match offered {
        Ok(given) => {
            ctx.program = Some(given.id);
            PickEnd::Done
        }
        Err(why) => {
            let _ = libtoren::debug_write("powerbox: start from Files failed: ");
            let _ = libtoren::debug_write(why.map_or("compositor", FileError::text));
            let _ = libtoren::debug_write("\n");
            PickEnd::Unavailable
        }
    }
}

/// `Home` (ADR-0045): the user's whole home folder for the file manager, until
/// it exits or the user turns it off. tfs-server keeps the settings and the
/// apps' private folders out of it.
fn home(
    link: &Endpoint,
    ctx: &mut Ctx<'_>,
    job: &Job<'_>,
    write_off: bool,
    pause: Notification,
) -> PickEnd {
    let access = if write_off {
        Access::Read
    } else {
        Access::ReadWrite
    };
    let place = match job.texts.name {
        "" => "home",
        place => place,
    };
    let files = ctx.files;
    let offered = files.make_folder(HOME).map_err(Some).and_then(|()| {
        offer(
            link,
            files,
            job.serial,
            ObjectKind::Folder,
            Some(place),
            pause,
            || files.grant(HOME, access, job.app),
        )
    });
    match offered {
        Ok(given) => {
            ctx.record(job, &given, true, !write_off);
            PickEnd::Done
        }
        Err(why) => {
            let _ = libtoren::debug_write("powerbox: home failed: ");
            let _ = libtoren::debug_write(why.map_or("compositor", FileError::text));
            let _ = libtoren::debug_write("\n");
            PickEnd::Unavailable
        }
    }
}

/// `System` (ADR-0045 section 10): everything from the root, only to look at,
/// for the file manager. tfs-server keeps the settings, saved passwords, the
/// powerbox's records, the apps' private folders and the trash out of it.
fn system(link: &Endpoint, ctx: &mut Ctx<'_>, job: &Job<'_>, pause: Notification) -> PickEnd {
    let files = ctx.files;
    let offered = offer(
        link,
        files,
        job.serial,
        ObjectKind::Folder,
        Some("system"),
        pause,
        || files.grant(b"/", Access::Read, job.app),
    );
    match offered {
        Ok(given) => {
            ctx.record(job, &given, true, false);
            PickEnd::Done
        }
        Err(why) => {
            let _ = libtoren::debug_write("powerbox: system failed: ");
            let _ = libtoren::debug_write(why.map_or("compositor", FileError::text));
            let _ = libtoren::debug_write("\n");
            PickEnd::Unavailable
        }
    }
}

/// `RecentFiles`: fresh grants for the app's kept files and folders, most
/// recently used first. One that is gone is forgotten.
fn recent(link: &Endpoint, ctx: &mut Ctx<'_>, job: &Job<'_>, write_off: bool, pause: Notification) {
    let mut changed = false;
    let mut sent = 0;
    for kept in ctx.store.recent(job.info.id) {
        if sent == MAX_RECENT {
            break;
        }
        // A kept read-write grant comes back read-write only while the
        // switch allows it (and, for a folder, the manifest declares it).
        let write =
            kept.write && !write_off && (!kept.folder || job.info.grants & GRANT_FILES_RW != 0);
        let access = if write {
            Access::ReadWrite
        } else {
            Access::Read
        };
        let kind = if kept.folder {
            ObjectKind::Folder
        } else {
            ObjectKind::File
        };
        let files = ctx.files;
        let offered = offer(link, files, job.serial, kind, None, pause, || {
            files.grant_object(kept.object, kept.parent, access, job.app)
        });
        match offered {
            Ok(given) => {
                ctx.record(job, &given, kept.folder, write);
                ctx.store.used(job.info.id, kept.object, &given.name);
                changed = true;
                sent += 1;
            }
            Err(Some(FileError::NotFound)) => {
                changed |= ctx.store.forget(job.info.id, kept.object);
            }
            Err(Some(_)) => {}
            // The compositor would not take it: stop, the app is not reading.
            Err(None) => break,
        }
    }
    if changed {
        ctx.save();
    }
}

/// Create a new file for a save, grant the chosen object to the app, send
/// it to the compositor, and keep it if the user ticked the box.
fn deliver(
    link: &Endpoint,
    ctx: &mut Ctx<'_>,
    job: &Job<'_>,
    outcome: &Outcome,
    write: bool,
    keep: bool,
    pause: Notification,
) -> Result<(), &'static str> {
    let (path, object) = match outcome {
        Outcome::File { path, exists } => {
            if !exists {
                create(ctx.files, path).map_err(|_| "cannot create the file")?;
            }
            (path, ObjectKind::File)
        }
        Outcome::Folder { path } => (path, ObjectKind::Folder),
        Outcome::Cancelled => return Ok(()),
    };
    // The dialog never lists the apps' private folders or the trash; refuse them here
    // too, whatever path it produced (and `/user` itself, which holds them).
    if never_granted(path) {
        return Err("app data and the trash are never granted");
    }
    let leaf = path.rsplit(|&b| b == b'/').next().unwrap_or(b"");
    let name = dialog::chosen_name(leaf);
    let files = ctx.files;
    let access = if write {
        Access::ReadWrite
    } else {
        Access::Read
    };
    let given = offer(link, files, job.serial, object, Some(&name), pause, || {
        files.grant(path, access, job.app)
    })
    .map_err(|e| match e {
        Some(_) => "denied",
        None => "not delivered",
    })?;
    let folder = object == ObjectKind::Folder;
    ctx.record(job, &given, folder, write);
    if keep {
        ctx.store.keep(
            job.info.id,
            Kept {
                object: given.object,
                parent: given.parent,
                folder,
                write,
                name: given.name,
                used: 0,
            },
        );
        ctx.save();
    }
    Ok(())
}

/// A grant handed to the compositor: its capability is gone, this is what
/// the powerbox remembers of it.
struct Sent {
    id: u64,
    object: u64,
    parent: u64,
    name: Vec<u8>,
}

/// Grant with `grant` and send the capability to the compositor as a
/// `CHOSEN` for pick `serial` (under `name`, else the object's own name).
/// The capability moves with the call whatever the answer, so when the
/// compositor's queue is full the grant is revoked and made again after a
/// short wait. `Err(Some)`: the grant failed; `Err(None)`: not delivered
/// (nothing is left behind either way).
#[allow(clippy::too_many_arguments)]
fn offer(
    link: &Endpoint,
    files: &Grantor,
    serial: u64,
    kind: ObjectKind,
    name: Option<&str>,
    pause: Notification,
    mut grant: impl FnMut() -> Result<Granted, FileError>,
) -> Result<Sent, Option<FileError>> {
    for _ in 0..BUSY_TRIES {
        let granted = grant().map_err(Some)?;
        let own = dialog::chosen_name(granted.name());
        let chosen = Request::Chosen {
            serial,
            kind,
            name: name.unwrap_or(&own),
        };
        let answer = send(link, &chosen, Some(granted.handle.handle()));
        let sent = Sent {
            id: granted.id,
            object: granted.object,
            parent: granted.parent,
            name: granted.name().to_vec(),
        };
        // Moved with the call, delivered or not.
        core::mem::forget(granted.handle);
        match answer {
            Ok(Ok(())) => return Ok(sent),
            Ok(Err(Failure::Busy)) => {
                let _ = files.revoke(sent.id);
                let now = clock_get().map_err(|_| None)?;
                let _ = pause.wait(Deadline::At(now.saturating_add(50_000_000)));
            }
            _ => {
                let _ = files.revoke(sent.id);
                return Err(None);
            }
        }
    }
    Err(None)
}

/// An empty file at `path` through a short-lived grant on its folder, so
/// an existing file is never truncated (`CREATE` refuses existing names).
fn create(files: &Grantor, path: &[u8]) -> Result<(), FileError> {
    let cut = path
        .iter()
        .rposition(|&b| b == b'/')
        .ok_or(FileError::InvalidName)?;
    let (folder, name) = (&path[..cut.max(1)], &path[cut + 1..]);
    let parent = files.grant(folder, Access::ReadWrite, SELF)?;
    let created = parent
        .handle
        .create(name, Kind::File, Access::Read)
        .map(drop);
    // Also removes the row `CREATE` made.
    let _ = files.revoke(parent.id);
    created
}

/// Show an app's Permissions page until the user closes it.
fn show_page(host: &Host, ctx: &mut Ctx<'_>, info: &AppInfo<'_>, window: OwnedHandle) {
    let folders = Volume(ctx.files);
    let own = RefCell::new(ctx);
    let page = Page::new(&own, folders, info);
    let _ = host.window(window, None, page);
}

/// Ask whether an installed app may reach the home network, which it tries to. Without an answer nothing changes.
fn ask_home(host: &Host, ctx: &mut Ctx<'_>, info: &AppInfo<'_>, window: OwnedHandle) {
    let ask = AskHome::new(String::from(info.label));
    let Ok(Some(may)) = host.window(window, None, ask).map(|ask| ask.answer()) else {
        return;
    };
    // What else it may do can have changed while the question was there.
    if let Some([_, has]) = ctx.rights(info.id) {
        let home = if may { rights::HOME } else { 0 };
        let now = has & !rights::HOME | home | rights::SAID_HOME;
        if ctx.set_rights(info.id, now).is_err() {
            let _ = libtoren::debug_write("powerbox: the answer about the home network is lost\n");
        }
    }
}

fn send(
    link: &Endpoint,
    request: &Request<'_>,
    handle: Option<Handle>,
) -> Result<Result<(), Failure>, Error> {
    let mut storage = [0u8; MAX_ENCODED];
    let mut message = Message::new(&mut storage)?;
    let len = request
        .encode(message.buffer_mut())
        .map_err(|_| Error::InvalidArgument)?;
    message.set_len(len)?;
    if let Some(handle) = handle {
        message.push_cap(handle)?;
    }
    link.call(&mut message, Deadline::Never)?;
    decode_answer(message.bytes()).map_err(|_| Error::InvalidArgument)
}

/// The exit thread's stack: 64 KiB between unmapped guard pages, clear of
/// the toolkit's heap, UI stack and settings watcher (toren-app).
const EXIT_STACK: u64 = 0x2401_0000;
const EXIT_STACK_BYTES: u64 = 64 * 1024;

fn start_exit_thread(link: Endpoint, files: &Grantor) -> Result<(), Error> {
    let arg = u64::from(link.0.raw()) | u64::from(files.0.0.raw()) << 32;
    // SAFETY: a reserved stack range with unmapped pages around it, used
    // only by this thread; the trampoline follows the native entry
    // convention.
    unsafe {
        libtoren::mem_map(libtoren::window(EXIT_STACK), EXIT_STACK_BYTES, 1)?;
        libtoren::thread_create(
            exit_thread_entry as *const () as u64,
            libtoren::window(EXIT_STACK) + EXIT_STACK_BYTES,
            arg,
        )
        .map(drop)
    }
}

libtoren::thread_entry!("powerbox_exit_entry", exit_main);

unsafe extern "C" {
    #[link_name = "powerbox_exit_entry"]
    fn exit_thread_entry();
}

/// Wait for exited apps and take their grants away (`REVOKE_APP` covers
/// everything opened or created through them too).
extern "C" fn exit_main(arg: u64) -> ! {
    if let (Ok(link), Ok(files)) = (
        Handle::from_raw(arg as u32),
        Handle::from_raw((arg >> 32) as u32),
    ) {
        let (link, files) = (Endpoint(link), Grantor(Endpoint(files)));
        let mut failures = 0u32;
        while failures < 8 {
            let mut storage = [0u8; MAX_ENCODED];
            let Ok(mut message) = Message::new(&mut storage) else {
                break;
            };
            let Ok(len) = Request::WaitGone.encode(message.buffer_mut()) else {
                break;
            };
            if message.set_len(len).is_err() {
                break;
            }
            match link.call(&mut message, Deadline::Never) {
                Ok(()) => {}
                Err(Error::PeerDead | Error::InvalidHandle | Error::CapRevoked) => break,
                Err(_) => {
                    failures += 1;
                    continue;
                }
            }
            match Event::decode(message.bytes()) {
                Ok(Event::AppGone(instance)) => {
                    failures = 0;
                    SESSIONS.app_exited(instance);
                    let _ = files.revoke_app(instance);
                    #[cfg(feature = "test-trace")]
                    let _ = libtoren::debug_write("powerbox: app exited, grants revoked\n");
                }
                _ => failures += 1,
            }
        }
    }
    libtoren::thread_exit()
}
