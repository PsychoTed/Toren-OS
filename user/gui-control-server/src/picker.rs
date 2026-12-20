// SPDX-License-Identifier: MIT OR Apache-2.0
//! File picks (ADR-0037 section 2): who may ask, and the open picks.
//!
//! The compositor admits a pick only for an app whose manifest declared
//! `files` (and `files-rw` for read-write opens and folders), only within a
//! second of user input to that window (the `RequestState` rule) unless no
//! dialog is shown, and only one per window. Admitted picks wait here for
//! the `powerbox` service, which draws the dialog and mints the
//! capabilities; it does not exist yet (ADR-0037 step 4), so until it
//! connects every admitted kind of request is answered `Unavailable`.
#![forbid(unsafe_code)]
// The job queue is driven by the powerbox transport (ADR-0037 step 4).
#![cfg_attr(not(test), allow(dead_code))]

use toren_gui_proto::{PickKind, PickRequest, Rejection};

/// Launch grant bits (docs/ABI.md, "Session launcher"), from `app.conf`.
pub const GRANT_FILES: u32 = 1 << 2;
pub const GRANT_FILES_RW: u32 = 1 << 3;

/// Open picks at a time, for all windows together. A window has at most
/// one, and the session at most eight windows.
const JOBS: usize = 8;

/// The app behind a window, recorded at launch. The instance ID names the
/// running app to the powerbox (its grants end when the app exits); it
/// counts up and is never reused within a session.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct AppIdentity {
    pub instance: u64,
    pub grants: u32,
}

/// An admitted pick.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct Job {
    pub serial: u64,
    /// The window (compositor client ID) the dialog is modal for.
    pub client: u64,
    pub app: u64,
    pub request: PickRequest,
    /// Handed to the powerbox already.
    pub dispatched: bool,
}

pub struct Picker {
    jobs: [Option<Job>; JOBS],
    next_serial: u64,
    powerbox: bool,
}

impl Picker {
    pub const fn new() -> Self {
        Self {
            jobs: [None; JOBS],
            next_serial: 1,
            powerbox: false,
        }
    }

    /// Check a request. `Ok` carries the serial [`Self::start`] will use;
    /// nothing changes until the answer is delivered.
    pub fn admit(
        &self,
        client: u64,
        app: Option<AppIdentity>,
        input_recent: bool,
        request: &PickRequest,
    ) -> Result<u64, Rejection> {
        let grants = app.map_or(0, |app| app.grants);
        let needs_rw = request.write && request.kind != PickKind::SaveFile;
        if grants & GRANT_FILES == 0
            || (needs_rw && grants & GRANT_FILES_RW == 0)
            || (request.kind.shows_dialog() && !input_recent)
        {
            return Err(Rejection::NotAllowed);
        }
        if self.active(client).is_some() {
            return Err(Rejection::PickerBusy);
        }
        if !self.powerbox {
            return Err(Rejection::Unavailable);
        }
        if self.jobs.iter().all(Option::is_some) {
            return Err(Rejection::PickerBusy);
        }
        Ok(self.next_serial)
    }

    /// Record an admitted pick after its `PickStarted` was delivered.
    pub fn start(&mut self, client: u64, app: AppIdentity, request: PickRequest) -> Option<u64> {
        let serial = self.next_serial;
        let free = self.jobs.iter_mut().find(|job| job.is_none())?;
        *free = Some(Job {
            serial,
            client,
            app: app.instance,
            request,
            dispatched: false,
        });
        self.next_serial += 1;
        Some(serial)
    }

    /// The window's open pick.
    pub fn active(&self, client: u64) -> Option<&Job> {
        self.jobs.iter().flatten().find(|job| job.client == client)
    }

    /// The oldest pick the powerbox has not seen yet, marked as seen.
    pub fn next_undispatched(&mut self) -> Option<Job> {
        let job = self
            .jobs
            .iter_mut()
            .flatten()
            .filter(|job| !job.dispatched)
            .min_by_key(|job| job.serial)?;
        job.dispatched = true;
        Some(*job)
    }

    /// The pick is over (the powerbox answered, or gave up).
    pub fn end(&mut self, serial: u64) -> Option<Job> {
        self.jobs
            .iter_mut()
            .find(|job| job.is_some_and(|job| job.serial == serial))?
            .take()
    }

    /// The window closed or its app exited: its pick ends. The powerbox
    /// closes the dialog of a dispatched job.
    pub fn close_window(&mut self, client: u64) -> Option<Job> {
        let serial = self.active(client)?.serial;
        self.end(serial)
    }

