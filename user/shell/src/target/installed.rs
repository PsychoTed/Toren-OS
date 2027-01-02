// SPDX-License-Identifier: MIT OR Apache-2.0
//! The shell without a console: the worker that starts installed apps for the desktop (ADR-0065,
//! `kernel/src/installed_apps.rs`). It says which there are and starts one as `apps run` does. The apps end with it, and
//! it ends with the desktop.
//!
//! It also has an app's icon decoded, in a process of its own (`user/image-decoder`), since the file is a stranger's.
//!
//! What an app writes goes to the system's log. Nobody types to it: its input is at its end.

use super::apps::{App as Installed, Brought, FOLDER, KIND, PickKey, bring, name_at, own_folder};
use super::linux::{
    Arguments, Desktop, Failed, Keyboard, MEMORY_TIME, ProgramInput, Programs, protocol, read_file,
};
use super::{CHILD, KEYS, Shell, wine};
use core::ops::{Deref, DerefMut};
use libtoren::{
    Deadline, Endpoint, Error, ExitStatus, Handle, KILL_ON_CLOSE, Message, Notification,
    OwnedHandle, SpawnGrant, clock_get, debug_write, flags, launch, mem_create, mem_map,
    process_bind, process_spawn, process_status, random_fill, rights, startup::Startup, window,
};
use linux_image::PAGE;
use toren_gui_proto::installed::{
    App, Colours, Ending, Engine, FIREFOX, ICON_BYTES, ID, Kind, LAYOUT, Language, MAX_ENCODED,
    Name, Outcome, PROTON, Request, Rights, WINDOWS, WINE, encode_app, encode_group, encode_icon,
    encode_on_desktop, encode_outcome, encode_pin, encode_pinned, encode_rights, own_id,
};
use toren_gui_proto::windows;
use toren_settings::Zone;

/// Where the table of the apps that run is. Nothing else in this program uses the window from here on.
const APPS_AT: u64 = 0x19_0000_0000;
const DECODER: &str = "image-decoder";
/// The longest file for an icon. The largest that Flathub's apps have are about 20 KiB.
const ICON_FILE: u64 = 512 * 1024;
/// The longest that the decoder may take for one.
const ICON_TIME: u64 = 5_000_000_000;
/// For an app that is no Windows program: nobody has this one.
const NO_KEY: PickKey = [0; 16];
/// The bit for requests, which nothing else in this process uses: there are no keys.
const REQUESTS: u64 = KEYS;

/// An app's id.
#[derive(Clone, Copy)]
struct Id([u8; ID], usize);

impl Id {
    const EMPTY: Self = Self([0; ID], 0);

    fn is_empty(&self) -> bool {
        self.1 == 0
    }

    fn new(text: &str) -> Option<Self> {
        let mut own = [0; ID];
        own.get_mut(..text.len())?.copy_from_slice(text.as_bytes());
        Some(Self(own, text.len()))
    }

    fn as_str(&self) -> &str {
        core::str::from_utf8(&self.0[..self.1]).unwrap_or_default()
    }
}

/// What the desktop wants started.
enum What<'a> {
    /// The app with this id. If the user says what a Windows program runs in, it stays so.
    App(&'a str, Option<Engine>),
    /// The Windows program in this file, with the file's name.
    Open(OwnedHandle, Name),
    /// The program in this file.
    File(OwnedHandle),
    /// The app or the Windows program with this id, and a file of the user's for it to open.
    With(&'a str, OwnedHandle),
}

/// How the desktop wants it to look and to speak.
#[derive(Clone, Copy)]
struct Words {
    language: Language,
    zone: Zone,
    layout: [u8; LAYOUT],
    layout_len: usize,
    colours: Colours,
}

impl Words {
    /// The name of the layout is no longer than that: the request was read.
    fn new(language: Language, zone: u16, layout: &str, colours: Colours) -> Self {
        let mut own = [0; LAYOUT];
        let len = layout.len().min(LAYOUT);
        own[..len].copy_from_slice(&layout.as_bytes()[..len]);
        Self {
            language,
            zone: Zone::from_raw(zone).unwrap_or(Zone::UTC),
            layout: own,
            layout_len: len,
            colours,
        }
    }

    fn desktop(&self, windows: Handle, font: Option<Handle>) -> Desktop<'_> {
        Desktop {
            windows: Some(windows),
            layout: core::str::from_utf8(&self.layout[..self.layout_len]).unwrap_or_default(),
            language: self.language.as_str(),
            zone: self.zone,
            colours: self.colours,
            font,
            x11: false,
        }
    }
}

#[expect(
    clippy::large_enum_variant,
    reason = "there is no heap, and few that wait"
)]
enum State {
    /// With where the programs read how much memory there is, an app which file to open, and Wine which program to start next.
    /// And the key that brings files to them.
    Runs(Programs, ProgramInput, PickKey),
    /// A Windows program, until there is a `C:` for new ones: the line that starts it.
    Waits(Arguments),
}

struct Running {
    /// Empty for a program that is not installed.
    id: Id,
    state: State,
    words: Words,
    /// Its way to ask the desktop for windows.
    windows: OwnedHandle,
}

/// One place for each app that runs. The memory decides how many there can be (ADR-0074): there is no heap here, so the table has
/// pages of its own, one more each time that it is full. A place that is free is used again.
#[derive(Default)]
struct Places {
    /// How many there are, all of them written.
    count: usize,
    pages: u64,
}

