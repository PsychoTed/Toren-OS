// SPDX-License-Identifier: MIT OR Apache-2.0
//! What the Linux programs of one `linux` command share, in a process of its own: this same program, started
//! with the capability `requests` and without the personality for Linux.
//!
//! Each program has the library in its own process and asks here for what is not its own (`link.rs`). The
//! badge of its capability says which process it is, so no program can speak for another. The first program's
//! process belongs to the shell. The others are kept here, and end with this process, which
//! the shell ends after the first program.

use super::bus::AppBus;
use super::host::{FileService, PickKey};
use super::link::{
    ACCESS, CHANGED, DIRECT, DOOR, LAST, LOST, MAP, MAP_REQUEST, MORE, PIECE, RECEIVE_SOCKET,
    REFUSED, REST, ROOM, SEND_SOCKET, SIGNAL, STARTED, THERE, WATCHED, map_request, message,
    number, read,
};
use super::lock::{Lock, new_notification};
use super::memory::Object;
use super::room::Room;
use super::{PID, STACK_SIZE, USER, fail, graphics, heap, open_folders, sound, threads, windows};
use crate::app;
use crate::files::Disk;
use alloc::boxed::Box;
use alloc::collections::BTreeMap;
use alloc::format;
use alloc::string::String;
use alloc::vec::Vec;
use core::convert::Infallible;
use libtoren::startup::Startup;
use libtoren::wire::MAX_MESSAGE;
use libtoren::{
    CAPABILITY_SLOTS, Deadline, Endpoint, Error, Handle, MAX_CAPS, Message, Notification,
    OwnedHandle, clock_get, debug_write, file_time_ns, flags, process_bind, process_kill,
    process_status, random_fill, rights, window,
};
use linux_image::input::{self, Input, KEYS};
use linux_image::places::GRANTS;
use toren_bus::portal::{self, Question, Scheme, Shown};
use toren_linux::shared::{Group, MAX_SENT};
use toren_linux::{Node, Server};
use toren_wayland::Layout;

/// In the notification of [`watch`], beside [`KEYS`] from the shell.
const ENDED: u64 = 4;
/// How long a running app may take until it can be told of a file: it may just have started. In nanoseconds.
const STARTS: u64 = 10_000_000_000;
/// And then to say whether it took it.
const TAKES: u64 = 60_000_000_000;
/// How often to look meanwhile.
const LOOK: u64 = 200_000_000;
/// The longest request: what may wait, and one call with the most that is written at once.
const LONGEST: usize = 128 << 10;

/// What is known of a process.
struct Place {
    /// `None` for the first one, and until the process has started.
    process: Option<OwnedHandle>,
    /// Who starts it.
    parent: u32,
    wake: Notification,
    _wake: Option<OwnedHandle>,
    /// The parts of a request that came so far.
    request: Vec<u8>,
    /// The parts of the answer that it has not fetched, and how many bytes it has.
    answer: Vec<u8>,
    fetched: usize,
    /// For what does not fit in a message, once it asked for it.
    room: Option<Room>,
    /// Of a confined process, once it asked for it.
    doors: Option<Doors>,
}

/// To single files at the file service (`TREE_DOOR`).
struct Doors {
    /// One for each of the programs' folders.
    numbers: Vec<u64>,
    /// The capabilities for them that the process has not fetched yet.
    left: Vec<OwnedHandle>,
    /// What they lead to: whether to read, and whether to write.
    files: BTreeMap<Node, (bool, bool)>,
}

impl Place {
    fn new(wake: Notification, keep: Option<OwnedHandle>, parent: u32) -> Place {
        Place {
            process: None,
            parent,
            wake,
            _wake: keep,
            request: Vec::new(),
            answer: Vec::new(),
            fetched: 0,
            room: None,
            doors: None,
        }
    }
}

/// For the threads of this process: this one, and those that serve windows (`windows.rs`) and sound (`sound.rs`).
pub static SERVICE: Lock<Service> = Lock::empty();

