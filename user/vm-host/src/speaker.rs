// SPDX-License-Identifier: MIT OR Apache-2.0
//! The connection to `sound-service` (docs/SOUND.md): offers it the guest's sound controller, and again when the service was
//! started again.

use crate::feed::{FORMAT, Feed, News};
use crate::host::say;
use crate::link_device::{Connection, Peer, Terms};
use crate::memory::Memory;
use crate::port::Port;
use crate::sound_protocol as sp;
use crate::sound_ring::{PAGES, Reader, SIGNAL};
use libtoren::{Endpoint, Error, Handle, Notification};

const TERMS: Terms = Terms {
    protocol: sp::LINK_PROTOCOL,
    version: sp::LINK_VERSION,
    attach: sp::ATTACH,
    pages: PAGES,
    busy: sp::ERR_BUSY,
};
const _: () = assert!(sp::OK == 0 && sp::FAILURE == u32::MAX);
/// Between two attempts, and how often to look whether the service still runs.
const LOOK_NS: u64 = 1_000_000_000;

pub struct Speaker {
    peer: Peer,
    service: Option<(Reader, Connection)>,
    feed: Feed,
    look: u64,
    /// One line, not one per attempt.
    refused: bool,
}

impl Speaker {
    /// `windows`: see [`Peer`].
    pub fn new(service: Handle, wake: Notification, windows: [u64; 2]) -> Self {
        Self {
            peer: Peer {
                service: Endpoint(service),
                wake,
                windows,
                terms: TERMS,
            },
            service: None,
            feed: Feed::new(),
            look: 0,
            refused: false,
        }
    }

    /// Moves the sound. An error means that the guest is of no use any more.
    pub fn exchange(
        &mut self,
        port: &mut Port,
        ram: &mut impl Memory,
        now: u64,
    ) -> Result<(), Error> {
        if now >= self.look {
            self.look = now.saturating_add(LOOK_NS);
            let there = |bell: &Connection| Notification(bell.bell.handle()).is_heard();
            if self.service.as_ref().is_some_and(|(_, c)| !there(c)) {
                self.leave("has ended");
            }
            if self.service.is_none() {
                self.attach();
            }
        }
        let reader = self.service.as_mut().map(|(reader, _)| reader);
        let before = reader.as_ref().and_then(|reader| reader.waiting().ok());
        let news = self.feed.exchange(port, ram, reader, now);
        if let Some((reader, connection)) = &self.service
            && reader.waiting().ok() != before
        {
            // If it is gone, the next look finds that out.
            let _ = Notification(connection.bell.handle()).signal(SIGNAL);
        }
        match news {
            Ok(None) => {}
            Ok(Some(News::Rests(r))) => say(format_args!(
                "vm-host: sound rests: {} played, {} missed, {} starved; from interrupt to program: mean {} us, 99.9 % {}, worst {}\n",
                r.played, r.missed, r.starved, r.mean, r.p999, r.worst
            )),
            Ok(Some(News::Failed(error))) => {
                say(format_args!("vm-host: FAIL sound: error {error}\n"));
            }
            Ok(Some(News::Hangs)) => {
                say(format_args!("vm-host: the sound guest does not answer\n"));
                return Err(Error::TimedOut);
            }
            Err(_) => self.leave("broke the protocol"),
        }
        Ok(())
    }

    fn attach(&mut self) {
        match self.peer.attach(&FORMAT.period.to_le_bytes()) {
            Ok(connection) => {
                // SAFETY: both objects are mapped, zeroed when they were made, and unmapped only after the reader is gone.
                let reader = unsafe { Reader::new(connection.mine, connection.theirs) };
                self.service = Some((reader, connection));
                self.refused = false;
            }
            Err(error) => {
                // SAFETY: there is no reader.
                unsafe { self.peer.unmap() };
                if !core::mem::replace(&mut self.refused, true) {
                    say(format_args!(
                        "vm-host: the sound service does not take the controller: {error:?}\n"
                    ));
                }
            }
        }
    }

    fn leave(&mut self, why: &str) {
        self.service = None;
        // SAFETY: the reader is gone.
        unsafe { self.peer.unmap() };
        say(format_args!("vm-host: the sound service {why}\n"));
    }
}
