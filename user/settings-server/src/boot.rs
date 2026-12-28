// SPDX-License-Identifier: MIT OR Apache-2.0
//! The settings that the kernel needs before the disk is unlocked: `toren/boot.conf` (ADR-0028, the boot tier), through
//! the partition server. The language and the keyboard layout are copied there. Which network cards may be used is kept
//! only there.

use crate::server::FILE_DEADLINE_NS;
use libtoren::wire::HEADER_SIZE;
use libtoren::{Deadline, Endpoint, Message, clock_get};
use toren_settings::{Key, Language, NetworkCards, Value, Values};

#[allow(dead_code)] // shared with the partition server
#[path = "../../block-protocol.rs"]
mod protocol;

const CARDS: &str = "cards";
/// More than any request or reply here.
const SMALL: usize = HEADER_SIZE + 32;

/// `None` when Toren was not started from a disk it is installed on.
#[derive(Clone, Copy)]
pub struct Boot(pub Option<Endpoint>);

impl Boot {
    /// What the file says now about the network cards, into `values`, and what `values` says about the rest into the file.
    pub fn start(self, values: &mut Values) {
        let mut buf = [0; SMALL];
        let cards = match self.ask(&mut buf, protocol::CONF_GET, &[CARDS]) {
            Some(b"shielded") => NetworkCards::Shielded,
            Some(_) => NetworkCards::All,
            None => NetworkCards::Unknown,
        };
        values[Key::NetworkCards as usize] = Value::NetworkCards(cards);
        if cards != NetworkCards::Unknown {
            for key in [Key::Language, Key::Keymap] {
                self.save(values[key as usize]);
            }
        }
    }

    /// Whether `value` is in the file now.
    pub fn save(self, value: Value) -> bool {
        let (key, text) = match value {
            Value::Language(Language::English) => ("lang", Some("en")),
            Value::Language(Language::Swedish) => ("lang", Some("sv")),
            Value::Language(Language::Auto) => ("lang", None),
            Value::Keymap(keymap) => ("keymap", keymap.code()),
            Value::NetworkCards(NetworkCards::All) => (CARDS, Some("all")),
            Value::NetworkCards(NetworkCards::Shielded) => (CARDS, Some("shielded")),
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
