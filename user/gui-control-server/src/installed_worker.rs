// SPDX-License-Identifier: MIT OR Apache-2.0
//! Asks the worker for installed apps (`toren_gui_proto::installed`) which there are, and has it start one, from a thread
//! of its own: a start reads files and can take seconds. It also gets their icons, a few at a time so that a start does
//! not wait for all of them.

use core::cell::UnsafeCell;
use core::sync::atomic::{AtomicU32, Ordering, fence};
use libtoren::{Deadline, Endpoint, Error, Handle, Message, Notification, OwnedHandle, window};
use toren_gui_proto::installed::{
    EDGE, Ending, Engine, ICON_BYTES, ICON_HEAD, Kind, Language, MAX_ENCODED, Name, Outcome,
    Request, Rights, WINE, decode_app, decode_group, decode_icon, decode_on_desktop,
    decode_outcome, decode_pin, decode_pinned, decode_rights, own_id, rights,
};

use crate::apps::APPS;
use crate::connections::INSTALLED_READY;
use crate::installed::{AppId, Icon, List, MOST};
use crate::own_rights::{Change, OwnRights};
use crate::picture::Picture;

const STACK: u64 = 0x2304_1000;
const STACK_BYTES: u64 = 16 * 1024;
/// The pictures of the icons, one after the other, mapped as they come.
const PICTURES: u64 = 0x2200_0000;
const PICTURE_BYTES: u64 = size_of::<Picture>() as u64;
/// Where the worker looks at one that it was sent.
const SENT: u64 = 0x2280_0000;
const PAGE: u64 = 4096;
/// Choices about what apps may do that wait for the worker.
const CHOICES: usize = 4;
/// Programs that the user has moved in the menu and that wait for the worker.
const MOVES: usize = 4;
/// Apps whose rights are known: of the Permissions page that is open and of those that wait.
const KNOWN: usize = 5;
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

/// What the user wants to know, or to change, about what an app may do.
#[derive(Clone, Copy)]
struct Choice {
    id: AppId,
    /// The new rights. `None`: look which it has.
    has: Option<u8>,
    /// Look for its Permissions page, which opens over this window.
    window: usize,
    /// Look for the question about the home network instead.
    question: bool,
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
    /// As for `remove`.
    choice: Option<Choice>,
    /// As for `remove`: tell the services about one of Toren's own apps.
    change: Option<Change>,
    /// As for `remove`: the app is in this group of the menu from now on.
    group: Option<(AppId, Kind)>,
    /// As for `remove`: this program is in the dock from now on, or not any more.
    pin: Option<(AppId, bool)>,
    /// As for `remove`: this program gets its shortcut on the desktop now, and not again.
    desktop: Option<AppId>,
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
    Rights(Rights),
    /// The services know what one of Toren's own apps may do, or not.
    Told(Change, bool),
    /// The app is in that group, or it could not be saved.
    Moved(AppId, Kind, bool),
    /// Whether the program is in the dock, or not any more, was saved.
    Pinned(AppId, bool),
    /// That the program gets its shortcut on the desktop is written down, or it is not.
    OnDesktop(AppId, bool),
}

struct Shared<T>(UnsafeCell<T>);

// SAFETY: only one thread uses the value at a time, see `Slot` and `LISTS`.
unsafe impl<T> Sync for Shared<T> {}

