// SPDX-License-Identifier: MIT OR Apache-2.0
//! Hears from `update-check` what there is to tell the user about updates (ADR-0058 section 8), on a thread of its own: that
//! program may be waiting for GitHub, and the desktop must read its input meanwhile. Each thing is told seldom ([`Told`]).

use toren_update::Version;
use toren_update::watch::Status;

pub const NEWER: &str = "update-found";
pub const BLIND: &str = "update-blind";
/// Longer than the notice of an app: nobody is waiting for it.
#[cfg_attr(test, allow(dead_code))]
pub const SHOW_NS: u64 = 20 * SECOND;

const SECOND: u64 = 1_000_000_000;
const DAY: u64 = 24 * 60 * 60 * SECOND;

/// What was told last, and when.
#[derive(Default)]
pub struct Told(Option<(Status, u64)>);

impl Told {
    /// Whether the user should hear of `status` now: a newer version once a day until it is installed, and that Toren could not
    /// check once a week.
    pub fn is_due(&mut self, status: Status, now: u64) -> bool {
        let pause = match status {
            Status::Quiet => {
                self.0 = None;
                return false;
            }
            Status::Newer(_) => DAY,
            Status::Blind(_) => 7 * DAY,
        };
        let is_told = self.0.is_some_and(|(told, at)| {
            // There is one day more of it each day.
            let same = matches!((told, status), (Status::Blind(_), Status::Blind(_)));
            (same || told == status) && now.saturating_sub(at) < pause
        });
        if !is_told {
            self.0 = Some((status, now));
        }
        !is_told
    }
}

/// A status as one number for the other thread. 0: nothing.
fn pack(status: Status) -> u64 {
    const MAX: u32 = (1 << 20) - 1;
    let part = |number: u32, at: u32| u64::from(number.min(MAX)) << (20 * at);
    match status {
        Status::Quiet => 0,
        Status::Newer(Version([a, b, c])) => 1 << 60 | part(a, 2) | part(b, 1) | part(c, 0),
        Status::Blind(days) => 2 << 60 | part(days, 0),
    }
}

fn unpack(number: u64) -> Status {
    let part = |at: u32| (number >> (20 * at)) as u32 & 0xf_ffff;
    match number >> 60 {
        1 => Status::Newer(Version([part(2), part(1), part(0)])),
        2 => Status::Blind(part(0)),
        _ => Status::Quiet,
    }
}

#[cfg(target_os = "none")]
pub use worker::{start, waiting};

#[cfg(target_os = "none")]
mod worker {
    use super::{SECOND, Status, Told, pack, unpack};
    use crate::connections::UPDATE_READY;
    use core::sync::atomic::{AtomicU32, AtomicU64, Ordering};
    use libtoren::{Deadline, Endpoint, Error, Handle, Message, Notification, clock_get};
    use toren_update::watch::STATUS;

    const STACK: u64 = 0x230a_1000;
    const STACK_BYTES: u64 = 16 * 1024;
    /// The first question, and the longest pause between two. Each pause is twice as long as the one before.
    const FIRST: u64 = 30 * SECOND;
    const LOOK: u64 = 300 * SECOND;
    /// For an answer: it may be waiting for the network.
    const WAIT: u64 = 90 * SECOND;

    /// What the desktop has not told the user yet.
    static WAITING: AtomicU64 = AtomicU64::new(0);
    /// The desktop's notification.
    static COMPLETION: AtomicU32 = AtomicU32::new(0);

    /// `service`: the `updates` capability.
    pub fn start(service: Handle, completion: Notification) -> Result<(), Error> {
        COMPLETION.store(completion.0.raw(), Ordering::Release);
        // SAFETY: a reserved stack with unmapped pages around it, used only by this worker. The
        // trampoline follows the native entry convention.
        unsafe {
            libtoren::mem_map(libtoren::window(STACK), STACK_BYTES, 1)?;
            if let Err(error) = libtoren::thread_create(
                update_entry as *const () as u64,
                libtoren::window(STACK) + STACK_BYTES,
                service.raw().into(),
            ) {
                let _ = libtoren::mem_unmap(libtoren::window(STACK), STACK_BYTES);
                return Err(error);
            }
        }
        Ok(())
    }

