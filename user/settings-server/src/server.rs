// SPDX-License-Identifier: MIT OR Apache-2.0

use core::sync::atomic::{AtomicU32, Ordering};

use crate::boot::Boot;
use crate::document::{self, MAX_FILE};
use crate::trial::Trial;
use libtoren::{
    Deadline, Endpoint, Error, Handle, Message, Notification, Protection, ReplyToken, clock_get,
    debug_write, protection_set,
    startup::Startup,
    wire::{HEADER_SIZE, MAX_MESSAGE},
};
use toren_settings::{
    ASK_NS, Authority, BUFFER, Barrier, Branches, Changes, KEYS, Key, MAX_WATCH_NS, NetworkCards,
    Reply, Request, Scope, Status, Threads, Value,
};
use toren_settings::{MAX_THEMES, ThemeId, ThemeOp, ThemePage, ThemeReport, ThemeResult, Values};

#[allow(dead_code)] // Shared file protocol includes operations this client does not use.
#[path = "../../tfs-protocol.rs"]
mod files;

const DIR: &[u8] = b"/user/settings/themes";
const WATCHERS: usize = 8;
pub const FILE_DEADLINE_NS: u64 = 4_000_000_000;
/// How long a read may take when nobody waits for it ([`read_late`]).
const LATE_DEADLINE_NS: u64 = 30_000_000_000;
/// The pause before the first late read. Each one after it is twice as long.
/// The test's desktop changes a setting as soon as it has started, which reads the file too.
const LATE_PAUSE_NS: u64 = if cfg!(feature = "test-corrupt") {
    10_000_000
} else {
    1_000_000_000
};
/// With their pauses about two minutes, and more if the reads themselves are slow.
const LATE_READS: u32 = 7;

struct Path<'a> {
    parent: &'a [u8],
    dir: &'a [u8],
    file: &'a [u8],
    temp: &'a [u8],
    bad: &'a [u8],
    invalid: &'static str,
    missing: &'static str,
    unavailable: &'static str,
    late: &'static str,
}

/// What the test of a late read has saved.
const LOCKED: usize = Key::LayoutLocked as usize;

const SCOPES: [Scope; PATHS.len()] = [Scope::System, Scope::User, Scope::Desktop];

const PATHS: [Path<'static>; 3] = [
    Path {
        parent: b"/system",
        dir: b"/system/settings",
        file: b"/system/settings/settings.conf",
        temp: b"/system/settings/settings.tmp",
        bad: b"/system/settings/settings.conf.bad",
        invalid: "settings-server: invalid system settings; using defaults\n",
        missing: "settings-server: no saved system settings; using defaults\n",
        unavailable: "settings-server: system settings unavailable; using defaults\n",
        late: "settings-server: system settings read after the start\n",
    },
    Path {
        parent: b"/user",
        dir: b"/user/settings",
        file: b"/user/settings/settings.conf",
        temp: b"/user/settings/settings.tmp",
        bad: b"/user/settings/settings.conf.bad",
        invalid: "settings-server: invalid user settings; using defaults\n",
        missing: "settings-server: no saved user settings; using defaults\n",
        unavailable: "settings-server: user settings unavailable; using defaults\n",
        late: "settings-server: user settings read after the start\n",
    },
    Path {
        parent: b"/user",
        dir: b"/user/settings",
        file: b"/user/settings/desktop.conf",
        temp: b"/user/settings/desktop.tmp",
        bad: b"/user/settings/desktop.conf.bad",
        invalid: "settings-server: invalid desktop settings; using defaults\n",
        missing: "settings-server: no saved desktop settings; using defaults\n",
        unavailable: "settings-server: desktop settings unavailable; using defaults\n",
        late: "settings-server: desktop settings read after the start\n",
    },
];

#[derive(Clone, Copy, PartialEq, Eq)]
enum Inspection {
    Unavailable,
    Clean,
    RecoveredStyle,
    Corrupt,
}

struct Document {
    text: [u8; MAX_FILE],
    len: usize,
    inspection: Inspection,
}

impl Document {
    const fn new() -> Self {
        Self {
            text: [0; MAX_FILE],
            len: 0,
            inspection: Inspection::Unavailable,
        }
    }
}

struct Storage {
    files: [Document; PATHS.len()],
    staging: [u8; MAX_FILE],
    message: [u8; MAX_MESSAGE],
    endpoint: Option<Endpoint>,
    boot: Boot,
    /// The right to change the kernel's protections now (ADR-0075).
    protection: Option<Handle>,
    /// The saved settings.
    values: [Value; Key::ALL.len()],
    /// A look or a scale shown over them (ADR-0043). Never saved unless kept.
    trial: Option<Trial>,
    /// Less protection, which waits for the user behind Ctrl+Alt+Del, and until when.
    asks: Option<(Changes, u64)>,
    revision: u64,
    watchers: [Option<Watch>; WATCHERS],
}

static mut STORAGE: Storage = Storage {
    files: [const { Document::new() }; PATHS.len()],
    staging: [0; MAX_FILE],
    message: [0; MAX_MESSAGE],
    endpoint: None,
    boot: Boot(None),
    protection: None,
    values: toren_settings::defaults(),
    trial: None,
    asks: None,
    revision: 0,
    watchers: [const { None }; WATCHERS],
};

/// What [`read_late`] reads into, without the lock: the file service may be slow, and programs ask for settings meanwhile.
struct Late {
    text: [u8; MAX_FILE],
    message: [u8; MAX_MESSAGE],
}

static mut LATE: Late = Late {
    text: [0; MAX_FILE],
    message: [0; MAX_MESSAGE],
};

