// SPDX-License-Identifier: MIT OR Apache-2.0
//! The shell without a console: the worker that starts installed apps for the desktop (ADR-0065,
//! `kernel/src/installed_apps.rs`). It says which there are and starts one as `apps run` does. The apps end with it, and
//! it ends with the desktop.
//!
//! What an app writes goes to the system's log. Nobody types to it: its input is at its end.

use super::apps::{FOLDER, KIND};
use super::linux::{
    Arguments, Desktop, Failed, Keyboard, MEMORY_TIME, Programs, ask, protocol, tell_memory,
};
use super::{CHILD, KEYS, Shell};
use libtoren::wire::MAX_MESSAGE;
use libtoren::{
    Deadline, Endpoint, Error, Handle, Message, Notification, OwnedHandle, clock_get, mem_map,
    process_bind, process_status, startup::Startup, thread_create, window,
};
use toren_gui_proto::installed::{
    App, ID, MAX_ENCODED, Outcome, Request, encode_app, encode_outcome,
};

/// The most apps that it runs at a time: as many as there can be windows of Linux programs.
const MOST: usize = 4;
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

struct Running {
    id: Id,
    programs: Programs,
    /// Where they read how much memory there is.
    page: OwnedHandle,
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
        if app.as_ref().is_some_and(ended) {
            *app = None;
        }
    }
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
            let mut windows = None;
            for handle in message.caps() {
                windows = Some(OwnedHandle::from_received(handle));
            }
            let mut out = [0; MAX_ENCODED];
            let len = match Request::decode(message.bytes()) {
                Ok(Request::App(index)) => self.describe(index, &mut out),
                Ok(Request::Start { layout, id }) => {
                    let outcome = self.start_for_desktop(apps, id, layout, windows);
                    encode_outcome(outcome, &mut out)
                }
                // Not a request: an empty answer.
                Err(_) => Ok(0),
            };
            let len = len.ok().filter(|len| *len <= token.capacity());
            if let Ok(mut answer) = Message::new(&mut out)
                && answer.set_len(len.unwrap_or(0)).is_ok()
            {
                // A desktop that is gone does not stop the worker: the next `recv` does.
                let _ = token.reply(answer);
            }
        }
    }

    fn describe(&self, index: u32, out: &mut [u8]) -> Result<usize, libtoren::wire::DecodeError> {
        for index in index..u32::MAX {
            let Some(id) = self.tfs.and_then(|tfs| id_of(tfs, index)) else {
                break;
            };
            let id = id.as_str();
            // One that is being installed or removed is not there.
            if let Ok(place) = self.find_app(id) {
                let name = self.name_of(id, place.as_str());
                let next = index + 1;
                return encode_app(Some(App { next, id, name }), out);
            }
        }
        encode_app(None, out)
    }

    fn start_for_desktop(
        &mut self,
        apps: &mut Apps,
        id: &str,
        layout: &str,
        windows: Option<OwnedHandle>,
    ) -> Outcome {
        // One may have ended since.
        end(apps);
        let is_running = |app: &Running| app.id.as_str() == id;
        if apps.iter().flatten().any(is_running) {
            return Outcome::Running;
        }
        let Some(place) = apps.iter_mut().find(|app| app.is_none()) else {
            return Outcome::Full;
        };
        let (Some(windows), Some(own_id)) = (windows, Id::new(id)) else {
            return Outcome::Failed;
        };
        let desktop = Desktop {
            windows: windows.handle(),
            layout,
        };
        let (programs, page) = match self.start_without_console(id, desktop) {
            Ok(started) => started,
            Err(Failed::File(protocol::ERR_NOT_FOUND)) => return Outcome::NotInstalled,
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
        });
        Outcome::Started
    }

    fn start_without_console(
        &mut self,
        id: &str,
        desktop: Desktop<'_>,
    ) -> Result<(Programs, OwnedHandle), Failed> {
        let app: Arguments = self.find_app(id)?;
        let mut keyboard = Keyboard::new(self.memory_for_programs())?;
        keyboard.end();
        let programs = self.start_app((id, app.as_str()), "", &keyboard, Some(desktop))?;
        Ok((programs, keyboard.into_page()))
    }
}
