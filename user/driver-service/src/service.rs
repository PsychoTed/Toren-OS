// SPDX-License-Identifier: MIT OR Apache-2.0
//! The first thread answers from the [`Board`]. The second finds out which packages this computer needs, fetches what is not on the
//! disk and has them started, and writes on the board how far it is.
//!
//! Each package is started at most once by itself while the computer is on, and not at all when the computer stopped the last time
//! that it was started: the user decides then ([`Request::Again`]).

use crate::disk::Folder;
use crate::lock::Lock;
use crate::needed::{Needed, Said, needed, package};
use crate::store::Trial;
use crate::{files, store};
use alloc::format;
use alloc::string::String;
use alloc::vec::Vec;
use core::sync::atomic::{AtomicBool, AtomicU32, AtomicU64, Ordering};
use libtoren::startup::Startup;
use libtoren::wire::HEADER_SIZE;
use libtoren::{
    Deadline, Endpoint, Error as SystemError, Handle, Message, Notification, OwnedHandle,
    PackageState, ReplyToken, clock_get, debug_write, mem_create, mem_map_object, mem_unmap,
    window,
};
use sha2::{Digest, Sha384};
use toren_drivers::{FILES, Package};
use toren_gui_proto::drivers::{Allowed, Kind, MAX_ENCODED, Request, State, Work, why};
use toren_net::protocol::{self, ERR_OFFLINE, ONLINE, STATUS_BYTES, Status};
use toren_net::web::Page;
use toren_packages::{Disk, Error, Node};

/// The folder, whose parent is not there on a disk that nothing was ever written on.
const FOLDERS: [&[u8]; 2] = [b"/system", b"/system/drivers"];

/// The files of all releases.
const RELEASES: &str = if cfg!(feature = "test-service") {
    // Nobody's address, which counts as the internet.
    "http://192.0.2.7/releases/"
} else {
    "https://github.com/PsychoTed/Toren-OS/releases/download/"
};

const SECOND: u64 = 1_000_000_000;
/// Between two attempts: at first, and at most. There may be no network yet, or for a long time.
const PAUSE: u64 = 15 * SECOND;
const PAUSE_MAX: u64 = 3600 * SECOND;
/// The same without a network, which costs nothing to find out.
const OFFLINE_MAX: u64 = 120 * SECOND;
/// A computer that still runs so long after a driver was started was not stopped by it.
const SURVIVED: u64 = 20 * SECOND;
/// So long the desktop shows that a driver is fetched, and where to turn it off. Nothing is fetched meanwhile.
const TOLD: u64 = 20 * SECOND;
/// So much stays free on the disk.
const SPARE: u64 = 64 << 20;
const MB: u64 = 1_000_000;

/// What the kernel says about a package can have a line for each device. The longest list so far has 20 KB.
const TEXT: usize = 256 << 10;

/// The second thread's stack: TLS needs more than the 16 KiB of the first one.
const STACK_BASE: u64 = 0x1000_1000;
const STACK_SIZE: u64 = 1024 * 1024;
/// Where the files of a package are in memory, each with room for the longest.
const FILE_AT: u64 = 0x40_0000_0000;
const FILE_STEP: u64 = 1 << 30;

type Result<T> = core::result::Result<T, Trouble>;

/// Why a package does not run.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
enum Trouble {
    /// One of [`why`]. It gets better by itself, perhaps.
    Waits(u32),
    /// Only the user can change that: the driver may not be fetched, or has failed.
    Ends(Work, u32),
    /// The desktop has to tell the user first, and has not asked yet, or does so until then.
    Untold(Option<u64>),
}

impl From<Error> for Trouble {
    fn from(error: Error) -> Self {
        Trouble::Waits(match error {
            Error::Disk(code) => why::DISK | code.min(!why::KIND),
            Error::NoMemory => why::NO_MEMORY,
            // Nothing that is used here answers with another one.
            _ => why::DISK,
        })
    }
}

impl Trouble {
    fn rank(self) -> u8 {
        match self {
            Trouble::Ends(..) => 0,
            Trouble::Untold(_) => 1,
            Trouble::Waits(_) => 2,
        }
    }
}

