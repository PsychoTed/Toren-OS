// SPDX-License-Identifier: MIT OR Apache-2.0
//! Asks `sound-service` about the volume and sets it, from a thread of its own: the desktop must read its input even if the
//! service does not answer.

use crate::connections::VOLUME_READY;
use crate::volume_view::protocol::{PROTOCOL, SET_VOLUME, VERSION, VOLUME, Volume};
use core::sync::atomic::{
    AtomicU32, AtomicU64, Ordering::AcqRel, Ordering::Acquire, Ordering::Release,
};
use libtoren::wire::HEADER_SIZE;
use libtoren::{Deadline, Endpoint, Error, Handle, Notification, OwnedHandle, clock_get};

const STACK: u64 = 0x2308_1000;
const STACK_BYTES: u64 = 16 * 1024;
/// The shell can set the volume too, and a controller can come and go.
const LOOK_NS: u64 = 5_000_000_000;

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

pub struct Worker(OwnedHandle);

impl Worker {
    /// `service`: the `sound` capability.
    pub fn start(service: Handle, completion: Notification) -> Result<Self, Error> {
        let wake = Notification::create()?;
        COMPLETION.store(completion.0.raw().into(), Release);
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
        loop {
            let wanted = WANTED.swap(0, AcqRel);
            if wanted != 0 {
                let _ = call(service, SET_VOLUME, &volume(wanted).encode(), &mut []);
            }
            let state = ask(service).unwrap_or(0);
            if STATE.swap(state, AcqRel) != state
                && Notification(completion).signal(VOLUME_READY).is_err()
            {
                break;
            }
            let end = clock_get().unwrap_or(0).saturating_add(LOOK_NS);
            match Notification(wake).wait(Deadline::At(end)) {
                Ok(_) | Err(Error::TimedOut) => {}
                Err(_) => break,
            }
        }
    }
    libtoren::thread_exit()
}