pub struct Service {
    pub group: Group<Disk<FileService>, Object>,
    places: BTreeMap<u32, Place>,
    requests: Endpoint,
    /// Raised for everything that is not a request.
    events: Notification,
    windows: WindowServer,
    sound: SoundServer,
    /// Programs have a graphics card.
    pub has_card: bool,
    /// Of the network, on their way from one program to another.
    sockets: BTreeMap<u64, OwnedHandle>,
    /// Only for an installed app.
    bus: Option<AppBus>,
    /// So is this. Without it the user is not asked for files.
    pub picks: Option<PickKey>,
    /// What the app's folder in the user's Downloads is called, if it has one.
    pub downloads: Option<String>,
    /// What the processes know of who watches files ([`Group::watched`]).
    watched: u64,
    /// A file that the user wants to open with the app, which runs.
    document: Option<Document>,
    /// Of the keyboard, for windows.
    pub layout: Layout,
}

struct Document {
    file: input::Document,
    /// When it is too late.
    until: u64,
    /// The app was told.
    is_sent: bool,
}

/// The thread that shows programs' windows.
enum WindowServer {
    /// There is no desktop.
    None,
    /// The way to ask the compositor for windows. No program has connected yet.
    NotStarted(Endpoint),
    /// What wakes it.
    Runs(Notification),
}

/// The thread that plays programs' sound.
enum SoundServer {
    /// The programs may not play, or there is nothing to play on.
    None,
    /// The way to the sound service. No program has connected yet.
    NotStarted(Endpoint),
    /// What wakes it.
    Runs(Notification),
}

/// What a request is answered with.
struct Answer {
    op: u32,
    len: usize,
    caps: [Option<OwnedHandle>; MAX_CAPS],
}

/// Of this process's capabilities, those that are not for programs' processes and files in memory: up to 4 for each of the
/// desktop's 8 windows, 4 that have to be free to receive a request, 8 for the sound, what the service itself has, and
/// sockets of the network on their way.
const OWN_CAPABILITIES: usize = 56 + MAX_SENT;
/// How long the service waits when it could not receive a request, in nanoseconds.
const AGAIN: u64 = 20_000_000;

/// The process number for a badge, which is never 0.
fn badge(process: u32) -> u64 {
    u64::from(process) + 1
}

