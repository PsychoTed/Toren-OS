// SPDX-License-Identifier: MIT OR Apache-2.0
//! Asks the worker for installed apps (`toren_gui_proto::installed`) which there are, and has it start one, from a thread
//! of its own: a start reads files and can take seconds. It also gets their icons, a few at a time so that a start does
//! not wait for all of them.

use core::cell::UnsafeCell;
use core::sync::atomic::{AtomicU32, Ordering, fence};
use libtoren::{Deadline, Endpoint, Error, Handle, Message, Notification, OwnedHandle, window};
use toren_gui_proto::installed::{
    EDGE, Ending, Engine, ICON_BYTES, ICON_HEAD, Language, MAX_ENCODED, Name, Outcome, Request,
    WINE, decode_app, decode_icon, decode_outcome, own_id,
};

use crate::connections::INSTALLED_READY;
use crate::installed::{AppId, Icon, List, MOST};
use crate::picture::Picture;

const STACK: u64 = 0x2304_1000;
const STACK_BYTES: u64 = 16 * 1024;
/// The pictures of the icons, one after the other, mapped as they come.
const PICTURES: u64 = 0x2200_0000;
const PICTURE_BYTES: u64 = size_of::<Picture>() as u64;
/// Where the worker looks at one that it was sent.
const SENT: u64 = 0x2280_0000;
const PAGE: u64 = 4096;
/// The most icons at a time.
const ICONS: usize = 4;

const _: () =
    assert!(PICTURE_BYTES.is_multiple_of(PAGE) && PICTURES + MOST as u64 * PICTURE_BYTES < SENT);

/// The picture of an icon ([`Icon::At`]).
pub fn picture(number: u8) -> &'static Picture {
    // SAFETY: only `keep` gives a number away, after it has mapped the picture and written to it for the last time.
    unsafe { &*(window(PICTURES + u64::from(number) * PICTURE_BYTES) as *const Picture) }
}

/// One start.
struct Start {
    /// Of an installed app, which opens `file` if there is one. Empty: the program in `file`, and [`WINE`]: the Windows program in
    /// it.
    id: AppId,
    file: Option<OwnedHandle>,
    /// What the user knows it by: the file's name, or the app's.
    name: Name,
    layout: &'static str,
    windows: OwnedHandle,
    /// What the user chose for a Windows program to run in, just now.
    engine: Option<Engine>,
}

/// The one request or its answer. It belongs to the desktop's thread while [`Worker::busy`] is `false`, and to the worker
/// from the signal on `wake` to the one on `INSTALLED_READY`.
struct Slot {
    /// `None`: `remove`.
    start: Option<Start>,
    /// The app to remove, and its name. `None`: make a list.
    remove: Option<(AppId, Name)>,
    /// Look which app opens files with this ending, or with `true` forget it. `None`: as for `remove`.
    opener: Option<(Ending, bool)>,
    /// The list is the one that the menu has, with more icons.
    icons: bool,
    /// Which of [`LISTS`] to make: the one that the menu does not have.
    list: usize,
    answer: Option<Answer>,
    /// With the answer to a start: which Windows program a file was, or what to start again with Proton, or empty. With [`Answer::Opener`]: which one it is.
    called: AppId,
}

#[derive(Clone, Copy)]
enum Answer {
    /// The list is made.
    Listed,
    Start(Outcome),
    Removed(Outcome, Name),
    /// `None`: there is none.
    Opener(Option<Name>),
    Forgotten,
}

struct Shared<T>(UnsafeCell<T>);

// SAFETY: only one thread uses the value at a time, see `Slot` and `LISTS`.
unsafe impl<T> Sync for Shared<T> {}

static SLOT: Shared<Slot> = Shared(UnsafeCell::new(Slot {
    start: None,
    remove: None,
    opener: None,
    icons: false,
    list: 0,
    answer: None,
    called: AppId::EMPTY,
}));

