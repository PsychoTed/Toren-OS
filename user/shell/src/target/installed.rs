// SPDX-License-Identifier: MIT OR Apache-2.0
//! The shell without a console: the worker that starts installed apps for the desktop (ADR-0065,
//! `kernel/src/installed_apps.rs`). It says which there are and starts one as `apps run` does. The apps end with it, and
//! it ends with the desktop.
//!
//! It also has an app's icon decoded, in a process of its own (`user/image-decoder`), since the file is a stranger's.
//!
//! What an app writes goes to the system's log. Nobody types to it: its input is at its end.

use super::apps::{FOLDER, KIND};
use super::linux::{
    Arguments, Desktop, Failed, Keyboard, MEMORY_TIME, Programs, ask, protocol, read_file,
    tell_memory,
};
use super::{CHILD, KEYS, Shell};
use libtoren::wire::MAX_MESSAGE;
use libtoren::{
    Deadline, Endpoint, Error, ExitStatus, Handle, KILL_ON_CLOSE, Message, Notification,
    OwnedHandle, SpawnGrant, clock_get, flags, launch, mem_create, mem_map, process_bind,
    process_spawn, process_status, rights, startup::Startup, thread_create, window,
};
use toren_gui_proto::installed::{
    App, Colours, ICON_BYTES, ID, MAX_ENCODED, Outcome, Request, encode_app, encode_icon,
    encode_outcome,
};

/// The most apps that it runs at a time: as many as there can be windows of Linux programs.
const MOST: usize = 4;
const DECODER: &str = "image-decoder";
/// The longest file for an icon. The largest that Flathub's apps have are about 20 KiB.
const ICON_FILE: u64 = 256 * 1024;
/// The longest that the decoder may take for one.
const ICON_TIME: u64 = 5_000_000_000;
/// The bit for requests, which nothing else in this process uses: there are no keys.
const REQUESTS: u64 = KEYS;

/// An app's id.
struct Id([u8; ID], usize);

impl Id {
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
    /// The app with this id.
    App(&'a str),
    /// The program in this file.
    File(OwnedHandle),
}

struct Running {
    /// Empty for a program that is not installed.
    id: Id,
    programs: Programs,
    /// Where they read how much memory there is.
    page: OwnedHandle,
    /// Its way to ask the desktop for windows.
    windows: OwnedHandle,
}

type Apps = [Option<Running>; MOST];

/// Offset of the worker's stack in the mapping window.
const STACK_AT: u64 = 0x16_0000_0000;
/// A start needs more than the 16 KiB of the first stack, which the shell's own state takes a part of.
const STACK_BYTES: u64 = 64 * 1024;

/// What the worker's thread gets.
struct Job<'a> {
    startup: &'a Startup<'a>,
    requests: Handle,
}

/// Serve the desktop from a thread with a larger stack. That one ends the process.
pub fn run(startup: &Startup<'_>, requests: Handle) -> u32 {
    let Ok(never) = Notification::create() else {
        return 1;
    };
    let job = Job { startup, requests };
    let stack = window(STACK_AT);
    // SAFETY: nothing else uses this place in the window, and the page below it is not mapped. `job` stays where it is: this
    // thread does not leave this function once the other one runs.
    let started = unsafe {
        mem_map(stack, STACK_BYTES, 1).and_then(|_| {
            let entry = installed_apps_worker as *const () as u64;
            thread_create(entry, stack + STACK_BYTES, &raw const job as u64)
        })
    };
    if started.is_err() {
        return 1;
    }
    loop {
        let _ = Notification(never.handle()).wait(Deadline::Never);
    }
}

libtoren::thread_entry!("installed_apps_worker", worker);

unsafe extern "C" {
    fn installed_apps_worker();
}