struct Watch {
    token: ReplyToken,
    until: u64,
}

/// The receivers' stacks, each with an unmapped guard page below it.
const STACK_BASE: u64 = 0x3000_1000;
const STACK_SIZE: u64 = 64 * 1024;
static LOCK: AtomicU32 = AtomicU32::new(0);

libtoren::thread_entry!("toren_settings_receiver_start", receiver_main);

unsafe extern "C" {
    fn toren_settings_receiver_start();
}

fn with_store<T>(f: impl FnOnce(&mut Storage) -> T) -> Result<T, Error> {
    let lock = Notification(Handle::from_raw(LOCK.load(Ordering::Acquire))?);
    lock.wait(Deadline::Never)?;
    let store = &raw mut STORAGE;
    // SAFETY: waiting consumes the lock bit. Only its owner accesses STORAGE.
    let result = f(unsafe { &mut *store });
    lock.signal(1)?;
    Ok(result)
}

pub fn run(start: Startup<'_>) -> u32 {
    let result: Result<(), Error> = (|| {
        let settings = start.capability("settings").ok_or(Error::InvalidArgument)?;
        let desktop = start
            .capability("settings-desktop")
            .ok_or(Error::InvalidArgument)?;
        let read = start
            .capability("settings-read")
            .ok_or(Error::InvalidArgument)?;
        let files = start.capability("files").ok_or(Error::InvalidArgument)?;
        let lock = Notification::create()?;
        LOCK.store(lock.handle().raw(), Ordering::Release);
        let store = &raw mut STORAGE;
        // SAFETY: No other thread exists until initialization completes.
        let store = unsafe { &mut *store };
        // Only on a disk that Toren is installed on.
        store.boot = Boot(start.capability("block-conf").map(Endpoint));
        store.protection = start.capability("protection");
        initialize(Endpoint(files), Endpoint(settings), store)?;
        Notification(lock.handle()).signal(1)?;
        // A kernel from before #670 gives no import endpoint.
        let import = start.capability("settings-import");
        let receivers = [
            (Some(desktop), Kind::Desktop),
            (Some(read), Kind::Read),
            (import, Kind::Import),
            // The first stack (16 KiB) is too small for theme work.
            (Some(settings), Kind::General),
        ];
        let unread = with_store(|store| store.has_unread())?;
        let late = (unread.then_some(files), Kind::Late);
        let receivers = receivers.into_iter().chain([late]);
        let _ = debug_write("settings-server: ready\n");
        for (index, (endpoint, kind)) in (0..).zip(receivers) {
            let Some(endpoint) = endpoint else { continue };
            let stack = libtoren::window(STACK_BASE + index * (STACK_SIZE + 0x1000));
            // SAFETY: This writable range is reserved for this receiver's
            // stack. The entry trampoline follows the native thread
            // convention.
            unsafe {
                libtoren::mem_map(stack, STACK_SIZE, 1)?;
                libtoren::thread_create(
                    toren_settings_receiver_start as *const () as u64,
                    stack + STACK_SIZE,
                    u64::from(endpoint.raw()) | (kind as u64) << 32,
                )?;
            }
        }
        // Never return: that would close `lock`, which the receivers use.
        libtoren::thread_exit()
    })();
    u32::from(result.is_err())
}

/// Which endpoint a receiver serves (the high half of its argument). `Late` serves none, and has the file service.
#[derive(Clone, Copy)]
#[repr(u64)]
enum Kind {
    General = 0,
    Desktop = 1,
    Read = 2,
    Import = 3,
    Late = 4,
}

extern "C" fn receiver_main(raw: u64) -> ! {
    const GENERAL: u64 = Kind::General as u64;
    const READ: u64 = Kind::Read as u64;
    const IMPORT: u64 = Kind::Import as u64;
    const LATE: u64 = Kind::Late as u64;
    let authority = match raw >> 32 {
        GENERAL => Authority::General,
        READ => Authority::Read,
        IMPORT => Authority::Import,
        LATE => {
            if Handle::from_raw(raw as u32)
                .and_then(|files| read_late(Endpoint(files)))
                .is_err()
            {
                libtoren::exit(1);
            }
            libtoren::thread_exit()
        }
        _ => Authority::Desktop,
    };
    if Handle::from_raw(raw as u32)
        .and_then(|endpoint| serve(Endpoint(endpoint), authority))
        .is_err()
    {
        libtoren::exit(1);
    }
    libtoren::thread_exit()
}

/// Read the settings that could not be read at the start (DOS-298), such as from a disk that was still spinning up. Until then
/// the defaults hold. Whoever watches is told, as if the user had just chosen them.
fn read_late(files: Endpoint) -> Result<(), Error> {
    let late = &raw mut LATE;
    // SAFETY: only this thread uses it, and there is one such thread.
    let late = unsafe { &mut *late };
    let nothing = Notification::create()?;
    let nothing = Notification(nothing.handle());
    let mut pause = LATE_PAUSE_NS;
    for _ in 0..LATE_READS {
        match nothing.wait(Deadline::At(clock_get()?.saturating_add(pause))) {
            Err(Error::TimedOut) => {}
            other => other.map(drop)?,
        }
        pause = pause.saturating_mul(2);
        for scope in SCOPES {
            // A change by the user reads the file as well.
            if !with_store(|store| store.is_unread(scope))? {
                continue;
            }
            let path = PATHS[scope as usize].file;
            let result = read_document(
                files,
                &mut late.message,
                path,
                &mut late.text,
                LATE_DEADLINE_NS,
            );
            let is_read = !matches!(result, Err(FileError::Code(_) | FileError::Protocol));
            if is_read {
                with_store(|store| store.take_late(scope, result, &late.text))??;
            }
        }
        if !with_store(|store| store.has_unread())? {
            return Ok(());
        }
    }
    let _ = debug_write("settings-server: saved settings could not be read; using defaults\n");
    Ok(())
}

