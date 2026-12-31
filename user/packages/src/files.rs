// SPDX-License-Identifier: MIT OR Apache-2.0
//! The file service, asked for the folder `/apps`.

use crate::disk::{BROKEN, Files, Folder, put};
use crate::protocol::{self, FAILURE};
use libtoren::wire::{HEADER_SIZE, MAX_MESSAGE};
use libtoren::{Deadline, Endpoint, Message, Notification, OwnedHandle, clock_get};
use toren_packages::{Error, Result};

/// Saving can take a while on a slow disk.
const PATIENCE: u64 = 120_000_000_000;
/// How long the folder may be taken before somebody else is changing the apps.
const TAKEN: u64 = 3_000_000_000;
/// Between two questions whether it still is.
const AGAIN: u64 = 20_000_000;

/// The endpoint for the folder.
pub struct Service {
    endpoint: Endpoint,
    /// If it is this program's own: for as long as it does something. The next one can have the folder afterwards.
    _own: Option<OwnedHandle>,
}

impl Service {
    /// It came with the folder's number.
    pub fn new(endpoint: Endpoint) -> Self {
        Service {
            endpoint,
            _own: None,
        }
    }
}

/// The folder from the file service, as the package service has it.
pub fn open(files: Endpoint) -> Result<Folder<Service>> {
    const APPS: &[u8] = b"/apps";
    let mut buffer = [0; MAX_MESSAGE];
    let end = put(&mut buffer, &[APPS])?;
    match ask(files, protocol::MKDIR, &mut buffer, end) {
        Ok(_) | Err(Error::Disk(protocol::ERR_EXISTS)) => {}
        Err(error) => return Err(error),
    }
    // The file service hears on a thread of its own that this program's last endpoint is gone, so the folder can still be
    // taken by that one.
    let until = now()?.saturating_add(TAKEN);
    let (root, own) = loop {
        let end = put(&mut buffer, &[APPS])?;
        match ask(files, protocol::TREE, &mut buffer, end) {
            Ok((answer, own)) => {
                let root = u64::from_le_bytes(*answer.first_chunk().ok_or(BROKEN)?);
                break (root, own.ok_or(BROKEN)?);
            }
            Err(Error::Disk(protocol::ERR_BUSY)) if now()? < until => pause(AGAIN)?,
            Err(error) => return Err(error),
        }
    };
    let service = Service {
        endpoint: Endpoint(own.handle()),
        _own: Some(own),
    };
    Ok(Folder::new(service, root))
}

fn now() -> Result<u64> {
    clock_get().map_err(|_| BROKEN)
}

fn pause(time: u64) -> Result<()> {
    let nobody = Notification::create().map_err(|_| BROKEN)?;
    let until = Deadline::At(now()?.saturating_add(time));
    match Notification(nobody.handle()).wait(until) {
        Ok(_) | Err(libtoren::Error::TimedOut) => Ok(()),
        Err(_) => Err(BROKEN),
    }
}

impl Files for Service {
    fn ask<'a>(
        &'a mut self,
        op: u32,
        buffer: &'a mut [u8; MAX_MESSAGE],
        end: usize,
    ) -> Result<&'a [u8]> {
        ask(self.endpoint, op, buffer, end).map(|(answer, _)| answer)
    }
}

/// With the answer comes its capability.
fn ask(
    service: Endpoint,
    op: u32,
    buffer: &mut [u8; MAX_MESSAGE],
    end: usize,
) -> Result<(&[u8], Option<OwnedHandle>)> {
    let size = protocol::encode(buffer, op, end - HEADER_SIZE).map_err(|_| BROKEN)?;
    let mut message = Message::new(buffer).map_err(|_| BROKEN)?;
    message.set_len(size).map_err(|_| BROKEN)?;
    let deadline = Deadline::At(now()?.saturating_add(PATIENCE));
    let sent = service.call(&mut message, deadline);
    sent.map_err(|_| BROKEN)?;
    let own = message.caps().map(OwnedHandle::from_received).last();
    let length = message.bytes().len();
    let answer = buffer.get(..length).ok_or(BROKEN)?;
    let answer = protocol::decode(answer).map_err(|_| BROKEN)?;
    if answer.op == op {
        return Ok((answer.payload, own));
    }
    match (answer.op, answer.payload.first_chunk()) {
        (FAILURE, Some(code)) => Err(Error::Disk(u32::from_le_bytes(*code))),
        _ => Err(BROKEN),
    }
}