struct Board {
    allowed: Allowed,
    kind: Kind,
    work: Work,
    trouble: u32,
    done: u64,
    of: u64,
    name: String,
    /// The number of the package that this is about.
    index: u64,
    /// The user wants what failed to be tried again.
    again: bool,
    /// The desktop waits for news.
    news: Option<ReplyToken>,
    /// The user has had time to read them then.
    told: Option<u64>,
}

static BOARD: Lock<Board> = Lock::new(Board {
    allowed: Allowed::Unknown,
    kind: Kind::Other,
    work: Work::Waits,
    trouble: 0,
    done: 0,
    of: 0,
    name: String::new(),
    index: 0,
    again: false,
    news: None,
    told: None,
});
/// The user wants no more of what is being fetched.
static STOP: AtomicBool = AtomicBool::new(false);
static WAKE: AtomicU32 = AtomicU32::new(0);
static NET: AtomicU32 = AtomicU32::new(0);
static FILES_WAY: AtomicU32 = AtomicU32::new(0);
static STARTER: AtomicU32 = AtomicU32::new(0);
/// The way to the folder, when the second thread has it, and its number.
static FOLDER: AtomicU32 = AtomicU32::new(0);
static ROOT: AtomicU64 = AtomicU64::new(0);

libtoren::entry!(run);

fn run(start: Startup<'_>) -> u32 {
    let (Some(requests), Some(starter), Some(way)) = (
        start.capability("drivers"),
        start.capability("driver-packages"),
        start.capability("tfs"),
    ) else {
        return 1;
    };
    let Ok(wake) = Notification::create() else {
        return 1;
    };
    STARTER.store(starter.raw(), Ordering::Release);
    FILES_WAY.store(way.raw(), Ordering::Release);
    NET.store(
        start.capability("net").map_or(0, Handle::raw),
        Ordering::Release,
    );
    WAKE.store(wake.handle().raw(), Ordering::Release);
    if crate::heap::init().is_err() || start_worker().is_err() {
        return 1;
    }
    let ended = answer(Endpoint(requests));
    u32::from(ended != SystemError::PeerDead)
}

fn start_worker() -> core::result::Result<(), SystemError> {
    let base = window(STACK_BASE);
    let flags = crate::heap::MAP_WRITE | crate::heap::MAP_ON_DEMAND;
    // SAFETY: the range from `base` is reserved for the stack of this one thread.
    unsafe {
        libtoren::mem_map(base, STACK_SIZE, flags)?;
        let entry = drivers_worker as *const () as u64;
        libtoren::thread_create(entry, base + STACK_SIZE, 0)?;
    }
    Ok(())
}

libtoren::thread_entry!("drivers_worker", worker_main);
unsafe extern "C" {
    fn drivers_worker();
}

extern "C" fn worker_main(_: u64) -> ! {
    work()
}

fn handle(raw: &AtomicU32) -> Option<Handle> {
    Handle::from_raw(raw.load(Ordering::Acquire)).ok()
}

fn wake() {
    let _ = handle(&WAKE).map(|wake| Notification(wake).signal(1));
}

/// For whoever looks into it. It names nothing of the user's.
fn say(text: &str) {
    let _ = debug_write(&format!("drivers: {text}\n"));
}

/// Answers until there is nobody left who could ask.
fn answer(requests: Endpoint) -> SystemError {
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
        let request = Request::decode(message.bytes());
        let len = match request {
            Ok(Request::State) => {
                see_failure();
                BOARD.with(|board| board.state().encode(&mut out))
            }
            Ok(request @ Request::Fetch(on)) => request.encode_yes(choose(on), &mut out),
            Ok(request @ Request::Again) => request.encode_yes(again(), &mut out),
            Ok(Request::News) => {
                // An older question of a desktop that asks twice ends here, with an empty answer.
                let old = BOARD.with(|board| board.news.replace(token));
                wake();
                let Some(old) = old else { continue };
                token = old;
                Ok(0)
            }
            // Not a request: an empty answer.
            Err(_) => Ok(0),
        };
        let len = len.ok().filter(|len| *len <= token.capacity());
        reply(&mut token, &mut out, len.unwrap_or(0));
    }
}

fn reply(token: &mut ReplyToken, out: &mut [u8], len: usize) {
    if let Ok(mut answer) = Message::new(out)
        && answer.set_len(len).is_ok()
    {
        // Somebody who is gone does not stop the service: the next `recv` does.
        let _ = token.reply(answer);
    }
}