fn initialize(
    endpoint: Endpoint,
    receive_only: Endpoint,
    store: &mut Storage,
) -> Result<(), Error> {
    let mut values = document::defaults();
    if cfg!(feature = "test-corrupt") {
        // CI builds a separate test ISO. The fixture is written through the
        // real private file endpoint and survives reboot on the test disk.
        write_document(
            endpoint,
            &mut store.message,
            &PATHS[1],
            b"broken settings\n",
            false,
        )
        .map_err(|_| Error::InvalidArgument)?;
        let _ = debug_write("settings-server: corrupt fixture saved\n");
        write_document(
            endpoint,
            &mut store.message,
            &PATHS[Scope::Desktop as usize],
            b"[settings]\nschema=1\ndesktop.layout_locked=true\n",
            false,
        )
        .map_err(|_| Error::InvalidArgument)?;
    }
    for scope in SCOPES {
        let reader = if cfg!(feature = "test-corrupt") && scope != Scope::User {
            // A receive-only handle simulates a failed startup READ without
            // touching the persisted document. A change reads the system's
            // document again (below), and `read_late` the desktop's.
            receive_only
        } else {
            endpoint
        };
        store.inspect(reader, scope, &mut values);
    }

    store.boot.start(&mut values);
    store.endpoint = Some(endpoint);
    store.values = values;
    if cfg!(feature = "test-corrupt") {
        if store.files[Scope::System as usize].inspection != Inspection::Unavailable
            || store.set(
                endpoint,
                &[Value::Language(toren_settings::Language::Swedish)],
            ) != Status::Ok
            || store.values[Key::Language as usize]
                != Value::Language(toren_settings::Language::Swedish)
        {
            return Err(Error::InvalidArgument);
        }
        let _ = debug_write("settings-server: read retry verified\n");
    }
    store.revision = clock_get()?;
    Ok(())
}