pub fn run(startup: &Startup<'_>, requests: Handle) -> ! {
    let mut words = startup.args().split_whitespace();
    let folders = words.next().unwrap_or_default();
    // The keyboard's.
    let layout = words.next().and_then(Layout::from_name).unwrap_or_default();
    // The desktop's.
    let scheme = match words.next() {
        Some("dark") => Scheme::Dark,
        Some("light") => Scheme::Light,
        _ => Scheme::Any,
    };
    let names = ["events", "wake"];
    let [Some(events), Some(wake)] = names.map(|name| startup.capability(name)) else {
        fail("a capability is missing");
    };
    let (requests, events) = (Endpoint(requests), Notification(events));
    let disk = open_folders(folders, GRANTS.map(|name| startup.capability(name)));
    let is_app = !disk.has_one_place();
    let mut group = Group::new(disk, PID, USER);
    group.set_clock(file_time_ns);
    group.set_capabilities(CAPABILITY_SLOTS - OWN_CAPABILITIES);
    if is_app {
        let (name, target) = app::FROM_COMPUTER;
        group.link_from_run(name, target);
    }
    let desktop = startup.capability("windows").map(Endpoint);
    let windows = match desktop.filter(|_| group.serve(Server::Windows).is_ok()) {
        Some(server) => WindowServer::NotStarted(server),
        None => WindowServer::None,
    };
    let sound = startup.capability("sound").map(Endpoint);
    let sound = match sound.filter(|_| group.serve(Server::Sound).is_ok()) {
        Some(service) => SoundServer::NotStarted(service),
        None => SoundServer::None,
    };
    // Without a thread that hears of it, no program would learn that the card has finished.
    let card = startup.capability("graphics").map(Endpoint);
    let card = card.and_then(graphics::Card::new);
    let card = card.filter(|card| card.watch().is_ok());
    let has_card = card.is_some();
    if let Some(card) = card {
        group.set_graphics(Box::new(card));
    }
    let mut random = [0; 16];
    let bus = match is_app && random_fill(&mut random).is_ok() {
        true => AppBus::start(&mut group, random, scheme).ok(),
        false => None,
    };
    // For `/` itself, which is the first place.
    let mut key = PickKey::default();
    let has_key = bus.is_some() && random_fill(&mut key).is_ok();
    let root = group.files().services().next().filter(|_| has_key);
    let picks = root
        .and_then(|root| root.take_picks(&key).ok())
        .map(|()| key);
    let mut service = Service {
        group,
        places: [(0, Place::new(Notification(wake), None, 0))].into(),
        requests,
        events,
        windows,
        sound,
        has_card,
        sockets: BTreeMap::new(),
        bus,
        picks,
        downloads: None,
        watched: 0,
        document: None,
        layout,
    };
    let input = startup.capability("input").filter(|_| is_app);
    let input = input.and_then(|input| {
        let at = window(super::INPUT);
        // SAFETY: nothing else uses this part of the window, and it is never unmapped. The object is as long as a page, which
        // has room for an `Input`, whose fields can all be changed by others.
        unsafe {
            libtoren::mem_map_object(input, at, true).ok()?;
            Some(&*(at as *const Input))
        }
    });
    let mut id = [0; input::NAME];
    let watched = Watched {
        events,
        input,
        desktop,
    };
    if let Some(id) = input.and_then(|input| input.app(&mut id)) {
        service.group.folder_in_run(app::OWN_RUN, id);
    }
    // Before a program runs, which could write another one.
    let downloads = input.and_then(|input| Some(input.downloads(&mut id)?.into()));
    service.downloads = downloads;
    // SAFETY: there is no other thread yet.
    if unsafe { SERVICE.fill(service) }.is_err() {
        fail("the service cannot start");
    }
    // SAFETY: there is no other thread yet, and this one never ends.
    let watching = unsafe {
        let entry = linux_watch_entry as *const () as u64;
        start_thread(2, entry, &raw const watched as u64)
    };
    let (Ok(()), Ok(pause)) = (watching, new_notification()) else {
        fail("the service cannot start");
    };
    loop {
        // It returns only when it could not receive a request: there may be room again later, and those who ask have no
        // other way on.
        let _ = answer_all(requests);
        let now = clock_get().unwrap_or(0);
        let _ = pause.wait(Deadline::At(now.saturating_add(AGAIN)));
    }
}

/// A thread of the service beside the first one, on the stack of the runtime's thread `place`, which has a page without
/// memory below it. The first one has 0, and programs have no threads here.
///
/// # Safety
/// `entry` is a [`libtoren::thread_entry`] for a function that never returns and takes this `arg`, and nothing else has this
/// place.
pub unsafe fn start_thread(place: usize, entry: u64, arg: u64) -> Result<(), Error> {
    let stack = threads::stack(place);
    // SAFETY: from the contract.
    unsafe {
        libtoren::mem_map(stack, STACK_SIZE, heap::MAP_WRITE | heap::MAP_ON_DEMAND)?;
        if let Err(e) = libtoren::thread_create(entry, stack + STACK_SIZE, arg) {
            let _ = libtoren::mem_unmap(stack, STACK_SIZE);
            return Err(e);
        }
    }
    Ok(())
}

libtoren::thread_entry!("linux_watch_entry", watch);

unsafe extern "C" {
    /// [`watch`], from a new thread.
    fn linux_watch_entry();
}