/// The guest of a package can have failed since it was started.
fn see_failure() {
    let index = BOARD.with(|board| (board.work == Work::Runs).then_some(board.index));
    if let Some(index) = index
        && let Ok(Some((PackageState::Failed, _))) = query(index)
    {
        BOARD.with(|board| board.work = Work::Failed);
    }
}

/// Keeps the user's choice. Whether it could be kept.
fn choose(fetch: bool) -> bool {
    let kept = store::decide(folder().as_mut(), fetch, |fetch| {
        STOP.store(!fetch, Ordering::Release);
        BOARD.with(|board| board.allowed = if fetch { Allowed::Yes } else { Allowed::No });
    });
    wake();
    kept
}

fn again() -> bool {
    let yes = BOARD.with(|board| {
        let waits = matches!(board.work, Work::Waits | Work::Failed);
        board.again |= waits;
        waits
    });
    if yes {
        wake();
    }
    yes
}

impl Board {
    fn state(&self) -> State<'_> {
        State {
            allowed: self.allowed,
            kind: self.kind,
            work: self.work,
            trouble: self.trouble,
            done: self.done,
            of: self.of,
            name: &self.name,
        }
    }

    fn is_at(&mut self, work: Work, of: u64) {
        (self.work, self.trouble, self.done, self.of) = (work, 0, 0, of);
    }
}

/// The folder, if the second thread has it.
fn folder() -> Option<Folder<files::Service>> {
    let way = files::Service::new(Endpoint(handle(&FOLDER)?));
    Some(Folder::new(way, ROOT.load(Ordering::Acquire)))
}

/// What the kernel says about a package now.
fn query(index: u64) -> Said {
    let mut text = Vec::new();
    text.try_reserve_exact(TEXT)
        .map_err(|_| SystemError::NoMemory)?;
    text.resize(TEXT, 0);
    let starter = handle(&STARTER).ok_or(SystemError::InvalidHandle)?;
    let Some((state, len)) = libtoren::driver_package(starter, index, &mut text)? else {
        return Ok(None);
    };
    text.truncate(len);
    Ok(Some((state, text)))
}

/// The system's list could not be read.
fn no_list(error: SystemError) -> Trouble {
    Trouble::Waits(match error {
        SystemError::NoMemory => why::NO_MEMORY,
        _ => why::CONTENT,
    })
}

/// What the second thread remembers.
struct Worker {
    /// Empty: not known yet.
    needed: Vec<Needed>,
    trial: Trial,
}

/// The second thread.
fn work() -> ! {
    let mut worker = Worker {
        needed: Vec::new(),
        trial: Trial::default(),
    };
    let mut pause = PAUSE;
    let mut next = Some(0);
    let is_due = |at: Option<u64>| at.is_some_and(|at| clock_get().is_ok_and(|now| now >= at));
    loop {
        if is_due(worker.trial.until()) {
            if !folder().is_some_and(|mut disk| worker.trial.end(&mut disk).is_ok()) {
                // Its line has to go, or the next start blames that driver.
                worker
                    .trial
                    .set_until(clock_get().unwrap_or(0).saturating_add(SURVIVED));
            }
            // Another package may have waited for that.
            next = Some(0);
        }
        if is_due(next) {
            let disk = worker.begin();
            let result = disk.and_then(|mut disk| worker.all(&mut disk));
            let (work, trouble) = match result {
                Ok(()) => (Work::Runs, 0),
                Err(Trouble::Waits(why)) => (Work::Waits, why),
                Err(Trouble::Ends(work, why)) => (work, why),
                Err(Trouble::Untold(_)) => (Work::Waits, 0),
            };
            BOARD.with(|board| {
                board.is_at(work, 0);
                board.trouble = trouble;
            });
            next = None;
            if matches!(result, Err(Trouble::Waits(_))) {
                let most = if trouble == why::OFFLINE {
                    OFFLINE_MAX
                } else {
                    PAUSE_MAX
                };
                pause = pause.min(most);
                next = clock_get().ok().map(|now| now.saturating_add(pause));
                pause = pause.saturating_mul(2);
            } else if let Err(Trouble::Untold(until)) = result {
                next = until;
            }
        }
        let Some(wake) = handle(&WAKE) else {
            libtoren::exit(1)
        };
        let until = [next, worker.trial.until()].into_iter().flatten().min();
        match Notification(wake).wait(until.map_or(Deadline::Never, Deadline::At)) {
            Ok(_) => (pause, next) = (PAUSE, Some(0)),
            Err(SystemError::TimedOut) => {}
            Err(_) => libtoren::exit(1),
        }
    }
}