fn serve(settings: Endpoint, authority: Authority) -> Result<(), Error> {
    loop {
        // Watches wait on the general and read receivers, and trials start
        // on the general and import ones. Each receiver wakes for the
        // earliest end it knew of when it began to wait, and that includes
        // what it started itself, so nothing outlives its deadline.
        let deadline = if authority == Authority::Desktop {
            Deadline::Never
        } else {
            let now = clock_get()?;
            with_store(|store| {
                for entry in &mut store.watchers {
                    if entry.as_ref().is_some_and(|watch| watch.until <= now)
                        && let Some(watch) = entry.take()
                    {
                        respond(watch.token, Status::Expired, store.revision, None);
                    }
                }
                let previous = store.shown();
                if store.trial.is_some_and(|trial| trial.over(now)) {
                    store.trial = None;
                    store.notify_changes(previous, true)?;
                }
                Ok::<_, Error>(
                    store
                        .watchers
                        .iter()
                        .flatten()
                        .map(|watch| watch.until)
                        .chain(store.trial.map(|trial| trial.running().until))
                        .min()
                        .map_or(Deadline::Never, Deadline::At),
                )
            })??
        };
        let mut bytes = [0; BUFFER];
        let mut message = Message::new(&mut bytes)?;
        let token = match settings.recv(&mut message, deadline) {
            Ok(token) => token,
            Err(Error::TimedOut) => continue,
            Err(Error::PeerDead) => return Ok(()),
            Err(error) => return Err(error),
        };
        with_store(|store| -> Result<(), Error> {
            let revision = store.revision;
            let endpoint = store.endpoint.expect("initialized file endpoint");
            if message.caps().next().is_some() || token.capacity() < toren_settings::REPLY_BYTES {
                for handle in message.caps() {
                    let _ = handle.close();
                }
                respond(token, Status::Malformed, revision, None);
                return Ok(());
            }
            match Request::decode(message.bytes()).and_then(|request| request.authorize(authority))
            {
                Ok(Request::ThemeList(start)) => {
                    let mut buf = [0; BUFFER];
                    match file_deadline()
                        .and_then(|d| theme_page(endpoint, &mut store.message, start, d))
                    {
                        Ok(page) => {
                            let len = page.write(&mut buf)?;
                            let mut reply = Message::new(&mut buf)?;
                            reply.set_len(len)?;
                            let mut token = token;
                            let _ = token.reply(reply);
                        }
                        Err(_) => respond(token, Status::Storage, revision, None),
                    }
                }
                Ok(Request::ImportTheme(id, record)) => {
                    // Import can only use the create path. There is no apply or
                    // replace flag on this operation, and no watcher notification.
                    let result = store.theme_file(endpoint, id, ThemeAction::Import(&record));
                    reply_theme(token, result)?;
                }
                Ok(Request::ThemeFile(op, id)) => {
                    let previous = store.shown();
                    let result = store.theme_file(endpoint, id, ThemeAction::File(op));
                    store.notify_changes(previous, op == ThemeOp::Try)?;
                    reply_theme(token, result)?;
                }
                Ok(Request::TryTheme(theme)) => {
                    let previous = store.shown();
                    let mut look = previous;
                    toren_settings::reset_theme(&mut look);
                    look[Key::Theme as usize] = Value::Theme(theme);
                    store.trial = Some(Trial::look(look, clock_get()?));
                    store.notify_changes(previous, true)?;
                    respond(token, Status::Ok, store.revision, None);
                }
                Ok(Request::TryDisplay(value)) => {
                    let previous = store.shown();
                    // Going back to the saved one leaves nothing to ask about.
                    let saved = store.values[value.key() as usize] == value;
                    let now = clock_get()?;
                    store.trial = (!saved).then(|| Trial::display(value, now)).flatten();
                    store.notify_changes(previous, true)?;
                    respond(token, Status::Ok, store.revision, None);
                }
                Ok(Request::EndTrial { keep }) => {
                    let previous = store.shown();
                    let now = clock_get()?;
                    let status = match store.trial.take().filter(|trial| !trial.over(now)) {
                        None => Status::Expired,
                        Some(_) if !keep => Status::Ok,
                        Some(trial) => {
                            let (changes, count) = trial.changes();
                            store.set(endpoint, &changes[..count])
                        }
                    };
                    store.notify_changes(previous, true)?;
                    respond(token, status, store.revision, None);
                }
                Ok(Request::Trial) => {
                    let mut buf = [0; BUFFER];
                    let len = toren_settings::write_trial(
                        store.trial.map(|trial| trial.running()),
                        &mut buf,
                    )?;
                    let mut reply = Message::new(&mut buf)?;
                    reply.set_len(len)?;
                    let mut token = token;
                    let _ = token.reply(reply);
                }
                Ok(Request::Asked) => {
                    let mut buf = [0; BUFFER];
                    let changes = store.asked(clock_get()?).unwrap_or_default();
                    let len = toren_settings::write_asked(&changes, &mut buf)?;
                    let mut reply = Message::new(&mut buf)?;
                    reply.set_len(len)?;
                    let mut token = token;
                    let _ = token.reply(reply);
                }
                Ok(Request::Allow(changes)) => {
                    let previous = store.shown();
                    let status = store.allow(&changes, clock_get()?);
                    store.notify_changes(previous, false)?;
                    respond(token, status, store.revision, None);
                }
                Ok(Request::Get(key)) => respond(
                    token,
                    Status::Ok,
                    revision,
                    Some(store.shown()[key as usize]),
                ),
                Ok(Request::Snapshot) => {
                    if token.capacity() >= toren_settings::SNAPSHOT_BYTES
                        && let Ok(snapshot) = toren_settings::Appearance::resolve(&store.shown())
                    {
                        let mut bytes = snapshot.encode(revision);
                        let len = bytes.len();
                        let mut reply = Message::new(&mut bytes)?;
                        reply.set_len(len)?;
                        let mut token = token;
                        let _ = token.reply(reply);
                    } else {
                        respond(token, Status::Malformed, revision, None);
                    }
                }
                Ok(request @ (Request::Set(_) | Request::SetBatch(_) | Request::ResetTheme)) => {
                    let previous = store.shown();
                    let changes = match &request {
                        Request::Set(v) => core::slice::from_ref(v),
                        Request::SetBatch(batch) => batch.values(),
                        _ => &[],
                    };
                    let status = store.set(endpoint, changes);
                    store.notify_changes(previous, false)?;
                    let revision = store.revision;
                    respond(token, status, revision, None);
                }
                Ok(Request::Watch { after, until }) => {
                    let now = clock_get()?;
                    if until <= now || until - now > MAX_WATCH_NS {
                        respond(token, Status::Expired, revision, None);
                    } else if after != revision {
                        respond(token, Status::Ok, revision, None);
                    } else if let Some(entry) =
                        store.watchers.iter_mut().find(|watch| watch.is_none())
                    {
                        *entry = Some(Watch { token, until });
                    } else {
                        respond(token, Status::Busy, revision, None);
                    }
                }
                Err(_) => respond(token, Status::Malformed, revision, None),
            }
            Ok(())
        })??;
    }
}

enum ThemeAction<'a> {
    File(ThemeOp),
    Import(&'a [u8; toren_settings::reader::SIZE]),
}

fn reply_theme(mut token: ReplyToken, result: Result<ThemeReport, FileError>) -> Result<(), Error> {
    let report = result.unwrap_or_else(|_| ThemeReport::new(ThemeResult::Storage));
    let mut buf = [0; BUFFER];
    let len = report.write(&mut buf)?;
    let mut reply = Message::new(&mut buf)?;
    reply.set_len(len)?;
    let _ = token.reply(reply);
    Ok(())
}

fn respond(mut token: ReplyToken, status: Status, revision: u64, value: Option<Value>) {
    let mut bytes = [0; BUFFER];
    if let Ok(len) = (Reply {
        status,
        revision,
        value,
    })
    .write(&mut bytes)
    {
        let mut message = Message::new(&mut bytes).expect("fixed reply buffer");
        if len <= token.capacity() {
            message.set_len(len).expect("encoded reply fits");
        }
        // A disconnected or timed-out watcher cannot block later requests.
        let _ = token.reply(message);
    }
}

impl Storage {
    /// The settings in effect: the saved ones, and what is on trial.
    fn shown(&self) -> Values {
        match &self.trial {
            Some(trial) => trial.over_saved(&self.values),
            None => self.values,
        }
    }

    /// Wake the watchers if the settings in effect are no longer `previous`,
    /// or if a trial began or ended.
    fn notify_changes(&mut self, previous: Values, trial: bool) -> Result<(), Error> {
        if trial || self.shown() != previous {
            self.revision = clock_get()?.max(self.revision.saturating_add(1));
            for entry in &mut self.watchers {
                if let Some(watch) = entry.take() {
                    respond(watch.token, Status::Ok, self.revision, None);
                }
            }
        }
        Ok(())
    }

