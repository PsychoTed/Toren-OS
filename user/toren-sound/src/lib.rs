// SPDX-License-Identifier: MIT OR Apache-2.0
//! What a program needs to play sound and to set the volume, through the capability `sound` (docs/SOUND.md). It needs no heap.
//! Sound is 48000 frames a second, a signed 16-bit sample for the left and one for the right.

#![cfg_attr(not(test), no_std)]

#[path = "../../link-device.rs"]
mod link_device;
#[path = "../../sound-protocol.rs"]
#[allow(dead_code)] // the service's side
pub mod protocol;
#[path = "../../sound-ring.rs"]
#[allow(dead_code)] // the service's side
mod ring;

use libtoren::{Deadline, Endpoint, Error, Notification, OwnedHandle};
use link_device::{Connection, Peer, Terms};
pub use protocol::Volume;
pub use ring::{FRAMES, Frame, RATE, SIGNAL};

const TERMS: Terms = Terms {
    protocol: protocol::PROTOCOL,
    version: protocol::VERSION,
    attach: protocol::PLAY,
    pages: ring::PAGES,
    busy: protocol::ERR_BUSY,
};
const _: () = assert!(protocol::OK == 0 && protocol::FAILURE == u32::MAX);

/// What one program plays. Dropping it cuts off what has not been played yet: see [`Stream::end`].
pub struct Stream {
    writer: ring::Writer,
    connection: Connection,
    peer: Peer,
    /// Its own, unless [`Stream::open_with`] got one.
    _wake: Option<OwnedHandle>,
}

impl Stream {
    /// `windows`: two free ranges in [`libtoren::window`], 64 KiB each. Nothing else in the program may use them.
    /// `WouldBlock`: too many programs play already.
    pub fn open(service: Endpoint, windows: [u64; 2]) -> Result<Self, Error> {
        let own = Notification::create()?;
        let mut stream = Self::open_with(service, windows, Notification(own.handle()))?;
        stream._wake = Some(own);
        Ok(stream)
    }

    /// For a program that waits for other things too: the service raises [`SIGNAL`] in `wake` when it has taken some. `wake`
    /// must stay as long as this does.
    pub fn open_with(
        service: Endpoint,
        windows: [u64; 2],
        wake: Notification,
    ) -> Result<Self, Error> {
        let peer = Peer {
            service,
            wake,
            windows,
            terms: TERMS,
        };
        let connection = peer.attach(&[]).inspect_err(|_| {
            // SAFETY: there is no connection.
            unsafe { peer.unmap() }
        })?;
        // SAFETY: both objects are mapped, zeroed when they were made, and unmapped only when the stream is dropped.
        let writer = unsafe { ring::Writer::new(connection.mine, connection.theirs) };
        Ok(Self {
            writer,
            connection,
            peer,
            _wake: None,
        })
    }

    /// Takes as much as there is room for, at most 171 ms ahead, and answers how much that was.
    pub fn write(&mut self, sound: &[Frame]) -> Result<usize, Error> {
        let count = self
            .writer
            .write(sound)
            .map_err(|_| Error::InvalidArgument)?;
        if count > 0 {
            self.signal()?;
        }
        Ok(count)
    }

    /// Frames that the service has not taken yet.
    pub fn queued(&self) -> Result<u32, Error> {
        self.writer.queued().map_err(|_| Error::InvalidArgument)
    }

    /// Sleeps until the service has taken some. `PeerDead`: it has ended.
    pub fn wait(&self, until: Deadline) -> Result<(), Error> {
        // A signal is taken also when nobody is there to hear it.
        if !Notification(self.connection.bell.handle()).is_heard() {
            return Err(Error::PeerDead);
        }
        self.signal()?;
        self.peer.wake.wait(until).map(|_| ())
    }

    /// Nothing comes after what is written. It is played to its end when [`queued`](Self::queued) is 0.
    pub fn end(&self) -> Result<(), Error> {
        self.writer.set_flags(ring::ENDED);
        self.signal()
    }

    fn signal(&self) -> Result<(), Error> {
        Notification(self.connection.bell.handle()).signal(ring::SIGNAL)
    }
}

impl Drop for Stream {
    fn drop(&mut self) {
        let _ = self.end();
        // SAFETY: the writer is not used after this.
        unsafe { self.peer.unmap() };
    }
}

fn ask(service: Endpoint, op: u32, payload: &[u8], reply: &mut [u8]) -> Result<usize, u32> {
    let mut buffer = [0; libtoren::wire::HEADER_SIZE + 9];
    let kind = (protocol::PROTOCOL, protocol::VERSION, op);
    toren_net::call(service, kind, payload, reply, &mut buffer)
}

/// A capability that may only play, for a program that the caller starts, and the badge for [`silence`]. The caller has to be allowed
/// everything.
pub fn player(service: Endpoint) -> Result<(u64, OwnedHandle), u32> {
    let kind = (protocol::PROTOCOL, protocol::VERSION, protocol::PLAYER);
    let mut buffer = [0; libtoren::wire::HEADER_SIZE + 8];
    let mut badge = [0; 8];
    match toren_net::call_with(service, kind, &[], None, &mut badge, &mut buffer)? {
        (8, Some(player)) => Ok((u64::from_le_bytes(badge), player)),
        _ => Err(toren_net::BROKEN),
    }
}

/// Whether what the [`player`] with this badge plays is thrown away instead of heard. Counts at once.
pub fn silence(service: Endpoint, player: u64, silent: bool) -> Result<(), u32> {
    let mut payload = [0; 9];
    payload[..8].copy_from_slice(&player.to_le_bytes());
    payload[8] = silent.into();
    ask(service, protocol::SILENCE, &payload, &mut []).map(|_| ())
}

/// How loud everything is, and whether there is something to play on. An error is one of [`protocol`]'s, or
/// [`toren_net::BROKEN`].
pub fn volume(service: Endpoint) -> Result<(Volume, bool), u32> {
    let mut reply = [0; 3];
    match (ask(service, protocol::VOLUME, &[], &mut reply)?, reply) {
        (3, [percent, muted, there @ 0..=1]) => Volume::decode([percent, muted])
            .map(|volume| (volume, there == 1))
            .ok_or(toren_net::BROKEN),
        _ => Err(toren_net::BROKEN),
    }
}

pub fn set_volume(service: Endpoint, volume: Volume) -> Result<(), u32> {
    ask(service, protocol::SET_VOLUME, &volume.encode(), &mut []).map(|_| ())
}