    /// What to tell the user now. With `take` it has been told.
    pub fn waiting(take: bool) -> Status {
        unpack(if take {
            WAITING.swap(0, Ordering::AcqRel)
        } else {
            WAITING.load(Ordering::Acquire)
        })
    }

    libtoren::thread_entry!("update_note_entry", worker_main);

    unsafe extern "C" {
        #[link_name = "update_note_entry"]
        fn update_entry();
    }

    /// One question without content, as `update-check` wants it.
    fn ask(service: Endpoint) -> Result<Status, Error> {
        let mut bytes = [0; STATUS];
        let mut message = Message::new(&mut bytes)?;
        let end = clock_get()?.saturating_add(WAIT);
        service.call(&mut message, Deadline::At(end))?;
        Status::from_bytes(message.bytes()).ok_or(Error::InvalidArgument)
    }

    extern "C" fn worker_main(service: u64) -> ! {
        // Without a service or a key for notices it has nobody to ask.
        let _ = serve(service as u32);
        libtoren::thread_exit()
    }

    fn serve(service: u32) -> Result<(), Error> {
        let service = Endpoint(Handle::from_raw(service)?);
        let completion = Notification(Handle::from_raw(COMPLETION.load(Ordering::Acquire))?);
        let nothing = Notification::create()?;
        let nothing = Notification(nothing.handle());
        let (mut told, mut pause) = (Told::default(), FIRST);
        loop {
            match nothing.wait(Deadline::At(clock_get()?.saturating_add(pause))) {
                Ok(_) | Err(Error::TimedOut) => {}
                Err(error) => return Err(error),
            }
            pause = (2 * pause).min(LOOK);
            match ask(service) {
                Ok(status) if told.is_due(status, clock_get()?) => {
                    WAITING.store(pack(status), Ordering::Release);
                    completion.signal(UPDATE_READY)?;
                }
                // What waits behind a full-screen window is not true any more.
                Ok(Status::Quiet) => WAITING.store(0, Ordering::Release),
                Ok(_) | Err(Error::TimedOut | Error::InvalidArgument) => {}
                // It has ended, as without a key for notices.
                Err(error) => return Err(error),
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const V: Status = Status::Newer(Version([0, 6, 0]));

    #[test]
    fn the_user_hears_of_a_version_once_a_day() {
        let mut told = Told::default();
        assert!(!told.is_due(Status::Quiet, 5));
        assert!(told.is_due(V, 10));
        assert!(!told.is_due(V, 10 + DAY - 1));
        assert!(told.is_due(V, 10 + DAY));
        // One more version is news.
        assert!(told.is_due(Status::Newer(Version([0, 6, 1])), 11 + DAY));
        // That it cannot check says so once a week, with more days each time.
        assert!(told.is_due(Status::Blind(31), 2 * DAY));
        assert!(!told.is_due(Status::Blind(37), 9 * DAY - 1));
        assert!(told.is_due(Status::Blind(38), 9 * DAY));
        // It could check meanwhile.
        assert!(!told.is_due(Status::Quiet, 9 * DAY + 1));
        assert!(told.is_due(Status::Blind(31), 9 * DAY + 2));
    }

    #[test]
    fn a_status_survives_the_way_between_the_threads() {
        let parts = Status::Newer(Version([1, 0, 1_048_575]));
        for status in [Status::Quiet, V, parts, Status::Blind(31)] {
            assert_eq!(unpack(pack(status)), status);
        }
        assert_eq!(
            unpack(pack(Status::Blind(u32::MAX))),
            Status::Blind(1_048_575)
        );
    }
}