impl Worker {
    /// The folder, and what the user wants. The first time also which packages stopped the computer, if any did.
    fn begin(&mut self) -> Result<Folder<files::Service>> {
        if let Some(disk) = folder() {
            return Ok(disk);
        }
        let way = Endpoint(handle(&FILES_WAY).ok_or(Trouble::Waits(why::DISK))?);
        let (own, root) = files::take(way, &FOLDERS)?;
        let mut disk = Folder::new(files::Service::new(Endpoint(own.handle())), root);
        let choice = store::choice(&mut disk)?;
        self.trial = Trial::read(&mut disk)?;
        BOARD.with(|board| {
            // What the user has said meanwhile goes first.
            if board.allowed == Allowed::Unknown {
                board.allowed = match choice {
                    None => Allowed::Unasked,
                    Some(true) => Allowed::Yes,
                    Some(false) => Allowed::No,
                };
            }
        });
        ROOT.store(root, Ordering::Release);
        // For as long as the service runs: nobody else has the folder.
        FOLDER.store(own.handle().raw(), Ordering::Release);
        core::mem::forget(own);
        Ok(disk)
    }

    /// Has every package run that is needed here. What is wrong with one does not stop the others; what may get better by itself is
    /// said first, since the service comes back for that.
    fn all(&mut self, disk: &mut Folder<files::Service>) -> Result<()> {
        if self.needed.is_empty() {
            self.needed = needed(query).map_err(no_list)?;
        }
        // The user wants to try again also what has failed.
        let again = BOARD.with(|board| core::mem::take(&mut board.again));
        let mut wrong: Option<(usize, Trouble)> = None;
        for place in 0..self.needed.len() {
            about(&self.needed[place]);
            let Err(trouble) = self.one(disk, place, again) else {
                continue;
            };
            if wrong.is_none_or(|(_, before)| trouble.rank() > before.rank()) {
                wrong = Some((place, trouble));
            }
        }
        if let Some((place, trouble)) = wrong {
            about(&self.needed[place]);
            return Err(trouble);
        }
        let names: Vec<&str> = self.needed.iter().map(|one| one.name.as_str()).collect();
        store::settle(disk, &names)?;
        Ok(())
    }

    fn one(&mut self, disk: &mut Folder<files::Service>, place: usize, again: bool) -> Result<()> {
        let one = &mut self.needed[place];
        let said = query(one.index).map_err(no_list)?;
        let (state, text) = said.ok_or(Trouble::Waits(why::CONTENT))?;
        let package = package(&text).ok_or(Trouble::Waits(why::CONTENT))?;
        match state {
            PackageState::Runs => {
                let until = clock_get().unwrap_or(0).saturating_add(SURVIVED);
                self.trial.runs(package.name, until);
                return Ok(());
            }
            PackageState::Starts => return Err(Trouble::Waits(0)),
            PackageState::NotNeeded => return Ok(()),
            PackageState::Failed if !again => return Err(Trouble::Ends(Work::Failed, 0)),
            PackageState::Failed | PackageState::CanStart => {}
        }
        if again {
            self.trial.again();
            one.refused = false;
        } else if self.trial.is_blocked(package.name) {
            return Err(Trouble::Ends(Work::Failed, why::STOPPED));
        } else if one.refused {
            return Err(Trouble::Ends(Work::Failed, why::DEVICE));
        }
        let files = bring(disk, &package)?;
        let until = clock_get().unwrap_or(0).saturating_add(SURVIVED);
        if !self.trial.begin(disk, package.name, until)? {
            return Err(Trouble::Waits(0));
        }
        BOARD.with(|board| board.is_at(Work::Starts, 0));
        let starter = handle(&STARTER).ok_or(Trouble::Waits(0))?;
        let handles = [files[0].object.handle(), files[1].object.handle()];
        let started = libtoren::driver_package_start(starter, one.index, handles);
        drop(files);
        match started {
            Ok(()) => {
                say(&format!("{} runs", package.name));
                let until = clock_get().unwrap_or(0).saturating_add(SURVIVED);
                self.trial.set_until(until);
            }
            Err(error) => {
                // The computer goes on, and nothing runs that could stop it. After an error: again when its time is over.
                let _ = self.trial.refused(disk);
                say(&format!("{} was not started: {error:?}", package.name));
                return Err(match error {
                    SystemError::NoMemory => Trouble::Waits(why::NO_MEMORY),
                    SystemError::WouldBlock => Trouble::Waits(0),
                    SystemError::InvalidArgument => Trouble::Waits(why::CONTENT),
                    // The device cannot be lent. `hwinfo` says why.
                    _ => {
                        one.refused = true;
                        Trouble::Ends(Work::Failed, why::DEVICE)
                    }
                });
            }
        }
        Ok(())
    }
}

