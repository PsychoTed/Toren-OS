// SPDX-License-Identifier: MIT OR Apache-2.0
//! The thread that plays: it reads the file, decodes it and keeps the sound service a sixth of a second ahead, whatever
//! the window does.

use crate::player::{Order, Phase, State, Trouble};
use alloc::boxed::Box;
use alloc::vec;
use alloc::vec::Vec;
use core::ptr::null_mut;
use core::sync::atomic::{AtomicPtr, Ordering};
use libtoren::{Deadline, Endpoint, Error, Handle, Notification, clock_get};
use toren_audio::{RATE, ReadError, Refused, Source, Track};
use toren_fs::FileHandle;
use toren_sound::{Frame, Stream};

/// Between the settings watcher's stack (0x2302_1000) and the powerbox's (0x2401_0000), with unmapped guard pages around it.
const STACK: u64 = 0x2310_1000;
const STACK_BYTES: u64 = 256 * 1024;
const MAP_WRITE: u64 = 1;
/// What the stream shares with the service, 64 KiB each.
const WINDOWS: [u64; 2] = [0x2320_0000, 0x2321_0000];
/// Frames that are decoded at a time.
const PART: usize = 1024;
const MS: u64 = 1_000_000;
/// The longest that an order waits, should the service say nothing.
const NAP_NS: u64 = 50 * MS;
/// The position is told so often.
const TELL: u64 = RATE as u64 / 20;
/// So long nothing may move before we ask whether there is still something to play on.
const STUCK_NS: u64 = 2000 * MS;
/// The service is started again when it ends. So often we try to go on, and so long we wait in between.
const TRIES: u32 = 10;
const RETRY_NS: u64 = 300 * MS;

struct Shared {
    /// The last order and the last state that the other side has not taken yet: a `Box` each, taken with a swap.
    order: AtomicPtr<Order>,
    state: AtomicPtr<State>,
    wake: Notification,
    service: Option<Endpoint>,
}

/// `None` without memory for the thread.
pub struct Deck(Option<&'static Shared>);

/// Starts the thread. Called once.
pub fn start(service: Option<Endpoint>) -> Deck {
    Deck(thread(service))
}

fn thread(service: Option<Endpoint>) -> Option<&'static Shared> {
    let wake = Notification::create().ok()?;
    let stack = libtoren::window(STACK);
    // SAFETY: nothing else uses these addresses, and this runs once.
    unsafe { libtoren::mem_map(stack, STACK_BYTES, MAP_WRITE).ok()? };
    // For as long as the app runs, as the thread.
    let shared: &'static Shared = Box::leak(Box::new(Shared {
        order: AtomicPtr::new(null_mut()),
        state: AtomicPtr::new(null_mut()),
        wake: Notification(wake.handle()),
        service,
    }));
    core::mem::forget(wake);
    // SAFETY: a mapped stack for the one thread started on it. The trampoline follows the native entry convention, and its
    // argument lives for good.
    unsafe {
        let entry = music_deck_entry as *const () as u64;
        let argument = core::ptr::from_ref(shared) as u64;
        libtoren::thread_create(entry, stack + STACK_BYTES, argument).ok()?;
    }
    Some(shared)
}

/// What the other side has put there, if anything.
fn take<T>(from: &AtomicPtr<T>) -> Option<Box<T>> {
    let taken = from.swap(null_mut(), Ordering::AcqRel);
    // SAFETY: only `put` fills it, with `Box::into_raw`, and the swap gives each pointer to one thread.
    (!taken.is_null()).then(|| unsafe { Box::from_raw(taken) })
}

/// Instead of what was there, which nobody has taken.
fn put<T>(to: &AtomicPtr<T>, value: T) {
    let old = to.swap(Box::into_raw(Box::new(value)), Ordering::AcqRel);
    if !old.is_null() {
        // SAFETY: as in `take`.
        drop(unsafe { Box::from_raw(old) });
    }
}