    fn theme_file(
        &mut self,
        endpoint: Endpoint,
        id: ThemeId,
        action: ThemeAction<'_>,
    ) -> Result<ThemeReport, FileError> {
        // Reuse the serialized export checks for existing (even corrupt)
        // files and the per-user quota before staging a new snapshot.
        let op = match action {
            ThemeAction::File(op) => op,
            ThemeAction::Import(_) => ThemeOp::Export(None),
        };
        let mut path = [0u8; 64];
        let mut name = document::Output {
            bytes: &mut path,
            len: 0,
        };
        use core::fmt::Write;
        write!(name, "/user/settings/themes/{}.conf", id.name()).map_err(|_| FileError::Corrupt)?;
        let file = &name.bytes[..name.len];
        if op == ThemeOp::Delete {
            return match file_call(
                endpoint,
                &mut self.message,
                files::REMOVE,
                &[file],
                file_deadline()?,
            ) {
                Ok([]) => Ok(ThemeReport::new(ThemeResult::Ok)),
                Err(FileError::Code(files::ERR_NOT_FOUND)) => {
                    Ok(ThemeReport::new(ThemeResult::Missing))
                }
                _ => Err(FileError::Protocol),
            };
        }
        let read = read_document(
            endpoint,
            &mut self.message,
            file,
            &mut self.staging,
            FILE_DEADLINE_NS,
        );
        let length = match read {
            Err(FileError::Corrupt) => match op {
                ThemeOp::Export(_) => return Ok(ThemeReport::new(ThemeResult::Exists)),
                ThemeOp::Replace => Some(0),
                _ => return Ok(ThemeReport::new(ThemeResult::Invalid)),
            },
            other => other?,
        };
        if matches!(op, ThemeOp::Export(_) | ThemeOp::Replace) {
            let base = match op {
                ThemeOp::Replace if length.is_none() => {
                    return Ok(ThemeReport::new(ThemeResult::Missing));
                }
                ThemeOp::Replace => None,
                ThemeOp::Export(_) if length.is_some() => {
                    return Ok(ThemeReport::new(ThemeResult::Exists));
                }
                ThemeOp::Export(base) => {
                    let deadline = file_deadline()?;
                    let mut start = 0;
                    let mut count = 0;
                    loop {
                        let page = theme_page(endpoint, &mut self.message, start, deadline)?;
                        count += page.ids.iter().flatten().count();
                        if count >= MAX_THEMES {
                            return Ok(ThemeReport::new(ThemeResult::Full));
                        }
                        if page.next == 0 {
                            break;
                        }
                        start = page.next;
                    }
                    base
                }
                _ => unreachable!(),
            };
            let len = if let ThemeAction::Import(record) = action {
                let Some(len) = crate::theme::import(id, record, &mut self.staging) else {
                    return Ok(ThemeReport::new(ThemeResult::Invalid));
                };
                len
            } else {
                if base.is_none()
                    && self.files[Scope::User as usize].inspection == Inspection::Unavailable
                {
                    return Ok(ThemeReport::new(ThemeResult::Storage));
                }
                let mut values = self.values;
                if let Some(theme) = base {
                    toren_settings::reset_theme(&mut values);
                    values[Key::Theme as usize] = Value::Theme(theme);
                }
                crate::theme::export(id, &values, &mut self.staging).ok_or(FileError::Corrupt)?
            };
            let settings = &PATHS[Scope::User as usize];
            ensure_directory(
                endpoint,
                &mut self.message,
                settings.parent,
                file_deadline()?,
            )?;
            let dest = Path {
                parent: settings.dir,
                dir: DIR,
                file,
                temp: b"/user/settings/themes/export.tmp",
                ..*settings
            };
            write_document(
                endpoint,
                &mut self.message,
                &dest,
                &self.staging[..len],
                false,
            )?;
            return Ok(ThemeReport::new(ThemeResult::Ok));
        }
        let Some(n) = length else {
            return Ok(ThemeReport::new(ThemeResult::Missing));
        };
        let (mut report, parsed) = crate::theme::check(id, &self.staging[..n]);
        if let Some(values) = parsed
            && matches!(op, ThemeOp::Apply | ThemeOp::Try)
        {
            let trial = Trial::look(values, clock_get().map_err(|_| FileError::Protocol)?);
            if op == ThemeOp::Try {
                self.trial = Some(trial);
                return Ok(report);
            }
            let (changes, count) = trial.changes();
            if self.set(endpoint, &changes[..count]) != Status::Ok {
                report.result = ThemeResult::Storage;
            }
        }
        Ok(report)
    }

    fn is_unread(&self, scope: Scope) -> bool {
        self.files[scope as usize].inspection == Inspection::Unavailable
    }

    fn has_unread(&self) -> bool {
        SCOPES.into_iter().any(|scope| self.is_unread(scope))
    }

    /// The settings that [`read_late`] has read, unless a change by the user came first and read them itself.
    fn take_late(
        &mut self,
        scope: Scope,
        result: Result<Option<usize>, FileError>,
        text: &[u8; MAX_FILE],
    ) -> Result<(), Error> {
        if !self.is_unread(scope) {
            return Ok(());
        }
        if let Ok(Some(len)) = result {
            self.files[scope as usize].text[..len].copy_from_slice(&text[..len]);
        }
        let previous = self.shown();
        let mut values = self.values;
        self.accept(scope, result, &mut values);
        // These are only in `toren/boot.conf`.
        for key in KEYS {
            values[key as usize] = self.values[key as usize];
        }
        self.values = values;
        let _ = debug_write(PATHS[scope as usize].late);
        if cfg!(feature = "test-corrupt")
            && scope == Scope::Desktop
            && previous[LOCKED] != self.values[LOCKED]
        {
            let _ = debug_write("settings-server: late read verified\n");
        }
        if scope == Key::Language.scope() && self.boot.0.is_some() {
            // As at the start.
            for key in [Key::Language, Key::Keymap] {
                self.boot.save(self.values[key as usize]);
            }
        }
        self.notify_changes(previous, false)
    }

