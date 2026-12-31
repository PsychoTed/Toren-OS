// SPDX-License-Identifier: MIT OR Apache-2.0
//! Whoever may name a Wi-Fi network (`../../wifi-protocol.rs`), the networks that are remembered (ADR-0048), and the
//! guest's port `wifi`.

use super::known::{Known, is_open};
use super::login::{Login, wipe};
use super::memory::Memory;
use super::port::Port;
use super::store::Store;
use super::tfs_protocol::{ERR_LOCKED, ERR_NOT_KEPT, STATE_OPEN_ENCRYPTED};
use super::wifi_protocol as wp;
use libtoren::wire::{HEADER_SIZE, Packet, header};
use libtoren::{Deadline, Endpoint, Error, Handle, Message, Notification, OwnedHandle};

pub struct Wifi {
    clients: Endpoint,
    login: Login,
    store: Option<Store>,
    /// Nothing was read yet: the disk was locked.
    unread: bool,
    /// The place in the list of the network that the guest has, if it came from there.
    place: Option<usize>,
    /// Toren may go on to the next remembered network. Not while the user waits for the one they named.
    on_its_own: bool,
    /// The frames take a cable.
    pub cable: bool,
    /// Nothing shields a card of the guest fully.
    exposed: bool,
}

impl Wifi {
    pub fn new(
        clients: Handle,
        wake: Notification,
        secrets: Option<Handle>,
        again: bool,
        exposed: bool,
    ) -> Result<Self, Error> {
        let clients = Endpoint(clients);
        clients.bind(Some((wake, 1)))?;
        Ok(Self {
            clients,
            login: Login::new(again),
            store: secrets.map(Store::new),
            unread: secrets.is_some(),
            place: None,
            on_its_own: false,
            cable: false,
            exposed,
        })
    }

    pub fn waits_for_disk(&self) -> bool {
        self.unread
    }

    /// Answers the shell before the guest runs. `true`: there is a network to join, or to look for.
    pub fn wanted(&mut self) -> Result<bool, Error> {
        while self.answer()? {}
        self.first_look();
        Ok(self.login.waits() || self.login.nearby.is_wanted())
    }

    /// The network that was used last, once the disk can be read, unless the user was faster.
    fn first_look(&mut self) {
        let Some(store) = self.store.filter(|_| self.unread) else {
            return;
        };
        match store.load() {
            Err(ERR_LOCKED) => {}
            Ok(known) => {
                self.unread = false;
                if !self.login.waits() {
                    self.join_place(&known, 0);
                    self.on_its_own = true;
                }
            }
            Err(_) => self.unread = false,
        }
    }

    fn join_place(&mut self, known: &Known, place: usize) -> bool {
        let Some(network) = known.networks().nth(place) else {
            return false;
        };
        let asked = self.login.ask(network);
        self.place = asked.then_some(place);
        asked
    }

    /// See [`Login::guest_starts`].
    pub fn guest_starts(&mut self) {
        self.login.guest_starts();
    }

    pub fn exchange(&mut self, port: &mut Port, ram: &mut impl Memory) -> Result<(), Error> {
        while self.answer()? {}
        self.first_look();
        if let Some(status) = self.login.exchange(port, ram) {
            self.news(status);
        }
        Ok(())
    }

    fn news(&mut self, status: u8) {
        let (Some(store), Some(place)) = (self.store, self.place) else {
            return;
        };
        match status {
            wp::JOINED => {
                self.on_its_own = true;
                if place != 0
                    && let Some(network) = self.login.joined()
                    && let Ok(mut known) = store.load()
                    && known.put_first(network)
                    && store.save(&known).is_ok()
                {
                    self.place = Some(0);
                }
            }
            wp::NOT_FOUND | wp::WRONG_PASSWORD if self.on_its_own => {
                if let Ok(known) = store.load() {
                    let count = known.networks().count();
                    // With one network the guest keeps looking for it by itself.
                    if count > 1 {
                        self.join_place(&known, (place + 1) % count);
                    }
                }
            }
            _ => {}
        }
    }

    fn join(&mut self, network: &[u8]) -> bool {
        let asked = self.login.ask(network);
        if asked {
            // The user's choice stands, also to leave.
            self.unread = false;
            self.place = None;
            self.on_its_own = false;
        }
        asked
    }

    fn join_known(&mut self, wanted: &[u8]) -> u8 {
        let Some(Ok(known)) = self.store.map(Store::load) else {
            return wp::UNKNOWN;
        };
        match known.find(wanted) {
            Some(place) if self.join_place(&known, place) => {
                self.unread = false;
                self.on_its_own = false;
                wp::KEPT
            }
            _ => wp::UNKNOWN,
        }
    }

    /// What would become of `REMEMBER` for the network `name`, before it is joined.
    fn can_remember(&self, name: &[u8]) -> u8 {
        let Some(store) = self.store else {
            return wp::NOT_SAVED;
        };
        match store.prepare().and_then(|()| store.load()) {
            Ok(known)
                if known.networks().count() == wp::REMEMBERED_MAX
                    && known.networks().all(|old| wp::name(old) != name) =>
            {
                wp::FULL
            }
            Ok(_) => possible(store),
            Err(ERR_NOT_KEPT) => wp::NO_DISK,
            Err(_) => wp::NOT_SAVED,
        }
    }