impl crate::player::Deck for Deck {
    fn order(&mut self, order: Order) {
        if let Some(shared) = self.0 {
            // Only this thread puts orders there, so none can come in between.
            let order = match take(&shared.order) {
                Some(earlier) => order.after(*earlier),
                None => order,
            };
            put(&shared.order, order);
            let _ = shared.wake.signal(1);
        }
    }

    fn state(&mut self) -> Option<State> {
        take(&self.0?.state).map(|state| *state)
    }
}

libtoren::thread_entry!("music_deck_entry", deck_main);

unsafe extern "C" {
    fn music_deck_entry();
}

/// The picked file. The app holds nothing else of it.
struct File {
    handle: FileHandle,
    size: u64,
}

impl Source for File {
    fn size(&self) -> u64 {
        self.size
    }

    fn read_at(&mut self, offset: u64, buf: &mut [u8]) -> Result<usize, ReadError> {
        self.handle
            .read_at(offset, buf)
            .map(|(count, _)| count)
            .map_err(|_| ReadError)
    }
}

struct Playing {
    service: Option<Endpoint>,
    order: u32,
    phase: Phase,
    track: Option<Track>,
    stream: Option<Stream>,
    /// Decoded, and not with the service yet: `part[sent..filled]`.
    part: Vec<Frame>,
    sent: usize,
    filled: usize,
    /// The track gives no more.
    over: bool,
    /// When something moved last, and what the service had then.
    moved: u64,
    queued: u32,
    tries: u32,
}

extern "C" fn deck_main(shared: u64) -> ! {
    // SAFETY: `thread` started this thread with a `Shared` that lives for good.
    let shared = unsafe { &*(shared as *const Shared) };
    let mut playing = Playing {
        service: shared.service,
        order: 0,
        phase: Phase::Paused,
        track: None,
        stream: None,
        part: vec![[0; 2]; PART],
        sent: 0,
        filled: 0,
        over: false,
        moved: 0,
        queued: 0,
        tries: 0,
    };
    let mut told = None;
    loop {
        if let Some(order) = take(&shared.order) {
            playing.obey(*order);
        }
        if playing.phase == Phase::Playing {
            playing.go_on();
        }
        let now = (playing.order, playing.phase, playing.position());
        let news = told.is_none_or(|(order, phase, position)| {
            (order, phase) != (now.0, now.1) || now.2.abs_diff(position) >= TELL
        });
        if news {
            told = Some(now);
            let length = playing.track.as_ref().map_or(0, |t| t.length().frames);
            put(
                &shared.state,
                State {
                    order: now.0,
                    phase: now.1,
                    position: now.2,
                    length,
                },
            );
        }
        // While it plays, `go_on` sleeps.
        if playing.phase != Phase::Playing && shared.wake.wait(Deadline::Never).is_err() {
            libtoren::thread_exit()
        }
    }
}

impl Playing {
    fn obey(&mut self, order: Order) {
        self.order = order.number;
        if let Some(song) = order.song {
            self.silence(0);
            // The old one goes first, with its access to the file.
            self.track = None;
            match open(&song) {
                Ok(track) => self.track = Some(track),
                Err(why) => {
                    self.phase = Phase::Failed(why);
                    return;
                }
            }
        }
        if self.track.is_none() {
            return;
        }
        // What is with the service is cut off, so that a pause is heard at once.
        let position = order.seek.unwrap_or_else(|| self.position());
        self.silence(position);
        self.tries = 0;
        self.phase = if order.playing {
            Phase::Playing
        } else {
            Phase::Paused
        };
    }

    /// The frame that is heard now, or nearly: up to 60 ms are on their way to the loudspeaker.
    fn position(&self) -> u64 {
        let given = self.track.as_ref().map_or(0, Track::position);
        let waiting = (self.filled - self.sent) as u64 + u64::from(self.queued);
        given.saturating_sub(waiting)
    }

    /// Stops, and goes on at `frame` the next time.
    fn silence(&mut self, frame: u64) {
        self.stream = None;
        (self.sent, self.filled, self.queued, self.over) = (0, 0, 0, false);
        if let Some(track) = &mut self.track
            && track.seek(frame).is_err()
        {
            self.phase = Phase::Failed(Trouble::NotRead);
        }
    }