/// Wait for everything that is not a request, so that the first thread can wait for those alone: several programs send
/// thousands in a second.
extern "C" fn watch(watched: u64) -> ! {
    // SAFETY: from `run`, which never returns and does not change it.
    let watched = unsafe { &*(watched as *const Watched) };
    let mut waits = false;
    loop {
        let deadline = match waits {
            true => Deadline::At(clock_get().unwrap_or(0).saturating_add(LOOK)),
            false => Deadline::Never,
        };
        let bits = match watched.events.wait(deadline) {
            Ok(bits) => bits,
            Err(Error::TimedOut) => 0,
            Err(_) => fail("the service cannot wait"),
        };
        // It can have waited for hours.
        let now = clock_get().unwrap_or(0);
        let mut service = SERVICE.take();
        if bits & KEYS != 0 {
            for place in service.places.values() {
                let _ = place.wake.signal(CHANGED);
            }
            if let Some(file) = watched.input.and_then(Input::take_document) {
                service.document = Some(Document {
                    file,
                    until: now.saturating_add(STARTS),
                    is_sent: false,
                });
            }
        }
        if bits & ENDED != 0 {
            service.look_for_ended();
        }
        let is_taken = service.give_document(now);
        waits = service.document.is_some();
        drop(service);
        // The compositor may be asking for something itself.
        if is_taken == Some(false)
            && let Some(desktop) = watched.desktop
        {
            windows::refuse(desktop);
        }
    }
}

/// What the thread [`watch`] gets.
struct Watched {
    events: Notification,
    /// Where the launcher puts the files that a running app is to open. `None`: this is no app.
    input: Option<&'static Input>,
    desktop: Option<Endpoint>,
}

/// Answer requests for ever. Returns why there is not one more.
fn answer_all(requests: Endpoint) -> Result<Infallible, Error> {
    // Not cleared for each request: only what was written for this one is looked at or sent.
    let mut buf = [0; MAX_MESSAGE];
    let mut reply = [0; PIECE];
    loop {
        let mut request = Message::new(&mut buf)?;
        let mut token = requests.recv(&mut request, Deadline::Never)?;
        let mut cap = None;
        for handle in request.caps() {
            cap = Some(OwnedHandle::from_received(handle));
        }
        let process = token.badge().ok().and_then(|b| b.checked_sub(1));
        let process = process.and_then(|p| u32::try_from(p).ok());
        let mut service = SERVICE.take();
        let answer = process
            .and_then(|process| service.answer(process, request.bytes(), cap, &mut reply))
            .unwrap_or_else(|| {
                if let Some(process) = process {
                    let op = read(request.bytes()).map(|(op, _)| op);
                    let _ = debug_write(&format!(
                        "linux: the service refused request {op:?} of program process {process}\n"
                    ));
                    service.refuse(process);
                }
                Answer {
                    op: REFUSED,
                    len: 0,
                    caps: Default::default(),
                }
            });
        if let Ok(mut message) = message(&mut buf, answer.op, &[&reply[..answer.len]]) {
            for cap in answer.caps.iter().flatten() {
                let _ = message.push_cap(cap.handle());
            }
            // Others hear of the change before the program goes on that made it, and could tell them in another way.
            service.wake_others();
            let _ = token.reply(message);
        } else {
            service.wake_others();
        }
    }
}