    /// `save` false: only says what would become of it.
    fn remember(&mut self, save: bool) -> u8 {
        let Some(network) = self.login.joined() else {
            return wp::UNKNOWN;
        };
        if is_open(network) {
            return wp::OPEN;
        }
        let Some(store) = self.store else {
            return wp::NOT_SAVED;
        };
        let mut known = match store.prepare().and_then(|()| store.load()) {
            Ok(known) => known,
            Err(ERR_NOT_KEPT) => return wp::NO_DISK,
            Err(_) => return wp::NOT_SAVED,
        };
        if known.networks().any(|old| old == network) {
            return wp::KEPT;
        }
        if !known.put_first(network) {
            return wp::FULL;
        }
        if !save {
            return possible(store);
        }
        if store.save(&known).is_err() {
            return wp::NOT_SAVED;
        }
        self.place = Some(0);
        self.on_its_own = true;
        wp::KEPT
    }

    /// The guest keeps the network until it is told to leave, or Toren starts again.
    fn forget(&mut self, wanted: &[u8]) -> u8 {
        let Some(store) = self.store else {
            return wp::NOT_SAVED;
        };
        let Ok(mut known) = store.load() else {
            return wp::NOT_SAVED;
        };
        if !known.forget(wanted) {
            return wp::UNKNOWN;
        }
        if store.save(&known).is_err() {
            return wp::NOT_SAVED;
        }
        // The places have changed.
        self.place = self
            .login
            .joined()
            .and_then(|network| known.find(wp::name(network)));
        wp::KEPT
    }

    /// The next call. `false`: none waits.
    fn answer(&mut self) -> Result<bool, Error> {
        const { assert!(wp::JOIN_MAX <= wp::NEARBY_MAX && wp::LIST_MAX <= wp::NEARBY_MAX) };
        let mut buffer = [0; HEADER_SIZE + wp::NEARBY_MAX];
        let mut message = Message::new(&mut buffer)?;
        let mut token = match self.clients.recv(&mut message, Deadline::Now) {
            Ok(token) => token,
            // Without memory it is taken later (DOS-343).
            Err(Error::TimedOut | Error::WouldBlock | Error::PeerDead | Error::NoMemory) => {
                return Ok(false);
            }
            Err(error) => return Err(error),
        };
        // Nobody has to send a capability along: those are closed.
        let caps = message.caps().map(OwnedHandle::from_received).count();
        let packet = Packet::decode(message.bytes()).ok().filter(|p| {
            (p.protocol, p.version, p.flags, caps) == (wp::PROTOCOL, wp::VERSION, 0, 0)
        });
        let mut reply = [0; wp::NEARBY_MAX];
        let mut byte = |value| {
            reply[0] = value;
            Some(1)
        };
        let length = match packet.map(|p| (p.op, p.payload)) {
            Some((wp::JOIN, network)) => self.join(network).then_some(0),
            Some((wp::STATUS, [])) => byte(self.login.status()),
            Some((wp::STATE, [])) => {
                let name = self.login.network();
                let cable = if self.cable { wp::CABLE } else { 0 };
                let exposed = if self.exposed { wp::EXPOSED } else { 0 };
                reply[0] = self.login.status() | cable | exposed;
                reply[1..=name.len()].copy_from_slice(name);
                Some(1 + name.len())
            }
            Some((wp::JOIN_KNOWN, name)) => byte(self.join_known(name)),
            Some((wp::REMEMBER, &[save @ 0..=1])) => byte(self.remember(save == 1)),
            Some((wp::CAN_REMEMBER, name)) => byte(self.can_remember(name)),
            Some((wp::FORGET, name)) => byte(self.forget(name)),
            Some((wp::LIST, [])) => match self.store.map(Store::load) {
                Some(Ok(known)) => reply.first_chunk_mut().map(|names| known.names(names)),
                // The disk is locked or failed.
                Some(Err(_)) => None,
                None => Some(0),
            },
            Some((wp::LOOK, [])) => {
                self.login.nearby.look();
                Some(0)
            }
            Some((wp::NEARBY, [])) => {
                let list = self.login.nearby.list();
                reply[..list.len()].copy_from_slice(list);
                Some(list.len())
            }
            _ => None,
        };
        // It may have held the password.
        wipe(&mut buffer);
        let op = if length.is_some() {
            wp::OK
        } else {
            wp::FAILURE
        };
        let payload = &reply[..length.unwrap_or(0)];
        let length = header(&mut buffer, wp::PROTOCOL, wp::VERSION, op, 0, payload.len())
            .map_err(|_| Error::InvalidArgument)?;
        buffer[HEADER_SIZE..length].copy_from_slice(payload);
        let mut message = Message::new(&mut buffer)?;
        message.set_len(length)?;
        // A caller that is gone gets no answer.
        let _ = token.reply(message);
        Ok(true)
    }
}

/// Whether the disk that keeps the passwords is encrypted.
fn possible(store: Store) -> u8 {
    match store.state() {
        Ok(STATE_OPEN_ENCRYPTED) => wp::POSSIBLE,
        Ok(_) => wp::POSSIBLE_PLAIN,
        Err(_) => wp::NOT_SAVED,
    }
}
