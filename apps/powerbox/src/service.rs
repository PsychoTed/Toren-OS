// SPDX-License-Identifier: MIT OR Apache-2.0
//! The service loop: take a pick from the compositor, show the dialog,
//! grant what the user chose, report it, and clean up after apps that
//! exited (ADR-0037 sections 2 and 4).

use crate::dialog::{self, Dialog, Entry, Folders, Outcome};
use alloc::string::String;
use alloc::vec::Vec;
use libtoren::{Deadline, Endpoint, Error, Message, OwnedHandle};
use toren_app::Host;
use toren_fs::{Access, FileError, Grantor, Kind};
use toren_gui_proto::powerbox::{Event, Failure, MAX_ENCODED, Request, decode_answer};
use toren_gui_proto::{ObjectKind, PickEnd, PickKind};

/// Where a dialog opens: the user's folder, else the root.
const START: &[u8] = b"/user";
/// The app ID the powerbox uses for its own short-lived grants (creating a
/// new file for a save). The compositor's instances start at 1.
const SELF: u64 = 0;

/// The folders the dialog browses: path listing on the unbadged sender.
struct Volume<'a>(&'a Grantor);

impl Folders for Volume<'_> {
    fn list(&self, path: &[u8]) -> Result<Vec<Entry>, ()> {
        let mut entries = Vec::new();
        loop {
            let start = entries.len() as u32;
            let (total, given) = self
                .0
                .list(path, start, |e| {
                    entries.push(Entry {
                        name: e.name.to_vec(),
                        folder: e.kind == Kind::Folder,
                    })
                })
                .map_err(drop)?;
            if given == 0 || entries.len() >= total as usize || entries.len() >= dialog::MAX_ENTRIES
            {
                return Ok(entries);
            }
        }
    }
}

/// Serve picks until the compositor goes away. Returns the exit code.
pub fn run(host: &Host, link: Endpoint, files: Grantor) -> u32 {
    let _ = libtoren::debug_write("powerbox: serving picks\n");
    // The apps this powerbox granted something to, so their grants go
    // when they exit, or with the powerbox's compositor.
    let mut granted: Vec<u64> = Vec::new();
    let code = loop {
        let mut storage = [0u8; MAX_ENCODED];
        let Ok(mut message) = Message::new(&mut storage) else {
            break 1;
        };
        let Ok(len) = Request::Next.encode(message.buffer_mut()) else {
            break 1;
        };
        if message.set_len(len).is_err() {
            break 1;
        }
        match link.call(&mut message, Deadline::Never) {
            Ok(()) => {}
            Err(Error::PeerDead | Error::InvalidHandle | Error::CapRevoked) => break 0,
            Err(_) => break 1,
        }
        let mut caps = message.caps().map(OwnedHandle::from_received);
        let cap = caps.next();
        let extra = caps.next();
        drop(caps);
        if extra.is_some() {
            continue;
        }
        let Ok(event) = Event::decode(message.bytes()) else {
            continue;
        };
        if event.takes_capability() != cap.is_some() {
            continue;
        }
        match (event, cap) {
            (Event::AppGone(app), _) => {
                if let Some(at) = granted.iter().position(|&a| a == app) {
                    granted.swap_remove(at);
                    let _ = files.revoke_app(app);
                }
            }
            (Event::Job(job), Some(window)) => {
                let request = job.request;
                let (serial, app) = (job.serial, job.app);
                let name = String::from(job.texts.name);
                let label = String::from(job.texts.label);
                let filter = String::from(job.texts.filter);
                let dialog = Dialog::new(Volume(&files), request, &name, &label, &filter, START);
                let outcome = match host.window(window, None, dialog) {
                    Ok(dialog) => dialog.outcome().cloned(),
                    Err(_) => None,
                };
                let reason = match outcome {
                    // The window went away first: the compositor ended the pick.
                    None => PickEnd::Cancelled,
                    Some(Outcome::Cancelled) => PickEnd::Cancelled,
                    Some(outcome) => match deliver(
                        &link,
                        &files,
                        serial,
                        app,
                        request.kind,
                        request.write,
                        &outcome,
                    ) {
                        Ok(()) => {
                            if !granted.contains(&app) {
                                granted.push(app);
                            }
                            PickEnd::Done
                        }
                        Err(why) => {
                            let _ = libtoren::debug_write("powerbox: grant failed: ");
                            let _ = libtoren::debug_write(why);
                            let _ = libtoren::debug_write("\n");
                            PickEnd::Unavailable
                        }
                    },
                };
                if send(&link, &Request::End { serial, reason }, None).is_err() {
                    break 0;
                }
            }
            (Event::Job(_), None) => {}
        }
    };
    for app in granted {
        let _ = files.revoke_app(app);
    }
    code
}

/// Create a new file for a save, grant the chosen object to `app`, and
/// send it to the compositor.
fn deliver(
    link: &Endpoint,
    files: &Grantor,
    serial: u64,
    app: u64,
    kind: PickKind,
    write: bool,
    outcome: &Outcome,
) -> Result<(), &'static str> {
    let (path, object) = match outcome {
        Outcome::File { path, exists } => {
            if !exists {
                create(files, path).map_err(|_| "cannot create the file")?;
            }
            (path, ObjectKind::File)
        }
        Outcome::Folder { path } => (path, ObjectKind::Folder),
        Outcome::Cancelled => return Ok(()),
    };
    // A save always writes; an open or a folder as the app asked (the
    // compositor checked `files-rw` for that).
    let access = if write || kind == PickKind::SaveFile {
        Access::ReadWrite
    } else {
        Access::Read
    };
    let granted = files.grant(path, access, app).map_err(|_| "denied")?;
    let leaf = path.rsplit(|&b| b == b'/').next().unwrap_or(b"");
    let name = dialog::chosen_name(leaf);
    let chosen = Request::Chosen {
        serial,
        kind: object,
        name: &name,
    };
    // The capability moves with the call, delivered or not.
    let sent = send(link, &chosen, Some(granted.handle.handle()));
    core::mem::forget(granted.handle);
    if sent == Ok(Ok(())) {
        return Ok(());
    }
    // Never delivered: the grant must not outlive the pick.
    let _ = files.revoke(granted.id);
    Err("not delivered")
}

/// An empty file at `path` through a short-lived grant on its folder, so
/// an existing file is never truncated (`CREATE` refuses existing names).
fn create(files: &Grantor, path: &[u8]) -> Result<(), FileError> {
    let cut = path
        .iter()
        .rposition(|&b| b == b'/')
        .ok_or(FileError::InvalidName)?;
    let (folder, name) = (&path[..cut.max(1)], &path[cut + 1..]);
    let parent = files.grant(folder, Access::ReadWrite, SELF)?;
    let created = parent
        .handle
        .create(name, Kind::File, Access::Read)
        .map(drop);
    drop(parent);
    // Also removes the row `CREATE` made.
    let _ = files.revoke_app(SELF);
    created
}

fn send(
    link: &Endpoint,
    request: &Request<'_>,
    handle: Option<libtoren::Handle>,
) -> Result<Result<(), Failure>, Error> {
    let mut storage = [0u8; MAX_ENCODED];
    let mut message = Message::new(&mut storage)?;
    let len = request
        .encode(message.buffer_mut())
        .map_err(|_| Error::InvalidArgument)?;
    message.set_len(len)?;
    if let Some(handle) = handle {
        message.push_cap(handle)?;
    }
    link.call(&mut message, Deadline::Never)?;
    decode_answer(message.bytes()).map_err(|_| Error::InvalidArgument)
}