extern "C" fn worker(job: u64) -> ! {
    // SAFETY: from `run`, which keeps it there and does not change it.
    let job = unsafe { &*(job as *const Job<'_>) };
    libtoren::exit(serve(job.startup, job.requests))
}

fn serve(startup: &Startup<'_>, requests: Handle) -> u32 {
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
    let mut apps = Apps::default();
    let mut bits = REQUESTS;
    loop {
        if bits & CHILD != 0 {
            end(&mut apps);
        }
        if bits & REQUESTS != 0 {
            match shell.serve_desktop(requests, &mut apps) {
                Error::WouldBlock => {}
                // The desktop is gone.
                Error::PeerDead => return 0,
                _ => return 1,
            }
        }
        // With no app there is nothing to do until somebody asks.
        let deadline = match apps.iter().flatten().next() {
            Some(_) => clock_get().map_or(Deadline::Never, |now| {
                Deadline::At(now.saturating_add(MEMORY_TIME))
            }),
            None => Deadline::Never,
        };
        bits = match notify.wait(deadline) {
            Ok(bits) => bits,
            Err(Error::TimedOut) => {
                let memory = shell.memory_for_programs();
                for app in apps.iter().flatten() {
                    let _ = tell_memory(&app.page, memory);
                }
                0
            }
            Err(_) => return 1,
        };
    }
}

/// Let go of the apps whose first program has ended, and with it end what else they started.
fn end(apps: &mut Apps) {
    for app in apps {
        let ended = |app: &Running| !matches!(process_status(app.programs.first()), Ok(None));
        if app.as_ref().is_some_and(ended)
            && let Some(app) = app.take()
        {
            drop(app.programs);
            // Without a desktop nobody has to know.
            let _ = say_ended(app.windows);
        }
    }
}

/// Tell the desktop, which takes back the files that the user picked for the app.
#[inline(never)]
fn say_ended(windows: OwnedHandle) -> Result<(), Error> {
    use toren_gui_proto::windows;
    let mut buf = [0; windows::MAX_ENCODED];
    let mut message = Message::new(&mut buf)?;
    let len = windows::Request::Ended.encode(message.buffer_mut());
    message.set_len(len.map_err(|_| Error::InvalidArgument)?)?;
    Endpoint(windows.handle()).call(&mut message, Deadline::Never)
}

/// The id at place `index` in the folder of the apps, in their order.
#[inline(never)]
fn id_of(tfs: Handle, index: u32) -> Option<Id> {
    /// Before each name: its kind, how long it is, and the size of the file.
    const HEAD: usize = 10;
    let mut buf = [0; MAX_MESSAGE];
    let folder = super::apps::text(format_args!("{FOLDER}/{KIND}")).ok()?;
    let path = [&index.to_le_bytes()[..], folder.as_str().as_bytes()];
    let (reply, _) = ask(tfs, &mut buf, protocol::LIST, path).ok()?;
    let len = usize::from(*reply.get(5)?);
    let id = core::str::from_utf8(reply.get(4 + HEAD..)?.get(..len)?).ok()?;
    Id::new(id)
}

impl Shell {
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
                    self.describe(language.as_str(), index, &mut out)
                }
                Ok(Request::Start {
                    colours,
                    language,
                    layout,
                    id,
                }) => {
                    let words = (language.as_str(), layout, colours);
                    let outcome = self.start_for_desktop(apps, What::App(id), words, windows);
                    encode_outcome(outcome, &mut out)
                }
                Ok(Request::StartFile {
                    colours,
                    language,
                    layout,
                }) => {
                    let words = (language.as_str(), layout, colours);
                    let what = file.map_or(What::App(""), What::File);
                    let outcome = self.start_for_desktop(apps, what, words, windows);
                    encode_outcome(outcome, &mut out)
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
        for index in index..u32::MAX {
            let Some(id) = self.tfs.and_then(|tfs| id_of(tfs, index)) else {
                break;
            };
            let id = id.as_str();
            // One that is being installed or removed is not there.
            if let Ok(place) = self.find_app(id) {
                let name = self.name_of(id, place.as_str(), language);
                let next = index + 1;
                return encode_app(Some(App { next, id, name }), out);
            }
        }
        encode_app(None, out)
    }

    /// The app's icon, for the desktop to read.
    #[inline(never)]
    fn icon(&self, id: &str) -> Result<OwnedHandle, Failed> {
        let tfs = self.tfs.ok_or(Error::CapDenied)?;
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
                && let Ok(pixels) = self.decode((file.0.handle(), file.1))
            {
                return Ok(pixels);
            }
        }
        Err(Failed::File(protocol::ERR_NOT_FOUND))
    }

    /// The pixels of a PNG file. The decoder gets the file and the place for them, and nothing else.
    fn decode(&self, (file, len): (Handle, u64)) -> Result<OwnedHandle, Failed> {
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
        let sizes = super::apps::text(format_args!("{len} 0"))?;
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

    fn start_for_desktop(
        &mut self,
        apps: &mut Apps,
        what: What<'_>,
        (language, layout, colours): (&str, &str, Colours),
        windows: Option<OwnedHandle>,
    ) -> Outcome {
        // One may have ended since.
        end(apps);
        let id = match what {
            What::App(id) => id,
            What::File(_) => "",
        };
        let is_running = |app: &Running| !id.is_empty() && app.id.as_str() == id;
        if apps.iter().flatten().any(is_running) {
            return Outcome::Running;
        }
        let Some((number, place)) = apps.iter_mut().enumerate().find(|(_, app)| app.is_none())
        else {
            return Outcome::Full;
        };
        let (Some(windows), Some(own_id)) = (windows, Id::new(id)) else {
            return Outcome::Failed;
        };
        let desktop = Desktop {
            windows: windows.handle(),
            layout,
            language,
            colours,
            font: self.font,
        };
        let is_file = matches!(what, What::File(_));
        let (programs, page) = match self.start_without_console(what, number, desktop) {
            Ok(started) => started,
            Err(Failed::Libraries) => return Outcome::NoLibraries,
            Err(Failed::Program(_)) => return Outcome::NoProgram,
            Err(Failed::File(protocol::ERR_NOT_FOUND)) if !is_file => return Outcome::NotInstalled,
            Err(Failed::File(_)) => return Outcome::Files,
            Err(_) => return Outcome::Failed,
        };
        // Without this it would never be let go of.
        if process_bind(programs.first(), Some((self.wake, CHILD))).is_err() {
            return Outcome::Failed;
        }
        *place = Some(Running {
            id: own_id,
            programs,
            page,
            windows,
        });
        Outcome::Started
    }

    fn start_without_console(
        &mut self,
        what: What<'_>,
        number: usize,
        desktop: Desktop<'_>,
    ) -> Result<(Programs, OwnedHandle), Failed> {
        let mut keyboard = Keyboard::new(self.memory_for_programs())?;
        keyboard.end();
        let programs = match what {
            What::App(id) => {
                let app: Arguments = self.find_app(id)?;
                self.start_app((id, app.as_str()), "", &keyboard, Some(desktop))?
            }
            What::File(file) => self.start_loose(file.handle(), number, &keyboard, desktop)?,
        };
        Ok((programs, keyboard.into_page()))
    }
}