impl Places {
    /// A free place and its number. `None`: there is no memory for one more.
    fn free(&mut self) -> Option<(usize, &mut Option<Running>)> {
        let number = match self.iter().position(Option::is_none) {
            Some(number) => number,
            None => self.add()?,
        };
        let place = self.get_mut(number)?;
        Some((number, place))
    }

    fn add(&mut self) -> Option<usize> {
        const SIZE: u64 = size_of::<Option<Running>>() as u64;
        const { assert!(align_of::<Running>() <= 4096) };
        let (at, number) = (window(APPS_AT), self.count);
        let end = SIZE.checked_mul(number as u64 + 1)?;
        while self.pages * PAGE < end {
            // SAFETY: the page after the last one, which nothing uses (`APPS_AT`).
            unsafe { mem_map(at + self.pages * PAGE, PAGE, 1) }.ok()?;
            self.pages += 1;
        }
        // SAFETY: the pages up to `end` are mapped and writable, and nobody has a reference to this place: it is after the last one.
        unsafe { (at as *mut Option<Running>).add(number).write(None) };
        self.count += 1;
        Some(number)
    }
}

impl Deref for Places {
    type Target = [Option<Running>];

    fn deref(&self) -> &Self::Target {
        if self.count == 0 {
            return &[];
        }
        // SAFETY: `add` has mapped and written this many, they stay mapped, and only the one `Places` leads to them.
        unsafe { core::slice::from_raw_parts(window(APPS_AT) as *const _, self.count) }
    }
}

impl DerefMut for Places {
    fn deref_mut(&mut self) -> &mut Self::Target {
        if self.count == 0 {
            return &mut [];
        }
        // SAFETY: as in `deref`, and `self` is borrowed for writing.
        unsafe { core::slice::from_raw_parts_mut(window(APPS_AT) as *mut _, self.count) }
    }
}

#[derive(Default)]
struct Apps {
    places: Places,
    /// Wine, while it makes the `C:` for new programs.
    making: Option<(Programs, ProgramInput)>,
    /// When to look whether there is one, once after the start of the desktop.
    looks_at: Option<u64>,
    /// There may be files of Windows programs that were removed.
    has_removed: bool,
}

impl Apps {
    /// Have the desktop ask the user about each app that has tried to reach the home network, if that is not known.
    fn ask_about_home(&self) {
        for app in self.places.iter().flatten() {
            if let State::Runs(programs, ..) = &app.state
                && programs.have_tried_home()
            {
                let _ = say(&app.windows, windows::Request::Home);
            }
        }
    }

    fn running(&self) -> impl Iterator<Item = (&Programs, &ProgramInput)> {
        let own = self.places.iter().flatten().filter_map(|app| {
            let State::Runs(programs, input, _) = &app.state else {
                return None;
            };
            Some((programs, input))
        });
        own.chain(
            self.making
                .iter()
                .map(|(programs, input)| (programs, input)),
        )
    }
}

/// The user's own first programs come before the `C:` for the next Windows program.
const LOOK_TIME: u64 = 20_000_000_000;

/// Serve the desktop.
pub fn run(startup: &Startup<'_>, requests: Handle) -> u32 {
    let Ok(wake) = Notification::create() else {
        return 1;
    };
    let notify = Notification(wake.handle());
    let Some(mut shell) = Shell::new(startup, None, notify) else {
        return 1;
    };
    let requests = Endpoint(requests);
    if requests.bind(Some((notify, REQUESTS))).is_err() {
        return 1;
    }
    let mut apps = Apps {
        looks_at: clock_get().map(|now| now.saturating_add(LOOK_TIME)).ok(),
        ..Apps::default()
    };
    let mut bits = REQUESTS;
    loop {
        if bits & CHILD != 0 {
            shell.end(&mut apps);
        }
        if bits & REQUESTS != 0 {
            match shell.serve_desktop(requests, &mut apps) {
                Error::WouldBlock => {}
                // The desktop is gone.
                Error::PeerDead => return 0,
                _ => return 1,
            }
        }
        if apps.has_removed {
            // A part at a time, so that whoever asks does not wait for thousands of files.
            let done = shell.tfs.map(wine::clear_removed);
            apps.has_removed = matches!(done, Some(Ok(false)));
        }
        // With no app there is nothing to do until somebody asks.
        let now = clock_get().ok();
        if now >= apps.looks_at && apps.looks_at.take().is_some() {
            shell.look_for_new(&mut apps);
        }
        let memory = now.filter(|_| apps.running().next().is_some());
        let memory = memory.map(|now| now.saturating_add(MEMORY_TIME));
        let next = memory.into_iter().chain(apps.looks_at).min();
        let deadline = match next {
            _ if apps.has_removed => Deadline::Now,
            Some(at) => Deadline::At(at),
            None => Deadline::Never,
        };
        bits = match notify.wait(deadline) {
            Ok(bits) => bits,
            Err(Error::TimedOut | Error::WouldBlock) if apps.has_removed => 0,
            Err(Error::TimedOut) => {
                let memory = shell.memory_for_programs();
                for (_, input) in apps.running() {
                    let _ = input.tell_memory(memory);
                }
                apps.ask_about_home();
                0
            }
            Err(_) => return 1,
        };
    }
}

fn has_ended(programs: &Programs) -> bool {
    !matches!(process_status(programs.first()), Ok(None))
}