/// What the board says from now on is about this package.
fn about(one: &Needed) {
    BOARD.with(|board| {
        if board.index != one.index || board.name.is_empty() {
            (board.index, board.kind) = (one.index, one.kind);
            board.name.clone_from(&one.name);
        }
    });
}

/// A file in memory.
struct Loaded {
    object: OwnedHandle,
    at: u64,
    bytes: u64,
    len: usize,
    hash: Sha384,
}

impl Loaded {
    fn new(place: usize, length: u64) -> Result<Self> {
        let pages = length.div_ceil(4096);
        let object = mem_create(pages).map_err(|_| Trouble::Waits(why::NO_MEMORY))?;
        let at = window(FILE_AT + place as u64 * FILE_STEP);
        // SAFETY: the place is reserved for the file with this number, and there is one at a time.
        unsafe { mem_map_object(object.handle(), at, true) }
            .map_err(|_| Trouble::Waits(why::NO_MEMORY))?;
        Ok(Loaded {
            object,
            at,
            bytes: length,
            len: 0,
            hash: Sha384::new(),
        })
    }

    fn all(&mut self) -> &mut [u8] {
        // SAFETY: mapped in `new`, writable and longer than this, and nobody else has the object yet.
        unsafe { core::slice::from_raw_parts_mut(self.at as *mut u8, self.bytes as usize) }
    }

    /// `false`: that is more than the file has.
    fn push(&mut self, piece: &[u8]) -> bool {
        let at = self.len;
        let Some(place) = self.all().get_mut(at..at + piece.len()) else {
            return false;
        };
        place.copy_from_slice(piece);
        self.hash.update(piece);
        self.len += piece.len();
        true
    }

    fn is(&self, sha384: &[u8; 48]) -> bool {
        self.len as u64 == self.bytes && self.hash.clone().finalize()[..] == sha384[..]
    }
}

impl Drop for Loaded {
    fn drop(&mut self) {
        // SAFETY: mapped in `new`, and there are no references.
        let _ = unsafe { mem_unmap(self.at, self.bytes.next_multiple_of(4096)) };
    }
}

/// The files of a package, from the disk or from our releases.
fn bring(disk: &mut Folder<files::Service>, package: &Package<'_>) -> Result<[Loaded; FILES]> {
    let mut found = [None, None];
    for (place, file) in package.files().enumerate() {
        if let Some(node) = store::find(disk, package.name, file.what)? {
            // One that cannot be read is fetched again, like one that is wrong.
            found[place] = match load(disk, node, place, file.length, &file.sha384) {
                Err(Trouble::Waits(why)) if why & why::KIND == why::DISK => None,
                loaded => loaded?,
            };
        }
    }
    let missing = package.files().zip(&found);
    let missing = missing.filter(|(_, found)| found.is_none());
    let missing: u64 = missing.map(|(file, _)| file.length).sum();
    if missing > 0 {
        // First of all: without a disk the files are in memory, and there is no point in fetching or in saying so.
        let free = disk.free()?;
        let short = missing.saturating_add(SPARE).saturating_sub(free);
        if short > 0 {
            let short = u32::try_from(short.div_ceil(MB)).unwrap_or(u32::MAX);
            return Err(Trouble::Waits(why::NO_SPACE | short.min(!why::KIND)));
        }
        is_online()?;
        may_fetch()?;
        say(&format!("fetches {}", package.name));
        BOARD.with(|board| board.is_at(Work::Fetches, missing));
        for (place, file) in package.files().enumerate() {
            if found[place].is_some() {
                continue;
            }
            let address = format!("{RELEASES}{}/{}", package.name, file.name);
            let mut loaded = Loaded::new(place, file.length)?;
            fetch(&address, &mut loaded)?;
            if !loaded.is(&file.sha384) {
                say(&format!("{} is not what the system lists", file.name));
                return Err(Trouble::Waits(why::CONTENT));
            }
            store::keep(disk, package.name, file.what, loaded.all())?;
            found[place] = Some(loaded);
        }
    }
    match found {
        [Some(linux), Some(ramdisk)] => Ok([linux, ramdisk]),
        // The kernel refuses a list without them.
        _ => Err(Trouble::Waits(why::CONTENT)),
    }
}

