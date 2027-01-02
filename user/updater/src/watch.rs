// SPDX-License-Identifier: MIT OR Apache-2.0
//! `update-check` beside the desktop (ADR-0058 section 8): asks once a day whether there is a newer version, when the setting
//! `updates.check` is on, and answers the desktop that asks what there is to tell the user (`toren_update::watch::Status`).
//! Nothing is downloaded.
//!
//! Its capabilities: `updates`, the endpoint where the desktop asks; `net`, the internet; `settings-read`; and `update-notes`, a
//! sender to the file service that keeps 16 bytes for it and has no file to give. It ends when the desktop does.

use crate::protocol::{self, ERR_NOT_KEPT};
use crate::target::{FILES_ONLINE, ask};
use crate::this;
use alloc::format;
use core::sync::atomic::{AtomicU32, Ordering};
use libtoren::startup::Startup;
use libtoren::{
    Deadline, Endpoint, Error, Handle, Message, clock_get, debug_write, random_fill, unix_time_ns,
};
use toren_net::SECOND;
use toren_settings::{Client, Key, Value};
use toren_update::notice::News;
use toren_update::watch::{self, Kept, STATUS, SURE, Status, Switch, Turn};

const WAIT: u64 = 10 * SECOND;
/// How soon it sees that the setting has changed, when nobody asks.
const LOOK: u64 = 60 * 60 * SECOND;
/// Before it tries again with the disk, the settings or the clock, when that is not unlocked yet, does not answer or is wrong.
const AGAIN: u64 = if TEST { SECOND } else { 60 * SECOND };
/// For tests/update_watch.py: it begins at once, and says what it found.
const TEST: bool = cfg!(feature = "test-key");

static REQUESTS: AtomicU32 = AtomicU32::new(0);
static SETTINGS: AtomicU32 = AtomicU32::new(0);
static NOTES: AtomicU32 = AtomicU32::new(0);

/// The first thread: take the capabilities.
pub fn begin(start: &Startup<'_>, requests: Handle) {
    for (name, to) in [("settings-read", &SETTINGS), ("update-notes", &NOTES)] {
        let handle = start.capability(name);
        to.store(handle.map_or(0, Handle::raw), Ordering::Release);
    }
    REQUESTS.store(requests.raw(), Ordering::Release);
}

fn taken(from: &AtomicU32) -> Option<Endpoint> {
    let handle = Handle::from_raw(from.load(Ordering::Acquire)).ok()?;
    Some(Endpoint(handle))
}

/// The worker: serves until the desktop has ended. `None`: the shell started this program.
pub fn run(net: Endpoint) -> Option<u32> {
    let requests = taken(&REQUESTS)?;
    let mut watcher = Watcher {
        net,
        made: this::running().made,
        switch: Switch::default(),
        kept: None,
        is_saved: false,
        news: Status::Quiet,
        failures: 0,
        next: now().saturating_add(if TEST {
            0
        } else {
            watch::first(random()) * SECOND
        }),
    };
    loop {
        let until = watcher.work();
        match answer(requests, Deadline::At(until), &mut watcher) {
            Ok(()) | Err(Error::TimedOut) => {}
            Err(error) => return Some(u32::from(error != Error::PeerDead)),
        }
    }
}

/// Since the start of the computer.
fn now() -> u64 {
    clock_get().unwrap_or(0)
}

fn today() -> Option<u64> {
    unix_time_ns().ok().map(|ns| ns / SECOND)
}

fn random() -> u64 {
    let mut bytes = [0; 8];
    // Without it every computer asks at the same time of its day, which is no fault.
    let _ = random_fill(&mut bytes);
    u64::from_le_bytes(bytes)
}

/// Whether the user wants it. `None`: the settings service does not answer.
fn is_on() -> Option<bool> {
    let settings = Client(taken(&SETTINGS)?);
    match settings.get(Key::UpdatesCheck, Deadline::At(now() + WAIT)) {
        Ok((Value::UpdatesCheck(on), _)) => Some(on),
        _ => None,
    }
}

struct Watcher {
    net: Endpoint,
    /// When the running system was made, in seconds since 1970.
    made: u64,
    switch: Switch,
    /// What is on the disk. `None`: not read yet.
    kept: Option<Kept>,
    /// The disk has it too.
    is_saved: bool,
    news: Status,
    /// Checks that have failed since the last that did not.
    failures: u32,
    next: u64,
}

impl Watcher {
    /// Do what it is time for. When there is more to do.
    fn work(&mut self) -> u64 {
        let end = self.step();
        // What is not on the disk is forgotten if the computer is turned off.
        if self.kept.is_some() && !self.is_saved {
            return end.min(now().saturating_add(AGAIN));
        }
        end
    }