/// Tell the desktop something about the app that has this way to ask for windows.
#[inline(never)]
fn say(windows: &OwnedHandle, what: windows::Request) -> Result<(), Error> {
    let mut buf = [0; windows::MAX_ENCODED];
    let mut message = Message::new(&mut buf)?;
    let len = what.encode(message.buffer_mut());
    message.set_len(len.map_err(|_| Error::InvalidArgument)?)?;
    Endpoint(windows.handle()).call(&mut message, Deadline::Never)
}

/// The id at place `index` in the folder of the apps, in their order.
fn id_of(tfs: Handle, index: u32) -> Option<Id> {
    let folder = super::apps::text(format_args!("{FOLDER}/{KIND}")).ok()?;
    Id::new(name_at(tfs, folder.as_str(), index)?.as_str())
}

/// The app at place `index` of those that the package service is to fetch (`user/toren-packages/src/wanted.rs`).
fn waiting(tfs: Handle, index: u32) -> Option<Id> {
    let folder = super::apps::text(format_args!("{}/.wanted", super::apps::FOLDER)).ok()?;
    Id::new(name_at(tfs, folder.as_str(), index)?.as_str())
}

/// The version of the app at `place`: Wine's, for its `C:`.
fn version(place: &str) -> &str {
    place.rsplit('/').next().unwrap_or_default()
}

impl Shell {
    /// Let go of the apps whose first program has ended, and with it end what else they started. Windows programs that waited for
    /// a `C:` start when Wine has made it.
    fn end(&mut self, apps: &mut Apps) {
        for number in 0..apps.places.len() {
            let place = &mut apps.places[number];
            let ended = |app: &Running| matches!(&app.state, State::Runs(p, ..) if has_ended(p));
            if place.as_ref().is_some_and(ended)
                && let Some(app) = place.take()
            {
                let is_windows = |app: &Running| app.id.as_str().starts_with(WINDOWS);
                let was_windows = is_windows(&app);
                drop(app.state);
                // The next new program does not have to wait. While others run it would only be in their way.
                if was_windows && !apps.places.iter().flatten().any(is_windows) {
                    self.look_for_new(apps);
                }
                // It takes back the files that the user picked for the app. Without a desktop nobody has to know.
                let _ = say(&app.windows, windows::Request::Ended);
            }
        }
        if !apps.making.as_ref().is_some_and(|(p, _)| has_ended(p)) {
            return;
        }
        apps.making = None;
        let mut is_taken = false;
        for place in apps.places.iter_mut() {
            let Some(app) = place else { continue };
            let State::Waits(line) = &app.state else {
                continue;
            };
            let windows = app.windows.handle();
            match self.start_windows(app.id.as_str(), Some(line), &app.words, windows) {
                Ok(state) => (app.state, is_taken) = (state, true),
                // Another one that waited has it.
                Err(_) if is_taken && self.make_new(&mut apps.making).is_ok() => {}
                Err(_) => {
                    let _ = debug_write("apps: a Windows program got no C: and did not start\n");
                    if let Some(app) = place.take() {
                        let _ = say(&app.windows, windows::Request::Ended);
                    }
                }
            }
        }
    }

    /// Have Wine make the `C:` for the next new Windows program if there is none, so that nobody has to wait for it. Without Wine
    /// there is nothing to do.
    #[inline(never)]
    fn look_for_new(&mut self, apps: &mut Apps) {
        if self.find_app(WINE).is_ok()
            && let Err(why) = self.make_new(&mut apps.making)
        {
            let line = super::apps::text(format_args!("apps: no new C: {why}\n"));
            let _ = line.map(|line| debug_write(line.as_str()));
        }
    }