/// A file on the disk, if it is the right one.
fn load(
    disk: &mut Folder<files::Service>,
    node: Node,
    place: usize,
    length: u64,
    sha384: &[u8; 48],
) -> Result<Option<Loaded>> {
    let mut loaded = Loaded::new(place, length)?;
    let mut fits = true;
    disk.read_pieces(node, &mut |piece| {
        fits &= loaded.push(piece);
        if fits { Ok(()) } else { Err(Error::Stopped) }
    })
    .or_else(|error| match error {
        Error::Stopped => Ok(()),
        error => Err(error),
    })?;
    Ok((fits && loaded.is(sha384)).then_some(loaded))
}

/// Without a network there is nothing to tell the user yet.
fn is_online() -> Result<()> {
    let offline = Trouble::Waits(why::OFFLINE);
    let net = Endpoint(handle(&NET).ok_or(offline)?);
    let (mut reply, mut buffer) = ([0; STATUS_BYTES], [0; HEADER_SIZE + STATUS_BYTES]);
    let status = (protocol::PROTOCOL, protocol::VERSION, protocol::STATUS);
    toren_net::call(net, status, &[], &mut reply, &mut buffer)
        .ok()
        .and_then(|_| Status::decode(&reply))
        .filter(|status| status.state == ONLINE)
        .map(|_| ())
        .ok_or(offline)
}

/// Whether the service may fetch now. If nobody was asked, the desktop tells the user first.
fn may_fetch() -> Result<()> {
    let now = clock_get().unwrap_or(0);
    let (allowed, told, news) = BOARD.with(|board| {
        let news = match board.allowed {
            Allowed::Unasked if board.told.is_none() => board.news.take(),
            _ => None,
        };
        if news.is_some() {
            board.told = Some(now.saturating_add(TOLD));
        }
        (board.allowed, board.told, news)
    });
    if let Some(mut news) = news {
        let mut out = [0; MAX_ENCODED];
        let len = Request::News.encode(&mut out).unwrap_or(0);
        reply(&mut news, &mut out, len);
    }
    match allowed {
        Allowed::No => Err(Trouble::Ends(Work::Off, 0)),
        Allowed::Unasked if told.is_none_or(|until| now < until) => Err(Trouble::Untold(told)),
        Allowed::Unknown => Err(Trouble::Waits(why::DISK)),
        Allowed::Unasked | Allowed::Yes => Ok(()),
    }
}

/// GitHub keeps the files of its releases in another place, and sends everybody on there.
fn is_ours(page: &Page<'_>) -> bool {
    let known = page.host == "github.com" || page.host.ends_with(".githubusercontent.com");
    known || (cfg!(feature = "test-service") && page.host == "192.0.2.7")
}

fn fetch(address: &str, to: &mut Loaded) -> Result<()> {
    let server = |code: u32| {
        Trouble::Waits(match code {
            ERR_OFFLINE => why::OFFLINE,
            code => why::SERVER | code.min(!why::KIND),
        })
    };
    let net = Endpoint(handle(&NET).ok_or(server(ERR_OFFLINE))?);
    let most = to.bytes;
    let mut keep = |piece: &[u8]| {
        if STOP.load(Ordering::Acquire) {
            return Err(Trouble::Ends(Work::Off, 0));
        }
        if !to.push(piece) {
            return Err(Trouble::Waits(why::CONTENT));
        }
        BOARD.with(|board| board.done = board.done.saturating_add(piece.len() as u64));
        Ok(())
    };
    toren_web::get_moved(net, address, is_ours, most, &mut keep).map_err(server)?
}
