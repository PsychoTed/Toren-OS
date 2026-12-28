// SPDX-License-Identifier: MIT OR Apache-2.0
//! Asks `sound-service` about the volume and sets it, from a thread of its own: the desktop must read its input even if the
//! service does not answer. It also saves what the user chose, for the next start.

use crate::connections::VOLUME_READY;
use crate::volume_view::protocol::{PROTOCOL, SET_VOLUME, VERSION, VOLUME, Volume};
use core::sync::atomic::{
    AtomicU32, AtomicU64, Ordering::AcqRel, Ordering::Acquire, Ordering::Release,
};
use libtoren::wire::HEADER_SIZE;
use libtoren::{
    Deadline, Endpoint, Error, Handle, Notification, OwnedHandle, clock_get, debug_write,
};
use toren_settings::{Batch, Client, Value};

const STACK: u64 = 0x2308_1000;
const STACK_BYTES: u64 = 16 * 1024;
/// The shell can set the volume too, and a controller can come and go.
const LOOK_NS: u64 = 5_000_000_000;
/// A slider that is drawn along sets many volumes, and only the last one goes to the disk.
const QUIET_NS: u64 = 1_000_000_000;
const SAVE_NS: u64 = 9_000_000_000;

/// A volume as a number: the percent, [`MUTED`], [`PLAYS`], and [`SOME`] so that 0 means nothing.
const MUTED: u32 = 1 << 8;
const PLAYS: u32 = 1 << 9;
const SOME: u32 = 1 << 10;

/// What the desktop wants, until the worker takes it: the last choice counts.
static WANTED: AtomicU32 = AtomicU32::new(0);
/// What the service said last.
static STATE: AtomicU32 = AtomicU32::new(0);
/// The desktop's notification, for the worker.
static COMPLETION: AtomicU64 = AtomicU64::new(0);
/// The settings service, or 0.
static SETTINGS: AtomicU32 = AtomicU32::new(0);

pub struct Worker(OwnedHandle);

impl Worker {
    /// `service`: the `sound` capability. `settings`: where the volume is saved.
    pub fn start(
        service: Handle,
        settings: Option<Handle>,
        completion: Notification,
    ) -> Result<Self, Error> {
        let wake = Notification::create()?;
        COMPLETION.store(completion.0.raw().into(), Release);
        SETTINGS.store(settings.map_or(0, Handle::raw), Release);
        let arg = u64::from(service.raw()) | (u64::from(wake.handle().raw()) << 32);
        // SAFETY: a reserved stack with unmapped pages around it, used only by this worker. The
        // trampoline follows the native entry convention.
        unsafe {
            libtoren::mem_map(libtoren::window(STACK), STACK_BYTES, 1)?;
            if let Err(error) = libtoren::thread_create(
                volume_entry as *const () as u64,
                libtoren::window(STACK) + STACK_BYTES,
                arg,
            ) {
                let _ = libtoren::mem_unmap(libtoren::window(STACK), STACK_BYTES);
                return Err(error);
            }
        }
        Ok(Self(wake))
    }

    pub fn set(&self, volume: Volume) {
        let muted = if volume.muted { MUTED } else { 0 };
        WANTED.store(SOME | u32::from(volume.percent) | muted, Release);
        let _ = Notification(self.0.handle()).signal(1);
    }

    /// The volume, and whether there is something to play on. `None`: nobody answers. For when `VOLUME_READY` comes.
    pub fn state(&self) -> Option<(Volume, bool)> {
        let state = STATE.load(Acquire);
        (state & SOME != 0).then_some((volume(state), state & PLAYS != 0))
    }
}

fn volume(number: u32) -> Volume {
    Volume {
        percent: number as u8,
        muted: number & MUTED != 0,
    }
}

fn ask(service: Endpoint) -> Option<u32> {
    let mut reply = [0; 3];
    call(service, VOLUME, &[], &mut reply)
        .filter(|length| *length == reply.len())
        .and_then(|_| Volume::decode([reply[0], reply[1]]))
        .map(|volume| {
            let muted = if volume.muted { MUTED } else { 0 };
            let plays = if reply[2] == 1 { PLAYS } else { 0 };
            SOME | u32::from(volume.percent) | muted | plays
        })
}

fn call(service: Endpoint, op: u32, payload: &[u8], reply: &mut [u8]) -> Option<usize> {
    let mut buffer = [0; HEADER_SIZE + 8];
    toren_net::call(
        service,
        (PROTOCOL, VERSION, op),
        payload,
        reply,
        &mut buffer,
    )
    .ok()
}

/// False: it could not be saved. Without settings there is nothing to do.
fn save(volume: Volume) -> bool {
    let Ok(settings) = Handle::from_raw(SETTINGS.load(Acquire)) else {
        return true;
    };
    let deadline = Deadline::At(clock_get().unwrap_or(0).saturating_add(SAVE_NS));
    let values = [
        Value::SoundVolume(volume.percent),
        Value::SoundMuted(volume.muted),
    ];
    Batch::new(&values).is_ok_and(|batch| {
        Client(Endpoint(settings))
            .set_batch(batch, deadline)
            .is_ok()
    })
}

libtoren::thread_entry!("volume_entry", worker_main);

unsafe extern "C" {
    fn volume_entry();
}

extern "C" fn worker_main(arg: u64) -> ! {
    if let (Ok(service), Ok(wake), Ok(completion)) = (
        Handle::from_raw(arg as u32),
        Handle::from_raw((arg >> 32) as u32),
        Handle::from_raw(COMPLETION.load(Acquire) as u32),
    ) {
        let service = Endpoint(service);
        // What is not saved yet, and when to do it.
        let mut unsaved = None;
        loop {
            let wanted = WANTED.swap(0, AcqRel);
            let now = clock_get().unwrap_or(0);
            if wanted != 0 {
                let wanted = volume(wanted);
                if call(service, SET_VOLUME, &wanted.encode(), &mut []).is_some() {
                    unsaved = Some((wanted, now.saturating_add(QUIET_NS)));
                }
            } else if let Some((volume, _)) = unsaved.filter(|(_, at)| now >= *at) {
                // Once: a disk that is full is not better in a second.
                if !save(volume) {
                    let _ = debug_write("gui-control-server: the volume is not saved\n");
                }
                unsaved = None;
            }
            let state = ask(service).unwrap_or(0);
            if STATE.swap(state, AcqRel) != state
                && Notification(completion).signal(VOLUME_READY).is_err()
            {
                break;
            }
            let look = clock_get().unwrap_or(0).saturating_add(LOOK_NS);
            let end = unsaved.map_or(look, |(_, at)| look.min(at));
            match Notification(wake).wait(Deadline::At(end)) {
                Ok(_) | Err(Error::TimedOut) => {}
                Err(_) => break,
            }
        }
    }
    libtoren::thread_exit()
}