    fn step(&mut self) -> u64 {
        let look = now().saturating_add(LOOK);
        let again = now().saturating_add(AGAIN);
        let mut kept = match self.kept.map_or_else(read, Ok) {
            Ok(kept) => kept,
            // Files in memory: it is remembered only here.
            Err(ERR_NOT_KEPT) => Kept::default(),
            // Not unlocked yet, or busy. To begin without what is there would let an old notice in, and lose it for the next start.
            Err(code) => {
                if TEST {
                    let _ = debug_write(&format!("update-check: TEST notes not read ({code})\n"));
                }
                return again;
            }
        };
        // The time comes from the network, if the clock has no battery. What is counted from a wrong one would be wrong for good.
        let Some(today) = today().filter(|today| kept.is_possible(*today, self.made)) else {
            return again;
        };
        let Some(on) = is_on() else {
            return again;
        };
        let turn = self.switch.seen(on, now() / SECOND);
        if on || matches!(turn, Turn::Off { is_sure: true, .. }) {
            kept.switch(on, today);
        }
        self.keep(kept);
        if TEST {
            let _ = debug_write(&format!("update-check: TEST on {on}\n"));
        }
        if let Turn::Off {
            now: is_new,
            is_sure,
        } = turn
        {
            self.news = Status::Quiet;
            self.failures = 0;
            if is_new {
                // Turned on again, it does not wait a day to say what it knew.
                self.next = now();
            }
            return if is_sure {
                look
            } else {
                now().saturating_add(SURE * SECOND)
            };
        }
        if now() < self.next {
            return self.next.min(look);
        }
        let asked = ask(self.net, FILES_ONLINE, kept.newest);
        let what = match &asked {
            Ok(Some(_)) => "right",
            Ok(None) => "not believed",
            Err(_) => "no answer",
        };
        let is_known = match asked {
            Ok(Some((notice, news, _))) => {
                kept.newest = kept.newest.max(notice.signed);
                self.keep(kept);
                let before = self.news;
                self.news = match news {
                    News::Newer(new) => Status::Newer(new.system.version),
                    _ => Status::Quiet,
                };
                if let News::Newer(new) = news
                    && self.news != before
                {
                    let line = format!("update-check: there is a newer version, {}\n", new.system);
                    let _ = debug_write(&line);
                }
                // One that is too old says nothing of what has come since.
                news != News::Stale
            }
            _ => false,
        };
        self.failures = if is_known {
            0
        } else {
            self.failures.saturating_add(1)
        };
        let mut pause = watch::pause(self.failures, random()) * SECOND;
        if TEST {
            let status = self.status();
            let _ = debug_write(&format!("update-check: TEST {what}, {status:?}\n"));
            pause = 3 * SECOND;
        }
        self.next = now().saturating_add(pause);
        self.next.min(look)
    }

    /// Remember `kept`. The file service writes nothing if the disk has it. When it does not answer, this is tried again
    /// after [`AGAIN`].
    fn keep(&mut self, kept: Kept) {
        if self.kept == Some(kept) && self.is_saved {
            return;
        }
        let saved = notes(&kept.to_bytes(), |_| ());
        if TEST && saved.is_err() {
            let _ = debug_write(&format!(
                "update-check: TEST notes not written ({saved:?})\n"
            ));
        }
        self.is_saved = matches!(saved, Ok(()) | Err(ERR_NOT_KEPT));
        self.kept = Some(kept);
    }

    fn status(&self) -> Status {
        let days = || self.kept?.blind(today()?, self.failures);
        match self.news {
            Status::Quiet => days().map_or(Status::Quiet, Status::Blind),
            news => news,
        }
    }
}

fn read() -> Result<Kept, u32> {
    notes(&[], Kept::from_bytes)?.ok_or(protocol::ERR_INTERNAL)
}

/// `UPDATE_NOTES`. An error code of the file service's protocol if it does not answer.
fn notes<T>(payload: &[u8], take: impl FnOnce(&[u8]) -> T) -> Result<T, u32> {
    let files = taken(&NOTES).ok_or(protocol::ERR_INTERNAL)?;
    let mut storage = [0; 64];
    let call = || {
        let mut message = Message::new(&mut storage)?;
        let len = protocol::encode(message.buffer_mut(), protocol::UPDATE_NOTES, payload.len())
            .map_err(|_| Error::InvalidArgument)?;
        let start = len - payload.len();
        message.buffer_mut()[start..len].copy_from_slice(payload);
        message.set_len(len)?;
        files.call(&mut message, Deadline::At(now().saturating_add(WAIT)))?;
        let reply = protocol::decode(message.bytes()).map_err(|_| Error::InvalidArgument)?;
        Ok::<_, Error>(match reply.op {
            protocol::UPDATE_NOTES => Ok(take(reply.payload)),
            _ => Err(<[u8; 4]>::try_from(reply.payload)
                .map_or(protocol::ERR_INTERNAL, u32::from_le_bytes)),
        })
    };
    call().unwrap_or(Err(protocol::ERR_INTERNAL))
}

/// Answer one question until `end`. There is only one, without content: what is there to tell the user?
fn answer(requests: Endpoint, end: Deadline, watcher: &mut Watcher) -> Result<(), Error> {
    let mut storage = [0; STATUS];
    let mut message = Message::new(&mut storage)?;
    let mut token = requests.recv(&mut message, end)?;
    for handle in message.caps() {
        let _ = handle.close();
    }
    let is_right = message.bytes().is_empty() && token.capacity() >= STATUS;
    let mut out = if is_right {
        watcher.status().to_bytes()
    } else {
        [0; STATUS]
    };
    let mut answer = Message::new(&mut out)?;
    answer.set_len(if is_right { STATUS } else { 0 })?;
    // One that is gone does not end the program: the next `recv` does.
    let _ = token.reply(answer);
    Ok(())
}
