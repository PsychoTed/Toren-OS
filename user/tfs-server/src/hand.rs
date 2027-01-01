// SPDX-License-Identifier: MIT OR Apache-2.0
//! The thread that waits for the request behind the others ([`crate::behind`]): a call to the partition server takes until the disk is
//! done. Its data is in the second half of the window.

use crate::behind::Hand;
use crate::block::{BlockClient, call, place};
use crate::blockproto::{BLOCK, READ, WRITE};
use core::sync::atomic::{AtomicBool, AtomicU32, AtomicU64, Ordering};
use libtoren::{Deadline, Endpoint, Error, Handle, Notification, OwnedHandle};
use tfs::dev::{BlockDevice, IoError};

/// What the thread is to do, and what came of it. Who has the disk writes it before `GO`, and the thread has it until `DONE`.
static ENDPOINT: AtomicU32 = AtomicU32::new(0);
static OP: AtomicU32 = AtomicU32::new(0);
static BLOCK_AT: AtomicU64 = AtomicU64::new(0);
static COUNT: AtomicU32 = AtomicU32::new(0);
static OFFSET: AtomicU32 = AtomicU32::new(0);
/// `WENT_WELL`, or the code of the failure, which can be any `u32`.
static RESULT: AtomicU64 = AtomicU64::new(WENT_WELL);
const WENT_WELL: u64 = u64::MAX;
static IS_DONE: AtomicBool = AtomicBool::new(true);
/// Notifications, which live as long as the program: 0 until the thread exists.
static GO: AtomicU32 = AtomicU32::new(0);
static DONE: AtomicU32 = AtomicU32::new(0);

fn notification(of: &AtomicU32) -> Result<Notification, Error> {
    Handle::from_raw(of.load(Ordering::Acquire)).map(Notification)
}

/// Make the thread with `start`, once. Whether it is there.
pub fn start(start: impl FnOnce() -> Result<u64, Error>) -> bool {
    if GO.load(Ordering::Acquire) != 0 {
        return true;
    }
    let (Ok(go), Ok(done)) = (Notification::create(), Notification::create()) else {
        return false;
    };
    let keep = |of: &AtomicU32, notification: OwnedHandle| {
        of.store(notification.handle().raw(), Ordering::Release);
        core::mem::forget(notification);
    };
    keep(&DONE, done);
    keep(&GO, go);
    if start().is_err() {
        GO.store(0, Ordering::Release);
        return false;
    }
    true
}

/// The thread.
pub extern "C" fn main(_: u64) -> ! {
    loop {
        let Ok(go) = notification(&GO) else {
            libtoren::thread_exit();
        };
        if go.wait(Deadline::Never).is_err() {
            libtoren::thread_exit();
        }
        if IS_DONE.load(Ordering::Acquire) {
            continue;
        }
        let mut payload = [0; 16];
        payload[..8].copy_from_slice(&BLOCK_AT.load(Ordering::Relaxed).to_le_bytes());
        payload[8..12].copy_from_slice(&COUNT.load(Ordering::Relaxed).to_le_bytes());
        payload[12..].copy_from_slice(&OFFSET.load(Ordering::Relaxed).to_le_bytes());
        let result = Handle::from_raw(ENDPOINT.load(Ordering::Relaxed))
            .map_err(|_| crate::blockproto::ERR_IO)
            .and_then(|endpoint| {
                let op = OP.load(Ordering::Relaxed);
                call(&Endpoint(endpoint), op, &payload, None, &mut [])
            })
            .map_or_else(u64::from, |_| WENT_WELL);
        RESULT.store(result, Ordering::Relaxed);
        IS_DONE.store(true, Ordering::Release);
        let _ = notification(&DONE).and_then(|done| done.signal(1));
    }
}

/// The disk, with the thread.
pub struct TwoHands(pub BlockClient);

impl Hand for TwoHands {
    fn begin(&mut self, block: u64, count: u64, data: Option<&[u8]>) {
        let offset = self.0.half();
        if let Some(data) = data {
            // `Behind` begins nothing that is longer than `half`.
            assert!(data.len() as u64 <= offset);
            // SAFETY: the second half of the window is mapped for as long as there is the client, `data` fits in it, and
            // the last request is finished, so nobody else uses it.
            unsafe {
                core::ptr::copy_nonoverlapping(data.as_ptr(), place(offset), data.len());
            }
        }
        ENDPOINT.store(self.0.endpoint().raw(), Ordering::Relaxed);
        OP.store(if data.is_some() { WRITE } else { READ }, Ordering::Relaxed);
        BLOCK_AT.store(block, Ordering::Relaxed);
        COUNT.store(count as u32, Ordering::Relaxed);
        OFFSET.store(offset as u32, Ordering::Relaxed);
        IS_DONE.store(false, Ordering::Release);
        if notification(&GO).and_then(|go| go.signal(1)).is_err() {
            RESULT.store(crate::blockproto::ERR_IO.into(), Ordering::Relaxed);
            IS_DONE.store(true, Ordering::Release);
        }
    }

    fn is_done(&self) -> bool {
        IS_DONE.load(Ordering::Acquire)
    }

    fn finish(&mut self) -> Result<(), IoError> {
        // The call has a time limit, so this ends.
        while !IS_DONE.load(Ordering::Acquire) {
            let _ = notification(&DONE).and_then(|done| done.wait(Deadline::Never));
        }
        let (block, count) = (
            BLOCK_AT.load(Ordering::Relaxed),
            u64::from(COUNT.load(Ordering::Relaxed)),
        );
        match RESULT.load(Ordering::Relaxed) {
            WENT_WELL => Ok(()),
            code => Err(self.0.refused(code as u32, block, count)),
        }
    }

    fn collect(&mut self, buf: &mut [u8]) {
        let half = self.0.half();
        let len = u64::from(COUNT.load(Ordering::Relaxed)) * BLOCK;
        assert!(buf.len() as u64 <= len.min(half));
        // SAFETY: the second half of the window is mapped for as long as there is the client, `buf` is no longer than what
        // the finished request has put there, and no other request is under way.
        unsafe { core::ptr::copy_nonoverlapping(place(half), buf.as_mut_ptr(), buf.len()) };
    }
}

impl BlockDevice for TwoHands {
    fn block_count(&self) -> u64 {
        self.0.block_count()
    }
    fn read(&mut self, block: u64, buf: &mut [u8]) -> Result<(), IoError> {
        self.0.read(block, buf)
    }
    fn write(&mut self, block: u64, buf: &[u8]) -> Result<(), IoError> {
        self.0.write(block, buf)
    }
    fn flush(&mut self) -> Result<(), IoError> {
        self.0.flush()
    }
    fn discard(&mut self, block: u64, count: u64) -> Result<(), IoError> {
        self.0.discard(block, count)
    }
}