    fn inspect(&mut self, endpoint: Endpoint, scope: Scope, values: &mut Values) {
        let index = scope as usize;
        let result = read_document(
            endpoint,
            &mut self.message,
            PATHS[index].file,
            &mut self.files[index].text,
            FILE_DEADLINE_NS,
        );
        self.accept(scope, result, values);
    }

    /// `result` of reading the document, whose text is in its place.
    fn accept(
        &mut self,
        scope: Scope,
        result: Result<Option<usize>, FileError>,
        values: &mut Values,
    ) {
        let index = scope as usize;
        let path = &PATHS[index];
        let doc = &mut self.files[index];
        doc.len = 0;
        let (inspection, loaded) = match result {
            Ok(Some(len)) => match document::load(&doc.text[..len], scope) {
                Some((loaded, recovered)) => {
                    doc.len = len;
                    (
                        if recovered {
                            Inspection::RecoveredStyle
                        } else {
                            Inspection::Clean
                        },
                        loaded,
                    )
                }
                None => (Inspection::Corrupt, document::defaults()),
            },
            Ok(None) => {
                let _ = debug_write(path.missing);
                (Inspection::Clean, document::defaults())
            }
            Err(FileError::Corrupt) => (Inspection::Corrupt, document::defaults()),
            Err(_) => (Inspection::Unavailable, document::defaults()),
        };
        doc.inspection = inspection;
        match inspection {
            Inspection::Corrupt => {
                let _ = debug_write(path.invalid);
            }
            Inspection::Unavailable => {
                let _ = debug_write(path.unavailable);
                return;
            }
            Inspection::RecoveredStyle => {
                let _ = debug_write(
                    "settings-server: invalid theme style, using base palette and style defaults\n",
                );
            }
            Inspection::Clean => {}
        }
        for key in Key::ALL.into_iter().filter(|key| key.scope() == scope) {
            values[key as usize] = loaded[key as usize];
        }
    }

    /// The protections are only in `toren/boot.conf`, and one that cannot be saved there is not changed. A new wish
    /// replaces the one that waits.
    fn set_protections(&mut self, wanted: &[Value]) -> Status {
        self.asks = None;
        let changes = match Changes::between(&self.values, wanted) {
            Ok(changes) => changes,
            Err(status) => return status,
        };
        if !changes.lower() {
            return self.save_protections(&changes);
        }
        let Ok(now) = clock_get() else {
            return Status::Storage;
        };
        self.asks = Some((changes, now.saturating_add(ASK_NS)));
        let _ = debug_write("settings-server: less protection waits for the user\n");
        Status::Asks
    }

    fn asked(&self, now: u64) -> Option<Changes> {
        self.asks
            .filter(|(_, until)| now < *until)
            .map(|(changes, _)| changes)
    }

    /// The user saw `changes` and allowed them. Another wish may have come meanwhile, and that one was not allowed.
    fn allow(&mut self, changes: &Changes, now: u64) -> Status {
        if changes.is_empty() || self.asked(now) != Some(*changes) {
            return Status::Expired;
        }
        self.asks = None;
        let _ = debug_write("settings-server: the user allowed less protection\n");
        self.save_protections(changes)
    }

    fn save_protections(&mut self, changes: &Changes) -> Status {
        for change in changes.iter() {
            if !self.boot.save(change.to) {
                return Status::Storage;
            }
            self.values[change.to.key() as usize] = change.to;
            self.apply(change.to);
        }
        Status::Ok
    }

    /// Without a restart. What does not work here applies from the next start, since it is saved, and `sys_info`
    /// says what holds now.
    fn apply(&self, value: Value) {
        let choice = match value {
            Value::Threads(Threads::One) => Protection::OneThread,
            Value::Threads(Threads::Apart) => Protection::ProgramsApart,
            Value::Threads(Threads::Guard) => Protection::Guard,
            Value::Threads(Threads::Shared) => Protection::Shared,
            Value::Barrier(Barrier::On) => Protection::Barrier(true),
            Value::Barrier(Barrier::Off) => Protection::Barrier(false),
            Value::Branches(Branches::All) => Protection::KernelFromAll,
            Value::Branches(Branches::Guard) => Protection::KernelFromGuarded,
            Value::Branches(Branches::Off) => Protection::KernelOpen,
            Value::NetworkCards(NetworkCards::Shielded) => Protection::ShieldedCards(true),
            Value::NetworkCards(NetworkCards::All) => Protection::ShieldedCards(false),
            _ => return,
        };
        let done = self
            .protection
            .is_some_and(|protection| protection_set(protection, choice).is_ok());
        if !done {
            let _ = debug_write("settings-server: a protection is saved, but does not hold now\n");
        }
    }