/// The menu has one, which nobody changes then and both threads read, and the worker makes the next in the other.
static LISTS: [Shared<List>; 2] = [const { Shared(UnsafeCell::new(List::EMPTY)) }; 2];

/// The desktop's notification, for the worker.
static COMPLETION: AtomicU32 = AtomicU32::new(0);

pub enum Done {
    /// For the menu, which must let go of the one it has.
    List(&'static List),
    /// An app started, or not.
    Start(Outcome, Name),
    /// An app is removed, or not.
    Removed(Outcome, Name),
    /// The app that opens a file, which [`Worker::called`] says the id of, if there is one.
    Opener(Option<Name>),
    /// Nothing to tell.
    Forgotten,
}

pub struct Worker {
    wake: OwnedHandle,
    busy: bool,
    /// Which of [`LISTS`] the menu has.
    shown: usize,
    /// A new list is wanted after what is being done.
    look: bool,
    /// So are more icons.
    icons: bool,
    /// So is this start.
    next: Option<Start>,
    /// This app is to be removed.
    remove: Option<(AppId, Name)>,
    /// This is to be looked up, or forgotten.
    opener: Option<(Ending, bool)>,
    /// The name of the app that was asked for last.
    name: Name,
    /// After [`Done::Start`]: which Windows program the file was, or what to start again with Proton, or empty. After [`Done::Opener`]: which one it is.
    pub called: AppId,
}

impl Worker {
    /// `apps`: the capability `installed-apps`.
    pub fn start(apps: Handle, completion: Notification) -> Result<Self, Error> {
        let wake = Notification::create()?;
        COMPLETION.store(completion.0.raw(), Ordering::Release);
        let arg = u64::from(apps.raw()) | (u64::from(wake.handle().raw()) << 32);
        // SAFETY: a reserved stack with unmapped pages around it, used only by this worker. The
        // trampoline follows the native entry convention.
        unsafe {
            libtoren::mem_map(libtoren::window(STACK), STACK_BYTES, 1)?;
            if let Err(error) = libtoren::thread_create(
                installed_apps_entry as *const () as u64,
                libtoren::window(STACK) + STACK_BYTES,
                arg,
            ) {
                let _ = libtoren::mem_unmap(libtoren::window(STACK), STACK_BYTES);
                return Err(error);
            }
        }
        Ok(Self {
            wake,
            busy: false,
            shown: 0,
            look: false,
            icons: false,
            next: None,
            remove: None,
            opener: None,
            name: Name::EMPTY,
            called: AppId::EMPTY,
        })
    }

    /// Look which apps there are now.
    pub fn look(&mut self) -> Result<(), Error> {
        self.look = true;
        self.go_on()
    }

    /// Remove the app `id` with what it has saved.
    pub fn remove(&mut self, id: &str, name: &str) -> Result<(), Error> {
        self.remove = Some((AppId::new(id), Name::clean(name).unwrap_or(Name::EMPTY)));
        self.go_on()
    }

    /// Which installed app opens files with this ending?
    pub fn find_opener(&mut self, ending: Ending) -> Result<(), Error> {
        self.opener = Some((ending, false));
        self.go_on()
    }

    /// None opens them from now on.
    pub fn forget_opener(&mut self, ending: Ending) -> Result<(), Error> {
        self.opener = Some((ending, true));
        self.go_on()
    }

    /// Start the app `id`. `windows`: its way to ask for windows. One that still waits for its turn is not started.
    pub fn launch(
        &mut self,
        (id, engine): (&str, Option<Engine>),
        name: &str,
        layout: &'static str,
        windows: OwnedHandle,
    ) -> Result<(), Error> {
        let name = Name::clean(name).unwrap_or(Name::EMPTY);
        self.launch_with((id, engine), None, name, layout, windows)
    }

