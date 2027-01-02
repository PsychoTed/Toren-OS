// SPDX-License-Identifier: MIT OR Apache-2.0
//! The file service, asked for a folder: `/apps`. `driver-service` has this file too.

use crate::disk::{BROKEN, Files, Folder, put};
use crate::protocol::{self, FAILURE, SHARED_BYTES, TREE_WRITE_SHARED};
use libtoren::wire::{HEADER_SIZE, MAX_MESSAGE};
use libtoren::{
    Deadline, Endpoint, Message, Notification, OwnedHandle, clock_get, flags, mem_create,
    mem_map_object, mem_unmap, rights, window,
};
use toren_packages::{Error, Node, Result};

/// Saving can take a while on a slow disk.
const PATIENCE: u64 = 120_000_000_000;
/// How long the folder may be taken before somebody else is changing the apps.
const TAKEN: u64 = 3_000_000_000;
/// Between two questions whether it still is.
const AGAIN: u64 = 20_000_000;
/// Where [`Shared`] is, above what `service.rs` maps.
const SHARED_AT: u64 = 0x7000_0000;

/// The endpoint for the folder.
pub struct Service {
    endpoint: Endpoint,
    /// If it is this program's own: for as long as it does something. The next one can have the folder afterwards.
    _own: Option<OwnedHandle>,
    shared: Way,
}

/// Memory that the file service reads what is written from.
enum Way {
    NotYet,
    Is(Shared),
    /// Not through this endpoint, or there is no memory.
    Not,
}

struct Shared {
    at: u64,
    /// The file service's: only to read.
    lent: OwnedHandle,
}

impl Shared {
    fn new() -> Option<Shared> {
        let memory = mem_create(SHARED_BYTES.div_ceil(4096) as u64).ok()?;
        let access = rights::READ | rights::MAP;
        let lent = memory.handle().derive(access, flags::TRANSFERABLE).ok()?;
        let at = window(SHARED_AT);
        // SAFETY: nothing else is mapped there but another `Shared`, and then this fails.
        unsafe { mem_map_object(memory.handle(), at, true) }.ok()?;
        Some(Shared { at, lent })
    }

    /// Has the file service write `data`, which fits. `None`: it did not understand.
    fn write(&mut self, to: Endpoint, file: Node, offset: u64, data: &[u8]) -> Option<Result<()>> {
        const REQUEST: usize = 20;
        // SAFETY: mapped since `new`, writable and as long as the largest piece, and the file service reads it only while
        // it answers a request.
        unsafe { core::ptr::copy_nonoverlapping(data.as_ptr(), self.at as *mut u8, data.len()) };
        let mut bytes = [0; HEADER_SIZE + REQUEST];
        let size = protocol::encode(&mut bytes, TREE_WRITE_SHARED, REQUEST).ok()?;
        let payload = &mut bytes[HEADER_SIZE..size];
        payload[..8].copy_from_slice(&file.to_le_bytes());
        payload[8..16].copy_from_slice(&offset.to_le_bytes());
        payload[16..].copy_from_slice(&(data.len() as u32).to_le_bytes());
        let mut message = Message::new(&mut bytes).ok()?;
        message.set_len(size).ok()?;
        message.push_cap(self.lent.handle()).ok()?;
        let deadline = Deadline::At(now().ok()?.saturating_add(PATIENCE));
        to.call(&mut message, deadline).ok()?;
        let answer = protocol::decode(message.bytes()).ok()?;
        let written = answer.payload.get(8..).and_then(<[u8]>::first_chunk);
        match (answer.op, written, answer.payload.first_chunk()) {
            // If it is less, the same again in requests tells why.
            (TREE_WRITE_SHARED, Some(written), _) => {
                (u32::from_le_bytes(*written) as usize == data.len()).then_some(Ok(()))
            }
            (FAILURE, _, Some(code)) if *code != protocol::ERR_MALFORMED.to_le_bytes() => {
                Some(Err(Error::Disk(u32::from_le_bytes(*code))))
            }
            _ => None,
        }
    }
}

impl Drop for Shared {
    fn drop(&mut self) {
        // SAFETY: mapped in `new`, and there are no references.
        let _ = unsafe { mem_unmap(self.at, SHARED_BYTES as u64) };
    }
}

impl Service {
    /// It came with the folder's number.
    pub fn new(endpoint: Endpoint) -> Self {
        Service {
            endpoint,
            _own: None,
            shared: Way::NotYet,
        }
    }
}

/// The last of `folders` from the file service, as a service has it. Each is made if it is not there.
pub fn open(files: Endpoint, folders: &[&[u8]]) -> Result<Folder<Service>> {
    let (own, root) = take(files, folders)?;
    let service = Service {
        endpoint: Endpoint(own.handle()),
        _own: Some(own),
        shared: Way::NotYet,
    };
    Ok(Folder::new(service, root))
}

/// The same: the way to it, which nobody else gets meanwhile, and its number.
pub fn take(files: Endpoint, folders: &[&[u8]]) -> Result<(OwnedHandle, Node)> {
    let mut buffer = [0; MAX_MESSAGE];
    for path in folders {
        let end = put(&mut buffer, &[path])?;
        match ask(files, protocol::MKDIR, &mut buffer, end) {
            Ok(_) | Err(Error::Disk(protocol::ERR_EXISTS)) => {}
            Err(error) => return Err(error),
        }
    }
    let path = folders.last().ok_or(BROKEN)?;
    // The file service hears on a thread of its own that this program's last endpoint is gone, so the folder can still be
    // taken by that one.
    let until = now()?.saturating_add(TAKEN);
    loop {
        let end = put(&mut buffer, &[path])?;
        match ask(files, protocol::TREE, &mut buffer, end) {
            Ok((answer, own)) => {
                let root = u64::from_le_bytes(*answer.first_chunk().ok_or(BROKEN)?);
                return Ok((own.ok_or(BROKEN)?, root));
            }
            Err(Error::Disk(protocol::ERR_BUSY)) if now()? < until => pause(AGAIN)?,
            Err(error) => return Err(error),
        }
    }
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

    fn write(&mut self, file: Node, offset: u64, data: &[u8]) -> Option<Result<()>> {
        if let Way::NotYet = self.shared {
            self.shared = Shared::new().map_or(Way::Not, Way::Is);
        }
        let Way::Is(shared) = &mut self.shared else {
            return None;
        };
        let mut at = offset;
        for piece in data.chunks(SHARED_BYTES) {
            match shared.write(self.endpoint, file, at, piece) {
                Some(Ok(())) => at = at.saturating_add(piece.len() as u64),
                Some(Err(error)) => return Some(Err(error)),
                None => {
                    self.shared = Way::Not;
                    return None;
                }
            }
        }
        Some(Ok(()))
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