    /// Answer the requests that wait, and return why there is no more.
    fn serve_desktop(&mut self, requests: Endpoint, apps: &mut Apps) -> Error {
        loop {
            let mut buf = [0; MAX_ENCODED];
            let mut message = match Message::new(&mut buf) {
                Ok(message) => message,
                Err(error) => return error,
            };
            let mut token = match requests.recv(&mut message, Deadline::Now) {
                Ok(token) => token,
                Err(error) => return error,
            };
            let mut given = [None, None];
            for (at, handle) in message.caps().enumerate() {
                let handle = OwnedHandle::from_received(handle);
                if let Some(place) = given.get_mut(at) {
                    *place = Some(handle);
                }
            }
            let [windows, file] = given;
            let mut out = [0; MAX_ENCODED];
            let mut icon = None;
            let len = match Request::decode(message.bytes()) {
                Ok(Request::App { language, index }) => {
                    // The computer can have been turned off before they were gone.
                    apps.has_removed |= index == 0;
                    self.describe(language.as_str(), index, &mut out)
                }
                Ok(Request::Start {
                    colours,
                    language,
                    zone,
                    engine,
                    layout,
                    id,
                }) => {
                    let words = Words::new(language, zone, layout, colours);
                    let what = What::App(id, engine);
                    let (outcome, id) = self.start_for_desktop(apps, what, words, windows);
                    encode_outcome(outcome, id.as_str(), &mut out)
                }
                Ok(Request::Open {
                    colours,
                    language,
                    zone,
                    layout,
                    name,
                }) => {
                    let words = Words::new(language, zone, layout, colours);
                    let what = file.map_or(What::App("", None), |file| What::Open(file, name));
                    let (outcome, id) = self.start_for_desktop(apps, what, words, windows);
                    encode_outcome(outcome, id.as_str(), &mut out)
                }
                Ok(Request::OpenWith {
                    colours,
                    language,
                    zone,
                    layout,
                    id,
                }) => {
                    let words = Words::new(language, zone, layout, colours);
                    let what = file.map_or(What::App("", None), |file| What::With(id, file));
                    let (outcome, id) = self.start_for_desktop(apps, what, words, windows);
                    encode_outcome(outcome, id.as_str(), &mut out)
                }
                Ok(Request::Opener { language, ending }) => {
                    let found = self.opener(ending, language.as_str()).ok().flatten();
                    let app = found.as_ref().map(|(id, name)| App {
                        next: 0,
                        id: id.as_str(),
                        name: *name,
                        opens: true,
                        asks: 0,
                        has: 0,
                        kind: Kind::default(),
                        desktop: false,
                        waits: false,
                    });
                    encode_app(app, &mut out)
                }
                Ok(Request::Forget { ending }) => {
                    // At worst it is still remembered, which the user sees the next time.
                    let _ = self
                        .tfs
                        .map(|tfs| wine::Programs::open(tfs)?.set_opener(ending, None));
                    encode_app(None, &mut out)
                }
                Ok(Request::StartFile {
                    colours,
                    language,
                    zone,
                    layout,
                }) => {
                    let words = Words::new(language, zone, layout, colours);
                    let what = file.map_or(What::App("", None), What::File);
                    let (outcome, id) = self.start_for_desktop(apps, what, words, windows);
                    encode_outcome(outcome, id.as_str(), &mut out)
                }
                Ok(Request::Remove { id }) => {
                    encode_outcome(self.remove_windows(apps, id), "", &mut out)
                }
                Ok(Request::Rights { id, has }) => {
                    encode_rights(self.rights_for_desktop(apps, id, has), &mut out)
                }
                Ok(Request::Runs { badges, has }) => {
                    let is_done = self.renew_own(badges, has).is_ok();
                    let (asks, has) = (0, 0);
                    encode_rights(Rights { asks, has, is_done }, &mut out)
                }
                Ok(Request::Group { id, kind }) => encode_group(self.group(id, kind), &mut out),
                Ok(Request::Pinned { place }) => {
                    let id = self.pinned(place);
                    encode_pinned(id.as_ref().map_or("", |id| id.as_str()), &mut out)
                }
                Ok(Request::Pin { id, on }) => encode_pin(self.pin(id, on).is_ok(), &mut out),
                Ok(Request::OnDesktop { id }) => {
                    let programs = self.tfs.map(wine::Programs::open);
                    let done = programs.map(|own| own?.set_on_desktop(id));
                    encode_on_desktop(matches!(done, Some(Ok(()))), &mut out)
                }
                Ok(Request::Icon { id }) => {
                    icon = self.icon(id).ok();
                    encode_icon(&mut out)
                }
                // Not a request: an empty answer.
                Err(_) => Ok(0),
            };
            let len = len.ok().filter(|len| *len <= token.capacity());
            if let Ok(mut answer) = Message::new(&mut out)
                && answer.set_len(len.unwrap_or(0)).is_ok()
            {
                if let Some(icon) = &icon
                    && answer.push_cap(icon.handle()).is_err()
                {
                    continue;
                }
                // A desktop that is gone does not stop the worker: the next `recv` does.
                if token.reply(answer).is_ok() {
                    // It moved with the answer.
                    core::mem::forget(icon);
                }
            }
        }
    }

    fn describe(
        &self,
        language: &str,
        index: u32,
        out: &mut [u8],
    ) -> Result<usize, libtoren::wire::DecodeError> {
        /// Where the apps that are still to be fetched begin, and the Windows programs.
        const WAITING: u32 = 1 << 30;
        const FIRST: u32 = 1 << 31;
        for index in index..WAITING {
            let Some(id) = self.tfs.and_then(|tfs| id_of(tfs, index)) else {
                break;
            };
            let id = id.as_str();
            // One that is being installed or removed is not there.
            if ![WINE, PROTON].contains(&id)
                && let Ok(place) = self.find_app(id)
            {
                let name = self.name_of(id, place.as_str(), language);
                let [asks, has] = self.listed_rights(id);
                let app = App {
                    next: index + 1,
                    id,
                    name,
                    opens: self.file_arguments(id, place.as_str()).is_some(),
                    asks,
                    has,
                    kind: self.group_of(id, place.as_str()),
                    desktop: false,
                    waits: false,
                };
                return encode_app(Some(app), out);
            }
        }
        for index in index.max(WAITING)..FIRST {
            let waits = self.tfs.and_then(|tfs| waiting(tfs, index - WAITING));
            let Some(id) = waits else {
                break;
            };
            let id = id.as_str();
            if self.find_app(id).is_err() {
                let (name, kind) = match id {
                    PROTON => ("Proton", Kind::Game),
                    FIREFOX => ("Firefox", Kind::Program),
                    _ => (id, Kind::Program),
                };
                let app = App {
                    next: index + 1,
                    id,
                    name: Name::clean(name).unwrap_or(Name::EMPTY),
                    opens: false,
                    asks: 0,
                    has: 0,
                    kind,
                    desktop: false,
                    waits: true,
                };
                return encode_app(Some(app), out);
            }
        }
        // Without Wine they cannot start, and their files are still there.
        let programs = self.tfs.filter(|_| self.find_app(WINE).is_ok());
        let programs = programs.and_then(|tfs| wine::Programs::open(tfs).ok());
        let found = programs.as_ref();
        let found = found.and_then(|own| own.next(index.saturating_sub(FIRST)).ok().flatten());
        match found {
            Some((next, id, name)) => {
                let desktop = programs.map(|own| own.wants_desktop(id.as_str()));
                let [asks, has] = self.listed_rights(id.as_str());
                let app = App {
                    next: FIRST + next,
                    id: id.as_str(),
                    name,
                    opens: true,
                    asks,
                    has,
                    kind: self.group(id.as_str(), None).unwrap_or_default(),
                    desktop: desktop.is_some_and(|wants| wants.unwrap_or(false)),
                    waits: false,
                };
                encode_app(Some(app), out)
            }
            None => encode_app(None, out),
        }
    }