    fn set(&mut self, endpoint: Endpoint, changes: &[Value]) -> Status {
        let saved = self.values;
        if changes.iter().any(|v| KEYS.contains(&v.key())) {
            return self.set_protections(changes);
        }
        let key = changes.first().copied().map_or(Key::Theme, Value::key);
        if self
            .trial
            .is_some_and(|trial| trial.running().tried.covers(key))
        {
            // Choosing a look or a scale ends a trial of another.
            self.trial = None;
        }
        let scope = key.scope();
        let index = scope as usize;
        let mut values = self.values;
        if self.files[index].inspection == Inspection::Unavailable {
            self.inspect(endpoint, scope, &mut values);
            for key in KEYS {
                values[key as usize] = saved[key as usize];
            }
        }
        let mut candidate = values;
        if changes.is_empty() {
            toren_settings::reset_theme(&mut candidate);
        }
        for &v in changes {
            candidate[v.key() as usize] = v;
        }
        let validation = toren_settings::Appearance::resolve(&candidate);
        let status = match (self.files[index].inspection, validation) {
            (Inspection::Unavailable, _) => Status::Storage,
            (Inspection::Clean, _) if candidate == values => Status::Ok,
            (_, Err(error)) => error,
            _ => match self.save(endpoint, changes) {
                Ok(()) => {
                    values = candidate;
                    for &value in changes {
                        if matches!(value, Value::Language(_) | Value::Keymap(_))
                            && self.boot.0.is_some()
                            && !self.boot.save(value)
                        {
                            let _ = debug_write(
                                "settings-server: the start of the computer keeps its old language or keyboard\n",
                            );
                        }
                    }
                    Status::Ok
                }
                Err(_) => Status::Storage,
            },
        };
        self.values = values;
        status
    }

    fn save(&mut self, endpoint: Endpoint, changes: &[Value]) -> Result<(), FileError> {
        let index = changes
            .first()
            .copied()
            .map_or(Key::Theme, Value::key)
            .scope() as usize;
        let doc = &mut self.files[index];
        let len = document::rewrite(
            &doc.text[..doc.len],
            changes,
            doc.inspection == Inspection::RecoveredStyle,
            &mut self.staging,
        )
        .ok_or(FileError::Corrupt)?;
        let backup = doc.inspection == Inspection::Corrupt;
        if let Err(error) = write_document(
            endpoint,
            &mut self.message,
            &PATHS[index],
            &self.staging[..len],
            backup,
        ) {
            // A timed-out rename may have committed. Inspect before any retry.
            doc.inspection = Inspection::Unavailable;
            return Err(error);
        }
        doc.inspection = Inspection::Clean;
        doc.text[..len].copy_from_slice(&self.staging[..len]);
        doc.len = len;
        if cfg!(feature = "test-corrupt") && backup && index == Scope::User as usize {
            let length = read_document(
                endpoint,
                &mut self.message,
                PATHS[index].bad,
                &mut self.staging,
                FILE_DEADLINE_NS,
            )?;
            if length.map(|len| &self.staging[..len]) != Some(b"broken settings\n") {
                return Err(FileError::Corrupt);
            }
            let _ = debug_write("settings-server: corrupt backup verified\n");
        }
        Ok(())
    }
}

#[derive(Debug)]
enum FileError {
    Code(u32),
    Protocol,
    Corrupt,
}

// Diagnostics contain operation and error only. Never log paths or payloads.
fn log_file_error(op: u32, kind: &str, error: impl core::fmt::Debug) {
    use core::fmt::Write;
    let mut line = document::Output {
        bytes: &mut [0; 128],
        len: 0,
    };
    let operation = match op {
        files::READ => "READ",
        files::WRITE => "WRITE",
        files::LIST => "LIST",
        files::MKDIR => "MKDIR",
        files::REMOVE => "REMOVE",
        files::RENAME => "RENAME",
        _ => "UNKNOWN",
    };
    if writeln!(line, "settings-server: {operation} {kind} error {error:?}").is_ok()
        && let Ok(text) = core::str::from_utf8(&line.bytes[..line.len])
    {
        let _ = debug_write(text);
    }
}

fn file_deadline() -> Result<Deadline, FileError> {
    deadline_in(FILE_DEADLINE_NS)
}

fn deadline_in(ns: u64) -> Result<Deadline, FileError> {
    Ok(Deadline::At(
        clock_get()
            .map_err(|_| FileError::Protocol)?
            .saturating_add(ns)
            .min(u64::MAX - 1),
    ))
}

fn file_call<'a>(
    endpoint: Endpoint,
    buf: &'a mut [u8; MAX_MESSAGE],
    op: u32,
    parts: &[&[u8]],
    deadline: Deadline,
) -> Result<&'a [u8], FileError> {
    let len = parts.iter().map(|part| part.len()).sum();
    let size = files::encode(buf, op, len).map_err(|_| FileError::Protocol)?;
    let mut offset = HEADER_SIZE;
    for part in parts {
        buf[offset..offset + part.len()].copy_from_slice(part);
        offset += part.len();
    }
    let mut msg = Message::new(buf).map_err(|_| FileError::Protocol)?;
    msg.set_len(size).map_err(|_| FileError::Protocol)?;
    endpoint.call(&mut msg, deadline).map_err(|error| {
        log_file_error(op, "IPC", error);
        FileError::Protocol
    })?;
    if msg.caps().next().is_some() {
        for handle in msg.caps() {
            let _ = handle.close();
        }
        return Err(FileError::Protocol);
    }
    let len = msg.bytes().len();
    let reply = files::decode(&buf[..len]).map_err(|_| FileError::Protocol)?;
    match reply.op {
        files::FAILURE => {
            let code = reply.payload.try_into().map_err(|_| FileError::Protocol)?;
            let code = u32::from_le_bytes(code);
            if !matches!(
                (op, code),
                (files::MKDIR, files::ERR_EXISTS)
                    | (files::LIST | files::REMOVE, files::ERR_NOT_FOUND)
            ) && !(op == files::READ
                && code == files::ERR_NOT_FOUND
                && parts.first() == Some(&[0u8; 8].as_slice()))
            {
                log_file_error(op, "TFS", code);
            }
            Err(FileError::Code(code))
        }
        returned if returned == op => Ok(reply.payload),
        _ => Err(FileError::Protocol),
    }
}

