// SPDX-License-Identifier: MIT OR Apache-2.0
//! The settings that the kernel needs before the disk is unlocked: `toren/boot.conf` (ADR-0028, the boot tier), through
//! the partition server. The language and the keyboard layout are copied there. The protections
//! that a user may choose (`toren_settings::KEYS`) are kept only there.

use crate::server::FILE_DEADLINE_NS;
use libtoren::wire::HEADER_SIZE;
use libtoren::{Deadline, Endpoint, Message, clock_get};
use toren_settings::{
    Barrier, Branches, KEYS, Key, Language, NetworkCards, Threads, Value, Values,
};

#[allow(dead_code)] // shared with the partition server
#[path = "../../block-protocol.rs"]
mod protocol;

/// More than any request or reply here.
const SMALL: usize = HEADER_SIZE + 32;

/// `None` when Toren was not started from a disk it is installed on.
#[derive(Clone, Copy)]
pub struct Boot(pub Option<Endpoint>);

impl Boot {
    /// What the file says now about the protections, into `values`, and what `values` says about the rest into the file.
    pub fn start(self, values: &mut Values) {
        let mut answers = false;
        for key in KEYS {
            let mut buf = [0; SMALL];
            let Some(name) = name(key) else { continue };
            values[key as usize] = match self.ask(&mut buf, protocol::CONF_GET, &[name]) {
                Some(text) => {
                    answers = true;
                    protection(key, text)
                }
                None => key.default_value(),
            };
        }
        if answers {
            for key in [Key::Language, Key::Keymap] {
                self.save(values[key as usize]);
            }
        }
    }

    /// Whether `value` is in the file now.
    pub fn save(self, value: Value) -> bool {
        let Some(key) = name(value.key()) else {
            return false;
        };
        let text = match value {
            Value::Language(Language::English) => Some("en"),
            Value::Language(Language::Swedish) => Some("sv"),
            Value::Language(Language::Auto) => None,
            Value::Keymap(keymap) => keymap.code(),
            Value::NetworkCards(NetworkCards::All) => Some("all"),
            Value::NetworkCards(NetworkCards::Shielded) => Some("shielded"),
            Value::Threads(Threads::Guard) => Some("guard"),
            Value::Threads(Threads::One) => Some("one"),
            Value::Threads(Threads::Apart) => Some("apart"),
            Value::Threads(Threads::Shared) => Some("shared"),
            Value::Barrier(Barrier::On) => Some("on"),
            Value::Barrier(Barrier::Off) => Some("off"),
            Value::Branches(Branches::All) => Some("all"),
            Value::Branches(Branches::Guard) => Some("guard"),
            Value::Branches(Branches::Off) => Some("off"),
            _ => return false,
        };
        // Not chosen: the file says what the installation gave.
        let Some(text) = text else { return true };
        let mut buf = [0; SMALL];
        self.ask(&mut buf, protocol::CONF_SET, &[key, "=", text])
            .is_some()
    }

    fn ask<'a>(self, buf: &'a mut [u8; SMALL], op: u32, parts: &[&str]) -> Option<&'a [u8]> {
        let endpoint = self.0?;
        let mut at = HEADER_SIZE;
        for part in parts {
            buf.get_mut(at..at + part.len())?
                .copy_from_slice(part.as_bytes());
            at += part.len();
        }
        let size = protocol::encode(buf, op, at - HEADER_SIZE).ok()?;
        let mut message = Message::new(buf).ok()?;
        message.set_len(size).ok()?;
        let deadline = Deadline::At(clock_get().ok()?.saturating_add(FILE_DEADLINE_NS));
        endpoint.call(&mut message, deadline).ok()?;
        let mut caps = false;
        for handle in message.caps() {
            let _ = handle.close();
            caps = true;
        }
        let len = message.bytes().len();
        let reply = protocol::decode(&buf[..len]).ok()?;
        (reply.op == protocol::OK && !caps).then_some(reply.payload)
    }
}

/// The name in the file.
fn name(key: Key) -> Option<&'static str> {
    Some(match key {
        Key::Language => "lang",
        Key::Keymap => "keymap",
        Key::NetworkCards => "cards",
        Key::SecurityThreads => "threads",
        Key::SecurityBarrier => "barrier",
        Key::SecurityBranches => "branches",
        _ => return None,
    })
}

/// How the kernel takes the text in the file: no line, or one it does not know, is as if nobody had chosen.
fn protection(key: Key, text: &[u8]) -> Value {
    match (key, text) {
        (Key::NetworkCards, b"shielded") => Value::NetworkCards(NetworkCards::Shielded),
        (Key::NetworkCards, _) => Value::NetworkCards(NetworkCards::All),
        (Key::SecurityThreads, b"one") => Value::Threads(Threads::One),
        (Key::SecurityThreads, b"apart") => Value::Threads(Threads::Apart),
        (Key::SecurityThreads, b"shared") => Value::Threads(Threads::Shared),
        (Key::SecurityThreads, _) => Value::Threads(Threads::Guard),
        (Key::SecurityBarrier, b"off") => Value::Barrier(Barrier::Off),
        (Key::SecurityBarrier, _) => Value::Barrier(Barrier::On),
        (Key::SecurityBranches, b"all") => Value::Branches(Branches::All),
        (Key::SecurityBranches, b"off") => Value::Branches(Branches::Off),
        (Key::SecurityBranches, _) => Value::Branches(Branches::Guard),
        (key, _) => key.default_value(),
    }
}