impl Service {
    /// `None` for something that no runtime does.
    fn answer(
        &mut self,
        process: u32,
        request: &[u8],
        cap: Option<OwnedHandle>,
        reply: &mut [u8; PIECE],
    ) -> Option<Answer> {
        let (op, payload) = read(request)?;
        let place = self.places.get_mut(&process)?;
        let mut answer = Answer {
            op,
            len: 0,
            caps: Default::default(),
        };
        match op {
            MORE | LAST | THERE => {
                if op == THERE {
                    let (len, _) = number(payload)?;
                    place.request.clear();
                    let room = place.room.as_ref()?;
                    room.take(len as usize, &mut place.request)?;
                } else {
                    if place.request.len() + payload.len() > LONGEST {
                        return None;
                    }
                    place.request.extend_from_slice(payload);
                }
                if op != MORE {
                    let request = core::mem::take(&mut place.request);
                    place.answer = self.group.call(process, &request).ok()?;
                    let len = u32::try_from(place.answer.len()).ok()?;
                    let (total, rest) = reply.split_first_chunk_mut()?;
                    *total = len.to_le_bytes();
                    place.fetched = 0;
                    answer.len = total.len() + place.fetch_first(rest);
                    // Before it hears that it has a file, or that another one may have it for itself.
                    self.update_doors(process);
                    self.forget_sockets();
                }
            }
            REST => answer.len = place.fetch(reply),
            ACCESS => {
                let (new, _) = number(payload)?;
                if !self.group.has_made(process, new) || self.places.contains_key(&new) {
                    return None;
                }
                let wake = Notification::create().ok()?;
                let given = rights::SEND | rights::RECEIVE;
                let theirs = wake.handle().derive(given, flags::TRANSFERABLE).ok()?;
                let may = rights::SEND | rights::GRANT;
                let ask = self
                    .requests
                    .mint(may, flags::TRANSFERABLE, badge(new))
                    .ok()?;
                let keep = Notification(wake.handle());
                self.places
                    .insert(new, Place::new(keep, Some(wake), process));
                answer.caps = [Some(ask), Some(theirs), None, None];
            }
            STARTED => {
                let (new, _) = number(payload)?;
                let place = self.starts(process, new)?;
                place.process = cap;
                let handle = place.process.as_ref()?.handle();
                process_bind(handle, Some((self.events, ENDED))).ok()?;
                // It can have ended before that.
                let _ = self.events.signal(ENDED);
            }
            LOST => {
                let (new, _) = number(payload)?;
                self.starts(process, new)?;
                self.ended(new);
            }
            MAP => {
                let request = <&[u8; MAP_REQUEST]>::try_from(payload).ok()?;
                let (file, at, len, writable) = map_request(request);
                // Without the capability the program gets `ENOMEM`.
                let mapped = self.group.map_memory(process, file, at, len, writable);
                if let Ok((start, len, memory)) = mapped
                    && let Ok(memory) = memory.share(writable)
                {
                    reply[..8].copy_from_slice(&start.to_le_bytes());
                    reply[8..16].copy_from_slice(&len.to_le_bytes());
                    answer.len = 16;
                    answer.caps[0] = Some(memory);
                }
            }
            DOOR => {
                self.group.confined_files(process)?;
                if place.doors.is_none() {
                    let disk = self.group.files();
                    let opened: Vec<_> = disk.services().map_while(FileService::door).collect();
                    let is_complete = opened.len() == disk.services().len();
                    let (numbers, mut left): (_, Vec<_>) = opened.into_iter().unzip();
                    if !is_complete {
                        // Those that are there close with the process.
                        left.clear();
                    }
                    place.doors = Some(Doors {
                        numbers,
                        left,
                        files: BTreeMap::new(),
                    });
                    if is_complete {
                        self.update_doors(process);
                    }
                }
                let place = self.places.get_mut(&process)?;
                let left = &mut place.doors.as_mut()?.left;
                let some = left.len().min(MAX_CAPS);
                for (cap, door) in answer.caps.iter_mut().zip(left.drain(..some)) {
                    *cap = Some(door);
                }
            }
            ROOM => {
                // Without the capability the program goes on as before.
                if place.room.is_none()
                    && let Some((room, theirs)) = Room::new()
                {
                    place.room = Some(room);
                    answer.caps[0] = Some(theirs);
                }
            }
            DIRECT => {
                let pipe = u64::from_le_bytes(payload.try_into().ok()?);
                // Without the capabilities the program goes on as before.
                if let Ok((memory, other)) = self.group.join(process, pipe) {
                    let memory = memory.share();
                    // `None` for a pipe that the process has to itself.
                    let other = other.map(|other| {
                        let wake = self.places.get(&other).ok_or(Error::PeerDead)?.wake.0;
                        wake.derive(rights::SEND, flags::TRANSFERABLE)
                    });
                    if let (Ok(memory), Ok(other)) = (memory, other.transpose()) {
                        answer.caps = [Some(memory), other, None, None];
                    }
                }
            }
            SEND_SOCKET => {
                if let (Some(socket), Some(number)) = (cap, self.group.new_sent(process)) {
                    self.sockets.insert(number, socket);
                    reply[..8].copy_from_slice(&number.to_le_bytes());
                    answer.len = 8;
                }
            }
            RECEIVE_SOCKET => {
                let number = u64::from_le_bytes(payload.try_into().ok()?);
                // Without it, the message comes as one that is cut short.
                if self.group.has_sent(process, number) {
                    answer.caps[0] = self.sockets.remove(&number);
                }
            }
            _ => return None,
        }
        Some(answer)
    }