static SLOT: Shared<Slot> = Shared(UnsafeCell::new(Slot {
    start: None,
    remove: None,
    opener: None,
    choice: None,
    change: None,
    group: None,
    pin: None,
    desktop: None,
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
    /// What the app may do is known, for its Permissions page over this window.
    Rights(AppId, usize),
    /// The user is to be asked whether this app may reach the home network.
    Question(AppId),
    /// What the user chose for this app is not so, or it does not stay so.
    NotChanged(AppId),
    /// The app is in this group of the menu from now on, which the next list says, or it is not.
    Moved(AppId, Kind, bool),
    /// What the user has chosen about this program and the dock could not be saved.
    NotPinned(AppId),
    /// Put the shortcut of this program on the desktop.
    OnDesktop(AppId),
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
    /// These are to be in other groups of the menu, the oldest first.
    moves: [Option<(AppId, Kind)>; MOVES],
    /// These are to be in the dock, or not any more, the oldest first.
    pins: [Option<(AppId, bool)>; MOVES],
    /// The shortcut of this one is to come on the desktop.
    desktop: Option<AppId>,
    /// What the user has chosen, the oldest first.
    choices: [Option<Choice>; CHOICES],
    /// The one that the worker has.
    doing: Option<Choice>,
    /// What is known of the apps that were asked about last, the latest first.
    known: [Option<(AppId, Rights)>; KNOWN],
    /// Of Toren's own apps.
    pub own: OwnRights,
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
            moves: [None; MOVES],
            pins: [None; MOVES],
            desktop: None,
            choices: [None; CHOICES],
            doing: None,
            known: [None; KNOWN],
            own: OwnRights::new(),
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

    /// The app, or one of Toren's own, is in this group of the menu from now on. `false`: too many wait.
    pub fn move_to(&mut self, id: AppId, kind: Kind) -> Result<bool, Error> {
        let Some(place) = self.moves.iter_mut().find(|own| own.is_none()) else {
            return Ok(false);
        };
        *place = Some((id, kind));
        self.go_on()?;
        Ok(true)
    }

    /// This program is in the dock from now on, or not any more. `false`: too many wait.
    pub fn pin(&mut self, id: AppId, on: bool) -> Result<bool, Error> {
        let Some(place) = self.pins.iter_mut().find(|own| own.is_none()) else {
            return Ok(false);
        };
        *place = Some((id, on));
        self.go_on()?;
        Ok(true)
    }

    /// Write down that this program gets its shortcut on the desktop, so that it does not come back when the user has deleted it.
    /// Then [`Done::OnDesktop`] says to put it there.
    pub fn put_on_desktop(&mut self, id: AppId) -> Result<(), Error> {
        self.desktop = Some(id);
        self.go_on()
    }

    /// What the user has chosen about the dock that a list which comes now does not say yet.
    pub fn waiting_pins(&self) -> impl Iterator<Item = (AppId, bool)> + '_ {
        self.pins.iter().flatten().copied()
    }

    /// What may this app do? For its Permissions page over `window`.
    pub fn look_rights(&mut self, id: &str, window: usize) -> Result<(), Error> {
        self.choose(Choice {
            id: AppId::new(id),
            has: None,
            window,
            question: false,
        });
        self.go_on()
    }

    /// Is the user to be asked whether this app may reach the home network?
    pub fn look_home(&mut self, id: AppId) -> Result<(), Error> {
        self.choose(Choice {
            id,
            has: None,
            window: 0,
            question: true,
        });
        self.go_on()
    }

    /// From now on it may do this. `false`: nothing is known of it, or too much waits.
    pub fn set_rights(&mut self, id: &str, has: u8) -> Result<bool, Error> {
        let Some([asks, _]) = self.rights(id) else {
            return Ok(false);
        };
        let taken = self.choose(Choice {
            id: AppId::new(id),
            has: Some(has & (asks | rights::SAID)),
            window: 0,
            question: false,
        });
        self.go_on()?;
        Ok(taken)
    }

    /// What the app asks for, and what it may do of that, or will when the worker has come to it.
    pub fn rights(&self, id: &str) -> Option<[u8; 2]> {
        let mut all = self.known.iter().flatten();
        let known = all.find(|(own, _)| own.as_str() == id);
        let known = known.map(|(_, known)| [known.asks, known.has]);
        // SAFETY: the menu has this one, which nobody writes to until the worker has made the other.
        let list = unsafe { &*LISTS[self.shown].0.get() };
        let known = known.or_else(|| self.own.of(id));
        let [asks, has] = known.or_else(|| list.rights(list.find(id)?))?;
        let waits = self.choices.iter().flatten().rev().chain(&self.doing);
        let mut own = waits.filter(|choice| choice.id.as_str() == id);
        let chosen = own.find_map(|choice| choice.has);
        Some([asks, chosen.unwrap_or(has)])
    }

    /// `false`: there is no room. The same question about an app does not wait twice.
    fn choose(&mut self, choice: Choice) -> bool {
        let same = |own: &Choice| {
            own.id.as_str() == choice.id.as_str()
                && own.has.is_some() == choice.has.is_some()
                && own.question == choice.question
        };
        let mut places = self.choices.iter_mut();
        match places.find(|own| own.as_ref().is_none_or(same)) {
            Some(place) => {
                *place = Some(choice);
                true
            }
            None => false,
        }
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

    /// Hand the worker what waits, a choice about what an app may do first and then a start. After each [`Self::complete`], when the menu has the new list.
    pub fn go_on(&mut self) -> Result<(), Error> {
        if self.busy {
            return Ok(());
        }
        // What the user has chosen for Toren's own apps before.
        if self.choices[0].is_none()
            && let Some(id) = self.own.unknown()
        {
            self.choices[0] = Some(Choice {
                id: AppId::new(id),
                has: None,
                window: 0,
                question: false,
            });
        }
        let change = match self.choices[0] {
            Some(_) => None,
            None => self.own.next(),
        };
        let is_asked = self.choices[0].is_some()
            || change.is_some()
            || self.next.is_some()
            || self.remove.is_some()
            || self.opener.is_some()
            || self.moves[0].is_some()
            || self.pins[0].is_some()
            || self.desktop.is_some();
        let has_work = is_asked || self.look || self.icons;
        if !has_work {
            return Ok(());
        }
        // SAFETY: the worker is idle, so the slot is this thread's.
        let slot = unsafe { &mut *SLOT.0.get() };
        // First, so that an app that starts after it has what the user chose.
        self.doing = self.choices[0].take();
        self.choices.rotate_left(1);
        slot.choice = self.doing;
        slot.change = change;
        (slot.start, slot.remove, slot.opener) = (None, None, None);
        (slot.group, slot.pin, slot.desktop) = (None, None, None);
        if slot.choice.is_none() && slot.change.is_none() {
            slot.start = self.next.take();
            if slot.start.is_none() {
                slot.remove = self.remove.take();
            }
            if slot.start.is_none() && slot.remove.is_none() {
                slot.opener = self.opener.take();
                if slot.opener.is_none() {
                    slot.group = self.moves[0].take();
                    self.moves.rotate_left(1);
                    if slot.group.is_none() {
                        slot.pin = self.pins[0].take();
                        self.pins.rotate_left(1);
                        if slot.pin.is_none() {
                            slot.desktop = self.desktop.take();
                        }
                    }
                }
            }
        }
        if !is_asked {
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
            Answer::Moved(id, kind, is_done) => {
                self.look |= is_done;
                Done::Moved(id, kind, is_done)
            }
            Answer::Pinned(id, is_done) => {
                self.look = true;
                match is_done {
                    true => Done::Forgotten,
                    false => Done::NotPinned(id),
                }
            }
            Answer::OnDesktop(_, false) => Done::Forgotten,
            Answer::OnDesktop(id, true) => {
                // There can be one more.
                self.look = true;
                Done::OnDesktop(id)
            }
            Answer::Told(change, is_done) => {
                self.own.told(change);
                match is_done {
                    true => Done::Forgotten,
                    false => Done::NotChanged(AppId::new(APPS[change.app].id)),
                }
            }
            Answer::Rights(own) => {
                let choice = self.doing.take()?;
                // Without an answer it has nothing. What is open follows with the next request.
                if self.own.choose(choice.id.as_str(), own.has) {
                    return Some(match choice.has {
                        Some(_) if !own.is_done => Done::NotChanged(choice.id),
                        _ => Done::Forgotten,
                    });
                }
                // Without an answer the page has nothing to choose.
                let is_known = own.is_done || own.asks != 0;
                let same = |known: &Option<(AppId, Rights)>| {
                    known.is_some_and(|(id, _)| id.as_str() == choice.id.as_str())
                };
                let place = self.known.iter().position(same).unwrap_or(KNOWN - 1);
                self.known[..=place].rotate_right(1);
                self.known[0] = is_known.then_some((choice.id, own));
                match choice.has {
                    None if choice.question => {
                        let known = rights::HOME | rights::SAID_HOME;
                        let is_open = own.asks & rights::HOME != 0 && own.has & known == 0;
                        match is_open {
                            true => Done::Question(choice.id),
                            false => Done::Forgotten,
                        }
                    }
                    None => Done::Rights(choice.id, choice.window),
                    Some(_) if own.is_done => {
                        // The list says what it had.
                        self.look = true;
                        Done::Forgotten
                    }
                    Some(_) => Done::NotChanged(choice.id),
                }
            }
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
            let moved = slot.group.take().map(|(id, kind)| {
                let is_done = group(Endpoint(apps), id.as_str(), Some(kind)) == Some(kind);
                Answer::Moved(id, kind, is_done)
            });
            let pinned = slot.pin.take().map(|(id, on)| {
                let is_done = pin(Endpoint(apps), id.as_str(), on);
                Answer::Pinned(id, is_done)
            });
            let on_desktop = slot.desktop.take().map(|id| {
                let is_done = put_on_desktop(Endpoint(apps), id.as_str());
                Answer::OnDesktop(id, is_done)
            });
            if let Some(answer) = moved.or(pinned).or(on_desktop) {
                slot.answer = Some(answer);
                fence(Ordering::Release);
                if Notification(completion).signal(INSTALLED_READY).is_err() {
                    break;
                }
                continue;
            }
            if let Some(change) = slot.change.take() {
                let request = Request::Runs {
                    badges: change.badges,
                    has: change.has,
                };
                slot.answer = Some(Answer::Told(
                    change,
                    rights_of(Endpoint(apps), request).is_done,
                ));
                fence(Ordering::Release);
                if Notification(completion).signal(INSTALLED_READY).is_err() {
                    break;
                }
                continue;
            }
            slot.answer = Some(match (slot.choice.take(), asked) {
                (Some(choice), _) => Answer::Rights(choose(Endpoint(apps), &choice)),
                (None, (Some(start), ..)) => {
                    let (outcome, id) = launch(Endpoint(apps), start);
                    slot.called = id;
                    Answer::Start(outcome)
                }
                (None, (None, Some((id, name)), _)) => {
                    Answer::Removed(remove(Endpoint(apps), id.as_str()), name)
                }
                (None, (None, None, Some((ending, true)))) => {
                    opener(Endpoint(apps), Request::Forget { ending });
                    Answer::Forgotten
                }
                (None, (None, None, Some((ending, false)))) => {
                    let language = Language::new(crate::i18n::code());
                    let request = language.map(|language| Request::Opener { language, ending });
                    let found = request.and_then(|request| opener(Endpoint(apps), request));
                    let (id, name) = found.unzip();
                    slot.called = id.unwrap_or(AppId::EMPTY);
                    Answer::Opener(name)
                }
                (None, (None, None, None)) => {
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
        if !list.add(app.id, &app.name, app.opens, [app.asks, app.has]) {
            let _ = libtoren::debug_write("gui-apps: no room in the menu for all installed apps\n");
            break;
        }
        list.set_kind(list.len() - 1, app.kind);
        list.set_for_desktop(list.len() - 1, app.desktop);
        if app.waits {
            list.last_waits();
        }
        at = app.next;
    }
    list.sort();
    for (index, app) in APPS.iter().enumerate() {
        list.set_own_kind(index, group(apps, app.id, None));
    }
    add_pins(apps, list);
}

/// Which of them are in the dock.
#[inline(never)]
fn add_pins(apps: Endpoint, list: &mut List) {
    let mut buf = [0; MAX_ENCODED];
    for place in 0.. {
        let Ok((len, _)) = ask(apps, Request::Pinned { place }, [None; 2], &mut buf) else {
            break;
        };
        let Ok(Some(id)) = decode_pinned(&buf[..len]) else {
            break;
        };
        // One that is not installed any more has no place there.
        if let Some(index) = list.exactly(id) {
            list.docked.set(index, true);
        }
    }
}

/// Whether it was saved.
#[inline(never)]
fn pin(apps: Endpoint, id: &str, on: bool) -> bool {
    let mut buf = [0; MAX_ENCODED];
    let sent = ask(apps, Request::Pin { id, on }, [None; 2], &mut buf);
    sent.is_ok_and(|(len, _)| decode_pin(&buf[..len]) == Ok(true))
}

/// Whether it was written down.
#[inline(never)]
fn put_on_desktop(apps: Endpoint, id: &str) -> bool {
    let mut buf = [0; MAX_ENCODED];
    let sent = ask(apps, Request::OnDesktop { id }, [None; 2], &mut buf);
    sent.is_ok_and(|(len, _)| decode_on_desktop(&buf[..len]) == Ok(true))
}

/// The group of the menu that the user has chosen for an app. `kind`: from now on this one.
#[inline(never)]
fn group(apps: Endpoint, id: &str, kind: Option<Kind>) -> Option<Kind> {
    let mut buf = [0; MAX_ENCODED];
    let (len, _) = ask(apps, Request::Group { id, kind }, [None; 2], &mut buf).ok()?;
    decode_group(&buf[..len]).ok()?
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
    let zone = toren_settings::local_zone().raw();
    let request = match start.file {
        Some(_) if id.is_empty() => Request::StartFile {
            colours,
            language,
            zone,
            layout,
        },
        Some(_) if id != WINE => Request::OpenWith {
            colours,
            language,
            zone,
            layout,
            id,
        },
        Some(_) => Request::Open {
            colours,
            language,
            zone,
            layout,
            name: start.name,
        },
        None => Request::Start {
            colours,
            language,
            zone,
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

fn choose(apps: Endpoint, choice: &Choice) -> Rights {
    let request = Request::Rights {
        id: choice.id.as_str(),
        has: choice.has,
    };
    rights_of(apps, request)
}

/// Without an answer it is not done, and nothing is known.
fn rights_of(apps: Endpoint, request: Request<'_>) -> Rights {
    let mut buf = [0; MAX_ENCODED];
    let answer = ask(apps, request, [None; 2], &mut buf).ok();
    let rights = answer.and_then(|(len, _)| decode_rights(&buf[..len]).ok());
    rights.unwrap_or_default()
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
