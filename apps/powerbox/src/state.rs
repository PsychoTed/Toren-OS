// SPDX-License-Identifier: MIT OR Apache-2.0
//! The grants of running apps ("this session" rows on the Permissions
//! page), shared by the powerbox's two threads: the UI thread adds rows as
//! it grants, the exit thread drops an app's rows the moment the compositor
//! reports that it exited, even while a dialog or a page is open
//! (ADR-0037 step 4b).

use alloc::string::String;
use alloc::vec::Vec;
use core::cell::UnsafeCell;
use core::sync::atomic::{AtomicBool, Ordering};

/// One grant to a running app.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Session {
    /// The compositor's instance ID of the running app (the `app` of the
    /// grant in tfs-server).
    pub instance: u64,
    /// Its manifest ID.
    pub app: String,
    /// The tfs-server grant, for `REVOKE`.
    pub badge: u64,
    pub object: u64,
    pub folder: bool,
    pub write: bool,
    pub name: Vec<u8>,
}

/// Exited instances remembered, so a grant made just as its app exited is
/// taken back instead of lingering (instances are never reused).
const EXITED: usize = 64;

struct Inner {
    rows: Vec<Session>,
    exited: Vec<u64>,
}

/// The session rows behind a spin lock (the two threads hold it only to
/// copy or edit the list, never across a call).
pub struct Shared {
    busy: AtomicBool,
    inner: UnsafeCell<Inner>,
}

// SAFETY: `inner` is only touched while `busy` is held.
unsafe impl Sync for Shared {}

impl Shared {
    pub const fn new() -> Self {
        Self {
            busy: AtomicBool::new(false),
            inner: UnsafeCell::new(Inner {
                rows: Vec::new(),
                exited: Vec::new(),
            }),
        }
    }

    fn lock<R>(&self, f: impl FnOnce(&mut Inner) -> R) -> R {
        while self
            .busy
            .compare_exchange_weak(false, true, Ordering::Acquire, Ordering::Relaxed)
            .is_err()
        {
            core::hint::spin_loop();
        }
        // SAFETY: `busy` gives this thread exclusive access.
        let r = f(unsafe { &mut *self.inner.get() });
        self.busy.store(false, Ordering::Release);
        r
    }

    fn with<R>(&self, f: impl FnOnce(&mut Vec<Session>) -> R) -> R {
        self.lock(|inner| f(&mut inner.rows))
    }

    /// Record a grant to a running app. False if that app exited already:
    /// the caller revokes the grant.
    pub fn add(&self, row: Session) -> bool {
        self.lock(|inner| {
            if inner.exited.contains(&row.instance) {
                return false;
            }
            inner.rows.push(row);
            true
        })
    }

    /// The running app `instance` exited: its rows go (the caller revokes
    /// them in tfs-server with `REVOKE_APP`).
    pub fn app_exited(&self, instance: u64) {
        self.lock(|inner| {
            inner.rows.retain(|r| r.instance != instance);
            if inner.exited.len() == EXITED {
                inner.exited.remove(0);
            }
            inner.exited.push(instance);
        })
    }

    /// Take away the rows of `app` that `which` selects; returns their
    /// badges for `REVOKE`.
    pub fn take(&self, app: &str, which: impl Fn(&Session) -> bool) -> Vec<u64> {
        self.with(|rows| {
            let mut badges = Vec::new();
            rows.retain(|r| {
                let go = r.app == app && which(r);
                if go {
                    badges.push(r.badge);
                }
                !go
            });
            badges
        })
    }

    /// A copy of the rows of `app`.
    pub fn of(&self, app: &str) -> Vec<Session> {
        self.with(|rows| rows.iter().filter(|r| r.app == app).cloned().collect())
    }

    /// Every running instance that still has rows.
    pub fn instances(&self) -> Vec<u64> {
        self.with(|rows| {
            let mut all: Vec<u64> = rows.iter().map(|r| r.instance).collect();
            all.sort_unstable();
            all.dedup();
            all
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::page::merge;
    use crate::store::Kept;

    fn session(instance: u64, badge: u64, object: u64) -> Session {
        Session {
            instance,
            app: String::from(if instance == 9 { "other" } else { "notepad" }),
            badge,
            object,
            folder: false,
            write: false,
            name: b"a.txt".to_vec(),
        }
    }

    #[test]
    fn an_exit_takes_the_rows_and_a_late_grant_is_refused() {
        let shared = Shared::new();
        assert!(shared.add(session(1, 10, 5)));
        assert!(shared.add(session(2, 11, 6)));
        assert!(shared.add(session(9, 12, 7)));
        assert_eq!(shared.instances(), [1, 2, 9]);
        shared.app_exited(1);
        assert_eq!(shared.of("notepad").len(), 1);
        // A grant that raced the exit is not recorded; the caller revokes it.
        assert!(!shared.add(session(1, 13, 5)));
        assert_eq!(shared.take("notepad", |s| s.badge == 11), [11]);
        assert!(shared.of("notepad").is_empty());
        assert_eq!(shared.of("other").len(), 1);
        for instance in 100..100 + EXITED as u64 + 1 {
            shared.app_exited(instance);
        }
        // The oldest exits are forgotten; instances are never reused.
        assert!(shared.add(session(1, 14, 5)));
    }

    #[test]
    fn the_page_lists_session_grants_then_unused_kept_ones() {
        let kept = |object, name: &[u8]| Kept {
            object,
            parent: 1,
            folder: true,
            write: true,
            name: name.to_vec(),
            used: object,
        };
        let rows = merge(
            &[session(1, 10, 5)],
            &[kept(5, b"a.txt"), kept(6, b"Projekt")],
        );
        assert_eq!(rows.len(), 2);
        assert_eq!((rows[0].session, rows[0].kept), (Some(10), true));
        assert_eq!((rows[1].session, rows[1].kept), (None, true));
        assert_eq!(rows[1].name, b"Projekt");
    }
}