    /// Close those that nobody will receive any more.
    fn forget_sockets(&mut self) {
        for number in self.group.sent_gone() {
            self.sockets.remove(&number);
        }
    }

    /// Let the doors of `process` lead to what it may use now, and to nothing else.
    fn update_doors(&mut self, process: u32) {
        let place = self.places.get_mut(&process);
        let Some(doors) = place.and_then(|place| place.doors.as_mut()) else {
            return;
        };
        let now = self.group.confined_files(process).unwrap_or_default();
        let disk = self.group.files();
        let gone = |file: &Node, _: &mut (bool, bool)| !now.contains_key(file);
        for (file, _) in doors.files.extract_if(.., gone) {
            // This fails only when all files are lost.
            let _ = disk.set_door_file(&doors.numbers, file, false, false);
        }
        for (file, access @ (read, write)) in now {
            if doors.files.get(&file) == Some(&access) {
                continue;
            }
            // If there is no room, the process can still ask this service for it.
            if disk
                .set_door_file(&doors.numbers, file, read, write)
                .is_ok()
            {
                doors.files.insert(file, access);
            }
        }
    }

    /// The place of `new`, which `process` is starting.
    fn starts(&mut self, process: u32, new: u32) -> Option<&mut Place> {
        let place = self.places.get_mut(&new);
        place.filter(|place| place.parent == process && place.process.is_none())
    }

    /// The process has done something that the library never does, so it has to end.
    fn refuse(&mut self, process: u32) {
        let place = self.places.get(&process);
        if let Some(handle) = place.and_then(|place| place.process.as_ref()) {
            let _ = process_kill(handle.handle());
        }
        self.ended(process);
    }

    fn look_for_ended(&mut self) {
        let has_ended = |place: &Place| {
            let process = place.process.as_ref();
            process.is_some_and(|p| !matches!(process_status(p.handle()), Ok(None)))
        };
        let ended = self.places.iter().filter(|(_, place)| has_ended(place));
        for process in ended.map(|(number, _)| *number).collect::<Vec<_>>() {
            self.ended(process);
        }
        self.wake_others();
    }

    /// Give back what the process has, and also a process that it was starting.
    fn ended(&mut self, process: u32) {
        let started =
            |(_, place): &(&u32, &Place)| place.parent == process && place.process.is_none();
        let mut gone: Vec<u32> = self
            .places
            .iter()
            .filter(started)
            .map(|(n, _)| *n)
            .collect();
        gone.retain(|number| *number != 0);
        gone.push(process);
        for process in gone {
            let mut place = self.places.remove(&process);
            if let Some(room) = place.as_mut().and_then(|place| place.room.take()) {
                room.close();
            }
            let doors = place.and_then(|place| place.doors);
            for (place, door) in doors
                .iter()
                .flat_map(|doors| doors.numbers.iter().enumerate())
            {
                let _ = self.group.files().close_door(place, *door);
            }
            self.group.process_ended(process);
            self.forget_sockets();
        }
    }