    fn fail(&mut self, why: Trouble) {
        let position = self.position();
        self.silence(position);
        self.phase = Phase::Failed(why);
    }

    /// Gives the service all that it takes, and sleeps until it takes more.
    fn go_on(&mut self) {
        match self.feed() {
            Ok(()) => {}
            Err(Halt::Trouble(why)) => self.fail(why),
            Err(Halt::Service) if self.tries < TRIES => {
                self.tries += 1;
                let position = self.position();
                self.silence(position);
                nap(RETRY_NS);
            }
            Err(Halt::Service) => self.fail(Trouble::NoSound),
        }
    }

    fn feed(&mut self) -> Result<(), Halt> {
        let Some(track) = &mut self.track else {
            return Err(Halt::Trouble(Trouble::NotRead));
        };
        let service = self.service.ok_or(Halt::Trouble(Trouble::NoSound))?;
        let stream = match &mut self.stream {
            Some(stream) => stream,
            none => {
                can_be_heard(service)?;
                let stream = Stream::open(service, WINDOWS).map_err(|error| match error {
                    Error::WouldBlock => Halt::Trouble(Trouble::Busy),
                    _ => Halt::Service,
                })?;
                self.moved = clock_get()?;
                none.insert(stream)
            }
        };
        while !self.over || self.sent < self.filled {
            if self.sent == self.filled {
                let count = track
                    .read(&mut self.part)
                    .map_err(|_| Halt::Trouble(Trouble::NotRead))?;
                (self.sent, self.filled) = (0, count);
                if count < self.part.len() {
                    self.over = true;
                }
            }
            let part = &self.part[self.sent..self.filled];
            let count = stream.write(part)?;
            self.sent += count;
            if count < part.len() {
                break;
            }
        }
        let queued = stream.queued()?;
        let now = clock_get()?;
        if queued != self.queued {
            (self.moved, self.tries) = (now, 0);
        }
        self.queued = queued;
        if self.over && self.sent == self.filled && queued == 0 {
            stream.end()?;
            self.stream = None;
            self.phase = Phase::Ended;
            return Ok(());
        }
        if now.saturating_sub(self.moved) > STUCK_NS {
            can_be_heard(service)?;
            self.moved = now;
        }
        match stream.wait(Deadline::At(now.saturating_add(NAP_NS))) {
            Ok(()) | Err(Error::TimedOut) => Ok(()),
            Err(error) => Err(error.into()),
        }
    }
}

enum Halt {
    Trouble(Trouble),
    /// The service has ended, or has nothing to play on.
    Service,
}

impl From<Error> for Halt {
    fn from(_: Error) -> Self {
        Self::Service
    }
}

/// Without a sound controller the service takes nothing, and the song would stand still. The controller can come soon:
/// what has it starts after the computer, and again when it ended.
fn can_be_heard(service: Endpoint) -> Result<(), Halt> {
    match toren_sound::volume(service) {
        Ok((_, true)) => Ok(()),
        _ => Err(Halt::Service),
    }
}

fn nap(time: u64) {
    if let (Ok(now), Ok(never)) = (clock_get(), Notification::create()) {
        let _ = Notification(never.handle()).wait(Deadline::At(now.saturating_add(time)));
    }
}

fn open(song: &toren_gui::app::PickedFile) -> Result<Track, Trouble> {
    let handle = song.share().ok_or(Trouble::NotRead)?;
    // It is ours alone from here on.
    let handle = Handle::from_raw(handle).map_err(|_| Trouble::NotRead)?;
    let handle = FileHandle::from_received(handle);
    let size = handle.stat().map_err(|_| Trouble::NotRead)?.size;
    Track::open(File { handle, size }).map_err(|why| match why {
        Refused::Kind => Trouble::NotSound,
        Refused::Unsupported => Trouble::Unsupported,
        Refused::Damaged => Trouble::Damaged,
        Refused::Read => Trouble::NotRead,
    })
}