    /// Have the Windows program `id` open `file`, also if it runs since before.
    pub fn open_with(
        &mut self,
        id: &str,
        name: Name,
        file: OwnedHandle,
        layout: &'static str,
        windows: OwnedHandle,
    ) -> Result<(), Error> {
        self.launch_with((id, None), Some(file), name, layout, windows)
    }

    /// As [`Self::launch`], for the program in `file`, which is not installed. `for_windows`: Wine starts it.
    pub fn launch_file(
        &mut self,
        (file, name, for_windows): (OwnedHandle, Name, bool),
        layout: &'static str,
        windows: OwnedHandle,
    ) -> Result<(), Error> {
        let id = if for_windows { WINE } else { "" };
        self.launch_with((id, None), Some(file), name, layout, windows)
    }

    fn launch_with(
        &mut self,
        (id, engine): (&str, Option<Engine>),
        file: Option<OwnedHandle>,
        name: Name,
        layout: &'static str,
        windows: OwnedHandle,
    ) -> Result<(), Error> {
        self.next = Some(Start {
            id: AppId::new(id),
            file,
            name,
            layout,
            windows,
            engine,
        });
        self.name = name;
        self.go_on()
    }

    /// Hand the worker what waits, a start first. After each [`Self::complete`], when the menu has the new list.
    pub fn go_on(&mut self) -> Result<(), Error> {
        let is_asked = self.next.is_some() || self.remove.is_some() || self.opener.is_some();
        let has_work = is_asked || self.look || self.icons;
        if self.busy || !has_work {
            return Ok(());
        }
        // SAFETY: the worker is idle, so the slot is this thread's.
        let slot = unsafe { &mut *SLOT.0.get() };
        slot.start = self.next.take();
        slot.remove = match slot.start {
            Some(_) => None,
            None => self.remove.take(),
        };
        slot.opener = match (&slot.start, &slot.remove) {
            (None, None) => self.opener.take(),
            _ => None,
        };
        if slot.start.is_none() && slot.remove.is_none() && slot.opener.is_none() {
            slot.icons = !core::mem::take(&mut self.look);
            // A new list says itself whether icons are missing.
            self.icons = false;
            slot.list = 1 - self.shown;
        }
        slot.answer = None;
        fence(Ordering::Release);
        self.busy = true;
        Notification(self.wake.handle()).signal(1)
    }