    /// After every change of what the programs share.
    pub fn wake_others(&mut self) {
        if self.group.has_news(Server::Windows) {
            self.wake_windows();
        }
        if self.group.has_news(Server::Sound) {
            self.wake_sound();
        }
        if let Some(bus) = &mut self.bus {
            bus.serve(&mut self.group);
        }
        if self.bus.as_ref().is_some_and(AppBus::has_question) {
            match self.windows {
                WindowServer::Runs(events) => {
                    let _ = events.signal(windows::PROGRAMS);
                }
                // Without a window of the app there is no dialog.
                _ => {
                    while let Some(question) = self.question() {
                        self.answer_question(question.number, portal::Answer::Failed);
                    }
                    while let Some(shown) = self.shown() {
                        self.has_shown(shown, false);
                    }
                }
            }
        }
        // Those who ask see it in the answer. Others would not tell what they do with their files.
        let watched = self.group.watched();
        if watched != 0 && watched != self.watched {
            for place in self.places.values() {
                let _ = place.wake.signal(WATCHED);
            }
        }
        self.watched = watched;
        for (processes, bits) in [
            (self.group.signalled(), SIGNAL | CHANGED),
            (self.group.woken(), CHANGED),
        ] {
            for place in processes.iter().filter_map(|p| self.places.get(p)) {
                let _ = place.wake.signal(bits);
            }
        }
    }
}

/// Questions for the user, which the window server's thread passes on.
impl Service {
    pub fn question(&mut self) -> Option<Question> {
        self.bus.as_mut()?.question()
    }

    pub fn answer_question(&mut self, question: u32, answer: portal::Answer<'_>) {
        if let Some(bus) = &mut self.bus {
            bus.answer(&mut self.group, question, answer);
        }
    }

    /// Files that a program wants the user to see.
    pub fn shown(&mut self) -> Option<Shown> {
        self.bus.as_mut()?.shown()
    }

    pub fn has_shown(&mut self, shown: Shown, does: bool) {
        if let Some(bus) = &mut self.bus {
            bus.has_shown(&mut self.group, shown, does);
        }
    }
}

impl Service {
    /// Have the app open the file that waits. Returns whether it did, once that is known.
    fn give_document(&mut self, now: u64) -> Option<bool> {
        let document = self.document.as_mut()?;
        let taken = match &mut self.bus {
            Some(bus) if document.is_sent => bus.has_taken(),
            Some(bus) => {
                let id = core::str::from_utf8(document.file.id()).unwrap_or_default();
                if bus.open_file(&mut self.group, id, document.file.path()) {
                    document.is_sent = true;
                    document.until = now.saturating_add(TAKES);
                }
                None
            }
            None => Some(false),
        };
        let taken = taken.or((now >= document.until).then_some(false));
        if taken.is_some() {
            self.document = None;
        }
        self.wake_others();
        taken
    }

    fn wake_windows(&mut self) {
        if let WindowServer::NotStarted(server) = self.windows {
            match windows::start(server) {
                Ok(events) => self.windows = WindowServer::Runs(events),
                // The program waits. The next change tries again.
                Err(e) => {
                    let _ = debug_write(&format!("linux: no window server ({e:?})\n"));
                }
            }
        }
        if let WindowServer::Runs(events) = self.windows {
            let _ = events.signal(windows::PROGRAMS);
        }
    }

    fn wake_sound(&mut self) {
        if let SoundServer::NotStarted(service) = self.sound {
            match sound::start(service) {
                Ok(events) => self.sound = SoundServer::Runs(events),
                // The program waits. The next change tries again.
                Err(e) => {
                    let _ = debug_write(&format!("linux: no sound server ({e:?})\n"));
                }
            }
        }
        if let SoundServer::Runs(events) = self.sound {
            let _ = events.signal(sound::PROGRAMS);
        }
    }
}

impl Place {
    /// The start of the answer, or nothing if all of it is in the process's memory for that.
    fn fetch_first(&mut self, to: &mut [u8]) -> usize {
        if self.answer.len() > to.len()
            && let Some(room) = &mut self.room
            && room.put(&self.answer)
        {
            self.answer = Vec::new();
            return 0;
        }
        self.fetch(to)
    }

    /// The next part of the answer. Returns how long it is.
    fn fetch(&mut self, to: &mut [u8]) -> usize {
        let rest = self.answer.get(self.fetched..).unwrap_or_default();
        let len = rest.len().min(to.len());
        to[..len].copy_from_slice(&rest[..len]);
        self.fetched += len;
        if self.fetched == self.answer.len() {
            (self.answer, self.fetched) = (Vec::new(), 0);
        }
        len
    }
}