// Count directory entries, not just valid names, when advancing the cursor.
// Listing and quota checks never parse saved content.
fn theme_page(
    endpoint: Endpoint,
    buf: &mut [u8; MAX_MESSAGE],
    start: u32,
    deadline: Deadline,
) -> Result<ThemePage, FileError> {
    let payload = match file_call(
        endpoint,
        buf,
        files::LIST,
        &[&start.to_le_bytes(), DIR],
        deadline,
    ) {
        Err(FileError::Code(files::ERR_NOT_FOUND)) => return Ok(ThemePage::default()),
        other => other?,
    };
    let (total, mut data) = payload.split_at_checked(4).ok_or(FileError::Protocol)?;
    let total = u32::from_le_bytes(total.try_into().unwrap());
    let mut page = ThemePage::default();
    let mut cursor = start;
    let mut slots = page.ids.iter_mut();
    while !data.is_empty() {
        let (header, rest) = data
            .split_at_checked(files::ENTRY_HEADER)
            .ok_or(FileError::Protocol)?;
        let (name, rest) = rest
            .split_at_checked(header[1] as usize)
            .ok_or(FileError::Protocol)?;
        data = rest;
        cursor = cursor.checked_add(1).ok_or(FileError::Protocol)?;
        if header[0] == files::KIND_FILE
            && let Ok(name) = core::str::from_utf8(name)
            && let Some(id) = name.strip_suffix(".conf").and_then(ThemeId::new)
        {
            *slots.next().ok_or(FileError::Protocol)? = Some(id);
            if slots.len() == 0 {
                break;
            }
        }
    }
    if cursor < total {
        if cursor == start {
            return Err(FileError::Protocol);
        }
        page.next = cursor;
    }
    Ok(page)
}

fn read_document(
    endpoint: Endpoint,
    buf: &mut [u8; MAX_MESSAGE],
    path: &[u8],
    output: &mut [u8],
    within: u64,
) -> Result<Option<usize>, FileError> {
    let deadline = deadline_in(within)?;
    let mut offset = 0usize;
    let mut length = None;
    loop {
        let payload = match file_call(
            endpoint,
            buf,
            files::READ,
            &[&(offset as u64).to_le_bytes(), path],
            deadline,
        ) {
            Err(FileError::Code(files::ERR_NOT_FOUND)) if offset == 0 => return Ok(None),
            result => result?,
        };
        let (size, bytes) = payload.split_at_checked(8).ok_or(FileError::Protocol)?;
        let size = u64::from_le_bytes(size.try_into().unwrap());
        if size > output.len() as u64 {
            return Err(FileError::Corrupt);
        }
        let size = size as usize;
        let end = offset.checked_add(bytes.len()).ok_or(FileError::Protocol)?;
        if length.is_some_and(|length| length != size)
            || end > size
            || (end < size && bytes.is_empty())
        {
            return Err(FileError::Protocol);
        }
        output[offset..end].copy_from_slice(bytes);
        if end == size {
            return Ok(Some(size));
        }
        offset = end;
        length = Some(size);
    }
}

fn ensure_directory(
    endpoint: Endpoint,
    buf: &mut [u8; MAX_MESSAGE],
    directory: &[u8],
    deadline: Deadline,
) -> Result<(), FileError> {
    match file_call(endpoint, buf, files::MKDIR, &[directory], deadline) {
        Ok([]) | Err(FileError::Code(files::ERR_EXISTS)) => Ok(()),
        Ok(_) => Err(FileError::Protocol),
        Err(e) => Err(e),
    }
}

fn write_document(
    endpoint: Endpoint,
    buf: &mut [u8; MAX_MESSAGE],
    path: &Path,
    bytes: &[u8],
    backup: bool,
) -> Result<(), FileError> {
    let deadline = file_deadline()?;
    for directory in [path.parent, path.dir] {
        ensure_directory(endpoint, buf, directory, deadline)?;
    }
    let temp_len = (path.temp.len() as u16).to_le_bytes();
    let chunk = MAX_MESSAGE - HEADER_SIZE - 10 - path.temp.len();
    for (i, data) in bytes.chunks(chunk).enumerate() {
        let offset = ((i * chunk) as u64).to_le_bytes();
        if !file_call(
            endpoint,
            buf,
            files::WRITE,
            &[&offset, &temp_len, path.temp, data],
            deadline,
        )?
        .is_empty()
        {
            return Err(FileError::Protocol);
        }
    }
    if backup {
        rename_document(endpoint, buf, path.file, path.bad, deadline)?;
    }
    rename_document(endpoint, buf, path.temp, path.file, deadline)
}

fn rename_document(
    endpoint: Endpoint,
    buf: &mut [u8; MAX_MESSAGE],
    from: &[u8],
    to: &[u8],
    deadline: Deadline,
) -> Result<(), FileError> {
    let from_len = (from.len() as u16).to_le_bytes();
    if file_call(
        endpoint,
        buf,
        files::RENAME,
        &[&from_len, from, to],
        deadline,
    )?
    .is_empty()
    {
        Ok(())
    } else {
        Err(FileError::Protocol)
    }
}