    /// After `INSTALLED_READY`.
    pub fn complete(&mut self) -> Option<Done> {
        if !self.busy {
            return None;
        }
        fence(Ordering::Acquire);
        // SAFETY: the worker has answered, so the slot is this thread's again.
        let slot = unsafe { &mut *SLOT.0.get() };
        let answer = slot.answer.take()?;
        self.busy = false;
        let done = match answer {
            Answer::Listed => {
                self.shown = slot.list;
                // SAFETY: the worker writes to it again only after it has made the other one, which the menu then has.
                let list = unsafe { &*LISTS[self.shown].0.get() };
                self.icons = list.without_icon().is_some();
                Done::List(list)
            }
            Answer::Start(outcome) => {
                self.called = slot.called;
                Done::Start(outcome, self.name)
            }
            Answer::Removed(outcome, name) => Done::Removed(outcome, name),
            Answer::Opener(name) => {
                self.called = slot.called;
                Done::Opener(name)
            }
            Answer::Forgotten => Done::Forgotten,
        };
        Some(done)
    }
}

libtoren::thread_entry!("installed_apps_entry", worker_main);

unsafe extern "C" {
    fn installed_apps_entry();
}

extern "C" fn worker_main(arg: u64) -> ! {
    if let (Ok(apps), Ok(wake), Ok(completion)) = (
        Handle::from_raw(arg as u32),
        Handle::from_raw((arg >> 32) as u32),
        Handle::from_raw(COMPLETION.load(Ordering::Acquire)),
    ) {
        while Notification(wake).wait(Deadline::Never).is_ok() {
            fence(Ordering::Acquire);
            // SAFETY: the desktop has handed the slot over with its signal.
            let slot = unsafe { &mut *SLOT.0.get() };
            let asked = (slot.start.take(), slot.remove.take(), slot.opener.take());
            slot.answer = Some(match asked {
                (Some(start), ..) => {
                    let (outcome, id) = launch(Endpoint(apps), start);
                    slot.called = id;
                    Answer::Start(outcome)
                }
                (None, Some((id, name)), _) => {
                    Answer::Removed(remove(Endpoint(apps), id.as_str()), name)
                }
                (None, None, Some((ending, true))) => {
                    opener(Endpoint(apps), Request::Forget { ending });
                    Answer::Forgotten
                }
                (None, None, Some((ending, false))) => {
                    let language = Language::new(crate::i18n::code());
                    let request = language.map(|language| Request::Opener { language, ending });
                    let found = request.and_then(|request| opener(Endpoint(apps), request));
                    let (id, name) = found.unzip();
                    slot.called = id.unwrap_or(AppId::EMPTY);
                    Answer::Opener(name)
                }
                (None, None, None) => {
                    // SAFETY: the menu has the other one, which nobody writes to.
                    let (list, shown) = unsafe {
                        let [list, shown] = [slot.list, 1 - slot.list].map(|i| LISTS[i].0.get());
                        (&mut *list, &*shown)
                    };
                    if slot.icons {
                        list.copy(shown);
                    } else {
                        make_list(Endpoint(apps), list);
                        list.take_icons(shown);
                    }
                    // The names first.
                    if slot.icons {
                        add_icons(Endpoint(apps), list);
                    }
                    Answer::Listed
                }
            });
            fence(Ordering::Release);
            if Notification(completion).signal(INSTALLED_READY).is_err() {
                break;
            }
        }
    }
    libtoren::thread_exit()
}

/// Without an answer there are no apps.
fn make_list(apps: Endpoint, list: &mut List) {
    list.clear();
    let Some(language) = Language::new(crate::i18n::code()) else {
        return;
    };
    let mut buf = [0; MAX_ENCODED];
    let mut at = 0;
    let from = |index| Request::App { language, index };
    while let Ok((len, _)) = ask(apps, from(at), [None; 2], &mut buf)
        && let Ok(Some(app)) = decode_app(&buf[..len])
        // Or it would never end.
        && app.next > at
    {
        if !list.add(app.id, &app.name, app.opens) {
            let _ = libtoren::debug_write("gui-apps: no room in the menu for all installed apps\n");
            break;
        }
        at = app.next;
    }
    list.sort();
}

fn add_icons(apps: Endpoint, list: &mut List) {
    for _ in 0..ICONS {
        let Some(app) = list.without_icon() else {
            break;
        };
        let mut buf = [0; MAX_ENCODED];
        let sent = ask(
            apps,
            Request::Icon { id: list.id(app) },
            [None; 2],
            &mut buf,
        )
        .ok();
        let sent = sent.filter(|(len, _)| decode_icon(&buf[..*len]).is_ok());
        let icon = sent.and_then(|(_, pixels)| keep(pixels?));
        list.set_icon(app, icon.map_or(Icon::Missing, Icon::At));
    }
}

/// Keep a copy of a picture. Its number, or `None` if it is none or there is no room.
fn keep(pixels: OwnedHandle) -> Option<u8> {
    /// How many there are. Only this thread uses it.
    static KEPT: AtomicU32 = AtomicU32::new(0);
    let number = u8::try_from(KEPT.load(Ordering::Relaxed)).ok()?;
    let sent = window(SENT);
    // SAFETY: nothing else uses this place, and only one picture at a time is there.
    let pages = unsafe { libtoren::mem_map_object(pixels.handle(), sent, false) }.ok()?;
    let copy = || {
        if pages.checked_mul(PAGE)? < ICON_BYTES as u64 {
            return None;
        }
        // SAFETY: mapped to read, and this long. Volatile, since the worker for the apps could still write to it.
        let word = |at: usize| unsafe { (sent as *const [u8; 4]).add(at).read_volatile() };
        let side = |at| u32::from_le_bytes(word(at)) as usize;
        if (side(0), side(1)) != (EDGE, EDGE) {
            return None;
        }
        let to = window(PICTURES + u64::from(number) * PICTURE_BYTES);
        // SAFETY: the place for this number, which nobody has yet.
        let picture = unsafe {
            libtoren::mem_map(to, PICTURE_BYTES, 1).ok()?;
            &mut *(to as *mut Picture)
        };
        for (at, pixel) in (ICON_HEAD / 4..).zip(picture) {
            *pixel = word(at);
        }
        KEPT.store(u32::from(number) + 1, Ordering::Relaxed);
        Some(number)
    };
    let copied = copy();
    // SAFETY: no reference into it is left.
    let _ = unsafe { libtoren::mem_unmap(sent, pages * PAGE) };
    copied
}

fn launch(apps: Endpoint, start: Start) -> (Outcome, AppId) {
    let mut buf = [0; MAX_ENCODED];
    let layout = start.layout;
    let id = start.id.as_str();
    let Some(language) = Language::new(crate::i18n::code()) else {
        return (Outcome::Failed, AppId::EMPTY);
    };
    let colours = crate::theme::palette().to_bytes();
    let request = match start.file {
        Some(_) if id.is_empty() => Request::StartFile {
            colours,
            language,
            layout,
        },
        Some(_) if id != WINE => Request::OpenWith {
            colours,
            language,
            layout,
            id,
        },
        Some(_) => Request::Open {
            colours,
            language,
            layout,
            name: start.name,
        },
        None => Request::Start {
            colours,
            language,
            engine: start.engine,
            layout,
            id,
        },
    };
    let caps = [Some(&start.windows), start.file.as_ref()];
    let answer = ask(apps, request, caps, &mut buf).ok();
    let outcome = answer.and_then(|(len, _)| decode_outcome(&buf[..len]).ok());
    let (outcome, id) = outcome.unwrap_or((Outcome::Failed, ""));
    (outcome, AppId::new(id))
}

/// Ask with a request that is answered with an app, or with nothing.
fn opener(apps: Endpoint, request: Request<'_>) -> Option<(AppId, Name)> {
    let mut buf = [0; MAX_ENCODED];
    let (len, _) = ask(apps, request, [None; 2], &mut buf).ok()?;
    let app = decode_app(&buf[..len]).ok()??;
    Some((AppId::new(app.id), app.name))
}

fn remove(apps: Endpoint, id: &str) -> Outcome {
    let mut buf = [0; MAX_ENCODED];
    let request = Request::Remove { id: own_id(id) };
    let answer = ask(apps, request, [None; 2], &mut buf).ok();
    let outcome = answer.and_then(|(len, _)| decode_outcome(&buf[..len]).ok());
    outcome.map_or(Outcome::Failed, |(outcome, _)| outcome)
}

/// Waits as long as it takes: the worker's own questions all have an end, and one that crashes answers at once.
fn ask(
    apps: Endpoint,
    request: Request<'_>,
    caps: [Option<&OwnedHandle>; 2],
    buf: &mut [u8; MAX_ENCODED],
) -> Result<(usize, Option<OwnedHandle>), Error> {
    let len = request.encode(buf).map_err(|_| Error::InvalidArgument)?;
    let mut message = Message::new(buf)?;
    message.set_len(len)?;
    for cap in caps.into_iter().flatten() {
        message.push_cap(cap.handle())?;
    }
    apps.call(&mut message, Deadline::Never)?;
    let mut sent = None;
    for handle in message.caps() {
        sent = Some(OwnedHandle::from_received(handle));
    }
    Ok((message.bytes().len(), sent))
}