    /// The app or the Windows program that opens files with this ending, if it is still there.
    #[inline(never)]
    fn opener(&self, ending: Ending, language: &str) -> Result<Option<(Arguments, Name)>, Failed> {
        let programs = wine::Programs::open(self.tfs.ok_or(Error::CapDenied)?)?;
        let Some(id) = programs.opener(ending)? else {
            return Ok(None);
        };
        if id.as_str().starts_with(WINDOWS) {
            // Without Wine it cannot.
            self.find_app(WINE)?;
            return Ok(programs.name(id.as_str()).map(|name| (id, name)));
        }
        let place = self.find_app(id.as_str())?;
        let name = self.name_of(id.as_str(), place.as_str(), language);
        Ok(Some((id, name)))
    }

    /// The app's icon, for the desktop to read.
    #[inline(never)]
    fn icon(&self, id: &str) -> Result<OwnedHandle, Failed> {
        let tfs = self.tfs.ok_or(Error::CapDenied)?;
        if id.starts_with(WINDOWS) {
            let (file, len) = wine::Programs::open(tfs)?.icon(id, ICON_FILE)?;
            return self.decode((file.handle(), len), "icon");
        }
        let app = self.find_app(id)?;
        let app = app.as_str();
        // Flathub's own copy for software centres comes first: it always has this size.
        let shared = "files/share/app-info/icons/flatpak/64x64";
        for (folder, end) in [
            (shared, ".png"),
            (shared, ".desktop.png"),
            ("files/share/icons/hicolor/64x64/apps", ".png"),
        ] {
            let path = super::apps::text(format_args!("{app}/{folder}/{id}{end}"))?;
            if let Ok(file) = read_file(tfs, path.as_str(), ICON_FILE)
                && let Ok(pixels) = self.decode((file.0.handle(), file.1), "0")
            {
                return Ok(pixels);
            }
        }
        Err(Failed::File(protocol::ERR_NOT_FOUND))
    }

    /// The pixels of a PNG file, or of a Windows icon. The decoder gets the file and the place for them, and nothing else.
    /// `what`: its second argument, "0" for no picture above it or "icon".
    fn decode(&self, (file, len): (Handle, u64), what: &str) -> Result<OwnedHandle, Failed> {
        let launcher = self.launcher.ok_or(Error::CapDenied)?;
        let spawner = self.spawner.ok_or(Error::CapDenied)?;
        let (image, image_len) = launch::image(launcher, DECODER)?;
        // A larger picture does not fit, which the decoder sees.
        let pixels = mem_create((ICON_BYTES as u64).div_ceil(linux_image::PAGE))?;
        let grant = |name, handle, rights| SpawnGrant {
            name,
            handle,
            rights,
            flags: 0,
        };
        let sizes = super::apps::text(format_args!("{len} {what}"))?;
        let ended = Notification::create()?;
        let decoder = process_spawn(
            spawner,
            image.handle(),
            image_len,
            KILL_ON_CLOSE,
            &[
                grant("base-png", file, rights::READ | rights::MAP),
                grant(
                    "pixels",
                    pixels.handle(),
                    rights::READ | rights::WRITE | rights::MAP,
                ),
            ],
            sizes.as_str(),
        )?;
        process_bind(decoder.handle(), Some((Notification(ended.handle()), 1)))?;
        let deadline = clock_get()?.saturating_add(ICON_TIME);
        Notification(ended.handle()).wait(Deadline::At(deadline))?;
        match process_status(decoder.handle())? {
            Some(ExitStatus::Exited(0)) => {
                let read = rights::READ | rights::MAP;
                Ok(pixels.handle().derive(read, flags::TRANSFERABLE)?)
            }
            _ => Err(Error::InvalidArgument.into()),
        }
    }

    /// What the user lets an app do. `has`: now and from now on this. One that is open keeps nothing that was taken from it.
    fn rights_for_desktop(&mut self, apps: &Apps, id: &str, has: Option<u8>) -> Rights {
        let mut is_done = has.is_none_or(|has| self.set_rights(id, has).is_ok());
        let running = apps.places.iter().flatten();
        for app in running.filter(|app| has.is_some() && app.id.as_str() == own_id(id)) {
            // One that waits for its `C:` reads them when it starts.
            if let State::Runs(programs, ..) = &app.state
                && self.renew_rights(id, programs).is_err()
            {
                is_done = false;
            }
        }
        let own = self.rights_of(id);
        is_done &= own.is_ok();
        let [asks, has] = own.unwrap_or_default();
        Rights { asks, has, is_done }
    }

    /// Remove a Windows program with its `C:`, unless it is open.
    fn remove_windows(&mut self, apps: &mut Apps, id: &str) -> Outcome {
        // It may have ended since.
        self.end(apps);
        let mut running = apps.places.iter().flatten();
        if running.any(|app| app.id.as_str() == id) {
            return Outcome::Running;
        }
        let Some((tfs, program)) = self.tfs.zip(id.strip_prefix(WINDOWS)) else {
            return Outcome::Failed;
        };
        let removed = wine::Programs::open(tfs).and_then(|own| own.remove_program(program));
        match removed {
            Ok(()) => {
                apps.has_removed = true;
                Outcome::Removed
            }
            Err(why) => outcome(why, &What::App(id, None)),
        }
    }