    /// The powerbox connected or went away. Going away ends every pick;
    /// the caller answers each window `PickEnded(Unavailable)`.
    pub fn set_powerbox(&mut self, connected: bool, mut ended: impl FnMut(Job)) {
        self.powerbox = connected;
        if !connected {
            for job in self.jobs.iter_mut().filter_map(Option::take) {
                ended(job);
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const EDITOR: AppIdentity = AppIdentity {
        instance: 5,
        grants: 0b11 | GRANT_FILES,
    };
    const OPEN: PickRequest = PickRequest::open_file(false, false);

    fn connected() -> Picker {
        let mut picker = Picker::new();
        picker.set_powerbox(true, |_| unreachable!());
        picker
    }

    #[test]
    fn only_declared_apps_may_ask_and_only_right_after_input() {
        let picker = connected();
        assert_eq!(
            picker.admit(1, None, true, &OPEN),
            Err(Rejection::NotAllowed)
        );
        let no_files = AppIdentity {
            grants: 0b11,
            ..EDITOR
        };
        assert_eq!(
            picker.admit(1, Some(no_files), true, &OPEN),
            Err(Rejection::NotAllowed)
        );
        assert_eq!(
            picker.admit(1, Some(EDITOR), false, &OPEN),
            Err(Rejection::NotAllowed)
        );
        assert_eq!(picker.admit(1, Some(EDITOR), true, &OPEN), Ok(1));
        // Recent files show no dialog, so they need no user action.
        assert_eq!(
            picker.admit(1, Some(EDITOR), false, &PickRequest::recent_files()),
            Ok(1)
        );
    }

    #[test]
    fn read_write_opens_and_folders_need_files_rw_but_saves_do_not() {
        let picker = connected();
        let save = PickRequest::save_file("a.txt").unwrap();
        assert_eq!(picker.admit(1, Some(EDITOR), true, &save), Ok(1));
        for request in [
            PickRequest::open_file(true, false),
            PickRequest::open_folder(true),
        ] {
            assert_eq!(
                picker.admit(1, Some(EDITOR), true, &request),
                Err(Rejection::NotAllowed)
            );
            let rw = AppIdentity {
                grants: GRANT_FILES | GRANT_FILES_RW,
                ..EDITOR
            };
            assert_eq!(picker.admit(1, Some(rw), true, &request), Ok(1));
        }
        assert_eq!(
            picker.admit(1, Some(EDITOR), true, &PickRequest::open_folder(false)),
            Ok(1)
        );
    }

    #[test]
    fn without_the_powerbox_an_allowed_pick_is_unavailable() {
        let picker = Picker::new();
        assert_eq!(
            picker.admit(1, Some(EDITOR), true, &OPEN),
            Err(Rejection::Unavailable)
        );
        // The permission answer comes first.
        assert_eq!(
            picker.admit(1, None, true, &OPEN),
            Err(Rejection::NotAllowed)
        );
    }

    #[test]
    fn one_pick_per_window_and_serials_never_repeat() {
        let mut picker = connected();
        assert_eq!(picker.start(1, EDITOR, OPEN), Some(1));
        assert_eq!(
            picker.admit(1, Some(EDITOR), true, &OPEN),
            Err(Rejection::PickerBusy)
        );
        assert_eq!(picker.admit(2, Some(EDITOR), true, &OPEN), Ok(2));
        assert_eq!(picker.start(2, EDITOR, OPEN), Some(2));
        assert_eq!(picker.end(1).map(|job| job.client), Some(1));
        assert_eq!(picker.admit(1, Some(EDITOR), true, &OPEN), Ok(3));
        assert_eq!(picker.close_window(2).map(|job| job.serial), Some(2));
        assert_eq!(picker.close_window(2), None);
        assert_eq!(picker.end(2), None);
    }

    #[test]
    fn the_table_is_bounded_and_dispatch_goes_oldest_first() {
        let mut picker = connected();
        for client in 0..JOBS as u64 {
            assert!(picker.start(client, EDITOR, OPEN).is_some());
        }
        assert_eq!(
            picker.admit(99, Some(EDITOR), true, &OPEN),
            Err(Rejection::PickerBusy)
        );
        assert_eq!(picker.start(99, EDITOR, OPEN), None);
        picker.end(1);
        assert_eq!(picker.start(42, EDITOR, OPEN), Some(9));
        let order: Vec<u64> = core::iter::from_fn(|| picker.next_undispatched())
            .map(|job| job.serial)
            .collect();
        assert_eq!(order, [2, 3, 4, 5, 6, 7, 8, 9]);
        assert_eq!(
            picker.active(42).map(|job| (job.app, job.dispatched)),
            Some((5, true))
        );
    }

    #[test]
    fn losing_the_powerbox_ends_every_pick() {
        let mut picker = connected();
        picker.start(1, EDITOR, OPEN);
        picker.start(2, EDITOR, PickRequest::recent_files());
        let mut ended = Vec::new();
        picker.set_powerbox(false, |job| ended.push(job.client));
        assert_eq!(ended, [1, 2]);
        assert_eq!(picker.active(1), None);
        assert_eq!(
            picker.admit(1, Some(EDITOR), true, &OPEN),
            Err(Rejection::Unavailable)
        );
    }
}
