// SPDX-License-Identifier: MIT OR Apache-2.0
//! The file with the remembered networks, through `tfs-secrets` (ADR-0048). Only this program has that endpoint.

use super::known::{FILE_MAX, Known};
use super::login::wipe;
use super::tfs_protocol as files;
use libtoren::wire::{HEADER_SIZE, header};
use libtoren::{Deadline, Endpoint, Handle, Message, clock_get};

const FILE: &[u8] = b"/system/secrets/wifi";
/// From the top.
const DIRECTORIES: [&[u8]; 2] = [b"/system", b"/system/secrets"];
/// The guest stands still meanwhile, and the file service answers in milliseconds.
const ANSWER_NS: u64 = 5_000_000_000;
/// The offset, the length of the path and the path, before what is written.
const WRITE_HEAD: usize = 8 + 2 + FILE.len();
const BUFFER: usize = HEADER_SIZE + WRITE_HEAD + FILE_MAX;

/// An error code of `../../tfs-protocol.rs`.
pub type Code = u32;

#[derive(Clone, Copy)]
pub struct Store(Endpoint);

impl Store {
    pub fn new(service: Handle) -> Self {
        Self(Endpoint(service))
    }

    /// One call. The answer is handed to `take`, and nothing is left of either.
    fn call<T>(self, op: u32, parts: &[&[u8]], take: impl FnOnce(&[u8]) -> T) -> Result<T, Code> {
        let mut buffer = [0; BUFFER];
        let result = self.call_in(&mut buffer, op, parts, take);
        wipe(&mut buffer);
        result
    }

    fn call_in<T>(
        self,
        buffer: &mut [u8; BUFFER],
        op: u32,
        parts: &[&[u8]],
        take: impl FnOnce(&[u8]) -> T,
    ) -> Result<T, Code> {
        let broken = files::ERR_INTERNAL;
        let mut at = HEADER_SIZE;
        for part in parts {
            buffer
                .get_mut(at..at + part.len())
                .ok_or(broken)?
                .copy_from_slice(part);
            at += part.len();
        }
        let length = header(
            buffer,
            files::PROTOCOL,
            files::VERSION,
            op,
            0,
            at - HEADER_SIZE,
        )
        .map_err(|_| broken)?;
        let mut message = Message::new(buffer).map_err(|_| broken)?;
        message.set_len(length).map_err(|_| broken)?;
        let end = Deadline::At(clock_get().map_err(|_| broken)?.saturating_add(ANSWER_NS));
        self.0.call(&mut message, end).map_err(|_| broken)?;
        for cap in message.caps() {
            let _ = cap.close();
        }
        let packet = files::decode(message.bytes()).map_err(|_| broken)?;
        match packet.op {
            files::FAILURE => Err(packet.payload.try_into().map_or(broken, u32::from_le_bytes)),
            answer if answer == op => Ok(take(packet.payload)),
            _ => Err(broken),
        }
    }

    pub fn load(self) -> Result<Known, Code> {
        let read = self.call(files::READ, &[&0u64.to_le_bytes(), FILE], |answer| {
            Known::read(|out| {
                let file = answer.get(8..).unwrap_or(&[]);
                let length = file.len().min(out.len());
                out[..length].copy_from_slice(&file[..length]);
                length
            })
        });
        match read {
            Err(files::ERR_NOT_FOUND) => Ok(Known::new()),
            read => read,
        }
    }

    /// What the files are on: a `STATE_*`.
    pub fn state(self) -> Result<u8, Code> {
        self.call(files::POOL_STATE, &[], |answer| answer.first().copied())?
            .ok_or(files::ERR_INTERNAL)
    }

    /// Whether anything can be kept here. Makes the directory for it.
    pub fn prepare(self) -> Result<(), Code> {
        for path in DIRECTORIES {
            match self.call(files::MKDIR, &[path], |_| ()) {
                Ok(()) | Err(files::ERR_EXISTS) => {}
                Err(code) => return Err(code),
            }
        }
        Ok(())
    }

    /// All of it or nothing: the file service writes one request in one transaction.
    pub fn save(self, known: &Known) -> Result<(), Code> {
        self.prepare()?;
        let length = (FILE.len() as u16).to_le_bytes();
        let parts = [&0u64.to_le_bytes()[..], &length, FILE, known.bytes()];
        self.call(files::WRITE, &parts, |_| ())
    }
}