    /// What came of it, and for a file that is a Windows program its id.
    fn start_for_desktop(
        &mut self,
        apps: &mut Apps,
        what: What<'_>,
        words: Words,
        windows: Option<OwnedHandle>,
    ) -> (Outcome, Id) {
        // One may have ended since.
        self.end(apps);
        let is_file = matches!(what, What::Open(..));
        let failed = |why, what: &What<'_>| (outcome(why, what), Id::EMPTY);
        let (id, line) = match self.windows_program(&what) {
            Ok(Some((id, line))) => (id, Some(line)),
            Ok(None) => (Id::EMPTY, None),
            Err(why) => return failed(why, &what),
        };
        let id = match what {
            What::App(own, _) | What::With(own, _) if line.is_none() => Id::new(own),
            _ => Some(id),
        };
        let Some(id) = id else {
            return (Outcome::Failed, Id::EMPTY);
        };
        let said = if is_file { id } else { Id::EMPTY };
        let mut running = apps.places.iter_mut().flatten();
        let is_same = |app: &&mut Running| !id.is_empty() && app.id.as_str() == id.as_str();
        if let Some(app) = running.find(is_same) {
            // Its `C:` cannot go to the other one now, and a second copy of the program would not run in what the user chose.
            if let What::App(_, Some(engine)) = what {
                match self.runs_in(id.as_str()) {
                    Ok(own) if own == engine => {}
                    Ok(_) => return (Outcome::OtherEngine, Id::EMPTY),
                    Err(why) => return failed(why, &what),
                }
            }
            let outcome = match (&mut app.state, line) {
                (state @ State::Runs(..), Some(line)) => {
                    match self.say(state, &line, document(&what)) {
                        Ok(()) => Outcome::Passed,
                        Err(why) => outcome(why, &what),
                    }
                }
                (State::Runs(_, input, key), None) => match document(&what) {
                    Some((id, file)) => match self.hand(input, key, id, file) {
                        Ok(true) => Outcome::Passed,
                        // It has not taken the last one yet.
                        Ok(false) => Outcome::Running,
                        Err(why) => outcome(why, &what),
                    },
                    None => Outcome::Running,
                },
                _ => Outcome::Running,
            };
            return (outcome, said);
        }
        let Some((number, place)) = apps.places.free() else {
            return (Outcome::Full, Id::EMPTY);
        };
        let Some(windows) = windows else {
            return (Outcome::Failed, Id::EMPTY);
        };
        if let Some(line) = &line {
            let chosen = match what {
                What::App(_, engine) => engine,
                _ => None,
            };
            match self.has_engine(id.as_str(), line, chosen) {
                Ok(true) => {}
                Ok(false) => {
                    let again = match what {
                        What::App(own, _) | What::With(own, _) => Id::new(own),
                        _ => {
                            let program = id.as_str().strip_prefix(WINDOWS).unwrap_or_default();
                            let own = wine::own_file(program, line.as_str()).ok();
                            own.and_then(|own| Id::new(own.as_str()))
                        }
                    };
                    return match again {
                        Some(again) => (Outcome::NoProton, again),
                        None => (Outcome::Failed, Id::EMPTY),
                    };
                }
                Err(why) => return failed(why, &what),
            }
        }
        let own = windows.handle();
        let state = match (&what, line) {
            (What::With(..), Some(line)) => {
                let state = self.start_windows(id.as_str(), None, &words, own);
                state.and_then(|mut state| {
                    self.say(&mut state, &line, document(&what))?;
                    Ok(state)
                })
            }
            (_, Some(line)) => {
                // What a new `C:` takes the place of.
                apps.has_removed = true;
                self.windows_state(&mut apps.making, id, line, &words, own)
            }
            (What::File(file), None) => {
                self.start_file(file.handle(), number, words.desktop(own, self.font))
            }
            _ => {
                let desktop = words.desktop(own, self.font);
                self.start_installed(id.as_str(), document(&what), desktop)
            }
        };
        match state {
            Ok(state) => {
                let outcome = match &state {
                    State::Runs(..) => Outcome::Started,
                    State::Waits(..) => Outcome::Preparing,
                };
                *place = Some(Running {
                    id,
                    state,
                    words,
                    windows,
                });
                (outcome, said)
            }
            Err(why) => failed(why, &what),
        }
    }

    /// Have the Windows programs that run in `state` start one more: the line for it, and what it is to open. That program is
    /// from now on the one for files with the same ending.
    #[inline(never)]
    fn say(
        &self,
        state: &mut State,
        line: &Arguments,
        document: Option<(&str, Handle)>,
    ) -> Result<(), Failed> {
        let State::Runs(_, input, key) = state else {
            return Err(Error::InvalidArgument.into());
        };
        let line = match document {
            None => input.say(line.as_str())?,
            Some((id, file)) => {
                let Brought { number, ending, .. } = bring(file, key)?;
                let program = line.as_str().trim_end();
                let line = super::apps::text(format_args!("{program}\t{number}\n"))?;
                let said = input.say(line.as_str())?;
                self.remember(ending, id);
                said
            }
        };
        line.then_some(()).ok_or(Error::WouldBlock.into())
    }

    /// Have a running app open one more file.
    #[inline(never)]
    fn hand(
        &self,
        input: &ProgramInput,
        key: &PickKey,
        id: &str,
        file: Handle,
    ) -> Result<bool, Failed> {
        let brought = bring(file, key)?;
        self.remember(brought.ending, id);
        Ok(input.give_document(id, brought.path.as_str())?)
    }

    /// From now on `id` opens files with this ending.
    pub(super) fn remember(&self, ending: Option<Ending>, id: &str) {
        if let (Some(tfs), Some(ending)) = (self.tfs, ending) {
            // The user is asked again if it fails.
            let _ = wine::Programs::open(tfs).and_then(|own| own.set_opener(ending, Some(id)));
        }
    }

    /// The id and the line for Wine, if it is a Windows program.
    #[inline(never)]
    fn windows_program(&self, what: &What<'_>) -> Result<Option<(Id, Arguments)>, Failed> {
        let (file, id) = match what {
            What::Open(file, name) => (Some((file, name)), ""),
            What::App(id, _) if id.starts_with(WINDOWS) => (None, *id),
            What::With(id, _) if id.starts_with(WINDOWS) => (None, *id),
            _ => return Ok(None),
        };
        // Before the user waits for a copy that nobody can open.
        self.find_app(WINE)?;
        let programs = wine::Programs::open(self.tfs.ok_or(Error::CapDenied)?)?;
        let (program, line) = match file {
            Some((file, name)) => programs.bring(file.handle(), *name)?,
            None => programs.installed(id)?,
        };
        let id = super::apps::text(format_args!("{WINDOWS}{}", program.as_str()))?;
        Ok(Some((
            Id::new(id.as_str()).ok_or(Error::InvalidArgument)?,
            line,
        )))
    }

    /// What the Windows program `id` runs in, if it runs.
    fn runs_in(&self, id: &str) -> Result<Engine, Failed> {
        let programs = wine::Programs::open(self.tfs.ok_or(Error::CapDenied)?)?;
        let known = programs.engine(id.strip_prefix(WINDOWS).unwrap_or_default())?;
        Ok(known.unwrap_or(Engine::Wine))
    }

    /// Decide what the Windows program `id` runs in: what the user chose, now or before, or else Proton if it draws with Direct3D. That
    /// stays, for all that is on its `C:`, since a `C:` takes some time to go from one to the other. `false`: Proton, which is not
    /// installed.
    #[inline(never)]
    fn has_engine(
        &self,
        id: &str,
        line: &Arguments,
        chosen: Option<Engine>,
    ) -> Result<bool, Failed> {
        let programs = wine::Programs::open(self.tfs.ok_or(Error::CapDenied)?)?;
        let program = id.strip_prefix(WINDOWS).unwrap_or_default();
        let known = programs.engine(program)?;
        let engine = match chosen.or(known) {
            Some(engine) => engine,
            None if programs.has_direct3d(program, wine::path_in(line.as_str()))? => Engine::Proton,
            None => return Ok(true),
        };
        if engine == Engine::Proton && self.find_app(PROTON).is_err() {
            return Ok(false);
        }
        if known != Some(engine) {
            programs.set_engine(program, engine)?;
        }
        Ok(true)
    }

    /// Start a Windows program, or have Wine make the `C:` that a new one begins as first. That takes a minute or so, once.
    fn windows_state(
        &mut self,
        making: &mut Option<(Programs, ProgramInput)>,
        id: Id,
        line: Arguments,
        words: &Words,
        windows: Handle,
    ) -> Result<State, Failed> {
        let is_ready = self.has_windows(id.as_str())?;
        if is_ready || self.make_new(making)? {
            return self.start_windows(id.as_str(), Some(&line), words, windows);
        }
        Ok(State::Waits(line))
    }

    /// Whether the Windows program has its `C:`.
    #[inline(never)]
    fn has_windows(&self, id: &str) -> Result<bool, Failed> {
        let programs = wine::Programs::open(self.tfs.ok_or(Error::CapDenied)?)?;
        programs.is_ready(id.strip_prefix(WINDOWS).unwrap_or_default())
    }

    /// Have Wine make the `C:` for the next new program, unless it does already. `true`: there is one.
    #[inline(never)]
    fn make_new(&mut self, making: &mut Option<(Programs, ProgramInput)>) -> Result<bool, Failed> {
        if making.is_none() {
            let place = self.find_app(WINE)?;
            let version = version(place.as_str());
            if wine::Programs::open(self.tfs.ok_or(Error::CapDenied)?)?.has_new(version)? {
                return Ok(true);
            }
            let args = super::apps::text(format_args!("new {version}"))?;
            let folder = super::apps::text(format_args!("{}/{}", wine::FOLDER, wine::NEW))?;
            let app = Installed {
                place: place.as_str(),
                own: folder.as_str(),
                downloads: None,
                args: args.as_str(),
                picks: None,
                document: None,
            };
            // It needs nothing of the desktop, and Wine takes the colours when a program starts.
            let desktop = Desktop {
                windows: None,
                layout: "",
                language: self.lang.code(),
                zone: Zone::UTC,
                colours: [0; _],
                font: None,
                x11: false,
            };
            let keyboard = self.nothing_to_read()?;
            *making = Some(self.start_with(app, keyboard, desktop)?);
        }
        Ok(false)
    }

    /// Start a Windows program, for which there is a `C:`. Without a line it waits for one.
    #[inline(never)]
    fn start_windows(
        &mut self,
        id: &str,
        line: Option<&Arguments>,
        words: &Words,
        windows: Handle,
    ) -> Result<State, Failed> {
        let tfs = self.tfs.ok_or(Error::CapDenied)?;
        let programs = wine::Programs::open(tfs)?;
        let program = id.strip_prefix(WINDOWS).unwrap_or_default();
        let wine = self.find_app(WINE)?;
        let place = match programs.engine(program)?.unwrap_or(Engine::Wine) {
            Engine::Wine => None,
            engine => Some(self.find_app(engine.app())?),
        };
        let place = place.as_ref().unwrap_or(&wine);
        if !programs.is_ready(program)? {
            // Only what Wine has made for this version is whole. Proton brings it up to date for itself.
            if !programs.has_new(version(wine.as_str()))? {
                return Err(Failed::File(protocol::ERR_NOT_FOUND));
            }
            programs.take_new(program)?;
        }
        let is_wine = core::ptr::eq(place, &wine);
        let x11 = is_wine && programs.needs_x11(program)?;
        drop(programs);
        let version = version(place.as_str());
        let args = super::apps::text(format_args!("own {version}"))?;
        let folder = super::apps::text(format_args!("{}/{program}", wine::FOLDER))?;
        let mut key = PickKey::default();
        random_fill(&mut key)?;
        let app = Installed {
            place: place.as_str(),
            own: folder.as_str(),
            downloads: None,
            args: args.as_str(),
            picks: Some(&key),
            document: None,
        };
        let mut keyboard = self.new_keyboard()?;
        if let Some(line) = line {
            keyboard.say(line.as_str());
        }
        let desktop = Desktop {
            x11,
            ..words.desktop(windows, self.font)
        };
        let programs = self.start_app(app, &keyboard, Some(desktop))?;
        let (programs, input) = self.hear_end(programs, keyboard)?;
        Ok(State::Runs(programs, input, key))
    }

    /// The page for programs that are about to start, with what they are told of the machine.
    pub(super) fn new_keyboard(&self) -> Result<Keyboard, Error> {
        Keyboard::new(self.memory_for_programs(), self.processors_for_programs())
    }

    fn nothing_to_read(&self) -> Result<Keyboard, Failed> {
        let mut keyboard = self.new_keyboard()?;
        keyboard.end();
        Ok(keyboard)
    }

    fn start_with(
        &mut self,
        app: Installed<'_>,
        keyboard: Keyboard,
        desktop: Desktop<'_>,
    ) -> Result<(Programs, ProgramInput), Failed> {
        let programs = self.start_app(app, &keyboard, Some(desktop))?;
        self.hear_end(programs, keyboard)
    }

    fn start_installed(
        &mut self,
        id: &str,
        document: Option<(&str, Handle)>,
        desktop: Desktop<'_>,
    ) -> Result<State, Failed> {
        let place = self.find_app(id)?;
        let own = own_folder(id)?;
        let args = document.and_then(|_| self.file_arguments(id, place.as_str()));
        if document.is_some() && args.is_none() {
            return Err(Error::InvalidArgument.into());
        }
        let args = args.unwrap_or(Arguments::EMPTY);
        let mut key = PickKey::default();
        random_fill(&mut key)?;
        let keyboard = self.nothing_to_read()?;
        let app = Installed {
            place: place.as_str(),
            own: own.as_str(),
            downloads: self.downloads(id, place.as_str(), &keyboard)?,
            args: args.as_str(),
            picks: Some(&key),
            document: document.map(|(_, file)| (file, id)),
        };
        let (programs, input) = self.start_with(app, keyboard, desktop)?;
        Ok(State::Runs(programs, input, key))
    }

    fn start_file(
        &mut self,
        file: Handle,
        number: usize,
        desktop: Desktop<'_>,
    ) -> Result<State, Failed> {
        let mut keyboard = self.new_keyboard()?;
        keyboard.end();
        let programs = self.start_loose(file, number, &keyboard, desktop)?;
        let (programs, input) = self.hear_end(programs, keyboard)?;
        Ok(State::Runs(programs, input, NO_KEY))
    }

    /// Hear when the programs have ended: without that they would never be let go of.
    fn hear_end(
        &self,
        programs: Programs,
        keyboard: Keyboard,
    ) -> Result<(Programs, ProgramInput), Failed> {
        process_bind(programs.first(), Some((self.wake, CHILD)))?;
        Ok((programs, keyboard.into_input()))
    }
}

/// Which program opens which file.
fn document<'a>(what: &'a What<'_>) -> Option<(&'a str, Handle)> {
    match what {
        What::With(id, file) => Some((id, file.handle())),
        _ => None,
    }
}

/// Why it did not start, for the user. The system's log says it exactly.
fn outcome(why: Failed, what: &What<'_>) -> Outcome {
    let id = match what {
        What::App(id, _) | What::With(id, _) => id,
        What::Open(..) => "a Windows program",
        What::File(_) => "a program from a file",
    };
    if let Ok(line) = super::apps::text(format_args!("apps: {id}: {why}\n")) {
        let _ = debug_write(line.as_str());
    }
    match (why, what) {
        (Failed::Libraries, _) => Outcome::NoLibraries,
        (Failed::Program(_), _) => Outcome::NoProgram,
        (Failed::File(protocol::ERR_NOT_FOUND), What::App(..) | What::With(..)) => {
            Outcome::NotInstalled
        }
        (Failed::File(protocol::ERR_NOT_FOUND), What::Open(..)) => Outcome::NoOpener,
        (Failed::File(_), _) => Outcome::Files,
        (Failed::Toren(_), _) => Outcome::Failed,
    }
}
