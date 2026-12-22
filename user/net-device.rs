// SPDX-License-Identifier: MIT OR Apache-2.0
//! The device's side of a link to `net-service` (`net-link.rs`, docs/NETWORK.md): attach when a card
//! comes, detach when it goes, and again when the service was restarted. A program includes this file next
//! to `net_link`, and moves the frames itself.

use super::net_link as nl;
use core::fmt::Arguments;
use libtoren::wire::{HEADER_SIZE, Packet, header};
use libtoren::{
    Deadline, Endpoint, Error, Handle, Message, Notification, OwnedHandle, clock_get, flags,
    mem_create, rights,
};

const PAGE: u64 = 4096;
/// The longest a call may hold up the caller: the USB driver also has a keyboard.
const CALL_NS: u64 = 200_000_000;
/// The pause after a failed attempt, doubled each time up to the second number.
const RETRY_NS: u64 = 1_000_000_000;
const RETRY_MAX_NS: u64 = 64_000_000_000;
/// The service has taken no frame for this long although some wait: it was started again and
/// does not know this link.
const SILENCE_NS: u64 = 3_000_000_000;

/// The network card there is now.
#[derive(Clone, Copy)]
pub struct Card {
    /// Another card has another number or address.
    pub number: u32,
    pub mac: [u8; 6],
    pub mtu: u16,
    pub carrier: bool,
}

/// The connection to `net-service`.
pub struct Link {
    program: &'static str,
    service: Endpoint,
    wake: Notification,
    /// Our object and the service's.
    windows: [u64; 2],
    attached: Option<Attached>,
    /// Number and address of the card it was made for.
    card: Option<(u32, [u8; 6])>,
    retry: u64,
    /// The pause after the last failed attempt, 0 when none has failed.
    pause: u64,
}

struct Attached {
    ring: nl::Ring,
    bell: OwnedHandle,
    carrier: Option<bool>,
    broken: bool,
    /// The service's counter while frames wait for it, and since when it stands still.
    silence: Option<(u32, u64)>,
    _mine: OwnedHandle,
    _theirs: OwnedHandle,
}

impl Link {
    /// `wake` is the notification that the service signals with [`nl::SIGNAL`]. `windows` are two free
    /// ranges in [`libtoren::window`]: `BYTES` for our object, and 48 MiB for the service's, because an
    /// object can be that large (docs/ABI.md). Nothing else in the program may use them.
    pub fn new(
        program: &'static str,
        service: Handle,
        wake: Notification,
        windows: [u64; 2],
    ) -> Self {
        Self {
            program,
            service: Endpoint(service),
            wake,
            windows,
            attached: None,
            card: None,
            retry: 0,
            pause: 0,
        }
    }

    /// Where received frames go. `None`: no link, drop them.
    pub fn ring(&mut self) -> Option<&mut nl::Ring> {
        self.attached.as_mut().map(|attached| &mut attached.ring)
    }

    /// The ring answered [`nl::Broken`]. The next [`service`](Self::service) connects again.
    pub fn break_off(&mut self) {
        if let Some(attached) = &mut self.attached {
            attached.broken = true;
        }
    }

    /// Attach or detach as cards come and go, and let `transmit` take what the service wants sent. Lowers
    /// `end` to the time it wants to be called again.
    pub fn service(
        &mut self,
        card: Option<Card>,
        now: u64,
        end: &mut u64,
        report: fn(Arguments<'_>),
        transmit: impl FnOnce(&mut nl::Ring) -> Result<(), nl::Broken>,
    ) {
        let key = card.map(|card| (card.number, card.mac));
        if key != self.card {
            if self.detach() {
                let _ = self.call(nl::DETACH, &[], None);
            }
            self.card = key;
            self.retry = 0;
            self.pause = 0;
        }
        let Some(card) = card else {
            return;
        };
        if self.attached.is_none() {
            if now < self.retry {
                *end = (*end).min(self.retry);
                return;
            }
            match self.attach(card) {
                Ok(attached) => {
                    self.attached = Some(attached);
                    self.pause = 0;
                }
                Err(error) => {
                    self.unmap();
                    // One line, not one per try.
                    if self.pause == 0 {
                        report(format_args!(
                            "{}: network service does not take the adapter: {error:?}\n",
                            self.program
                        ));
                    }
                    self.pause = (self.pause * 2).clamp(RETRY_NS, RETRY_MAX_NS);
                    self.retry = now.saturating_add(self.pause);
                    *end = (*end).min(self.retry);
                    return;
                }
            }
        }
        let Some(attached) = &mut self.attached else {
            return;
        };
        if attached.carrier != Some(card.carrier) {
            attached.carrier = Some(card.carrier);
            attached.ring.set_carrier(card.carrier);
        }
        attached.broken |= transmit(&mut attached.ring).is_err();
        if attached.ring.take_signal() {
            attached.broken |= Notification(attached.bell.handle())
                .signal(nl::SIGNAL)
                .is_err();
        }
        attached.silence = attached.ring.untaken().map(|taken| match attached.silence {
            Some((before, since)) if before == taken => (taken, since),
            _ => (taken, now),
        });
        if let Some((_, since)) = attached.silence {
            let limit = since.saturating_add(SILENCE_NS);
            attached.broken |= now >= limit;
            *end = (*end).min(limit);
        }
        if attached.broken {
            report(format_args!(
                "{}: network service lost, connecting again\n",
                self.program
            ));
            self.detach();
            self.retry = now;
            *end = now;
        }
    }

    /// Ends the link on this side. `false`: there was none.
    fn detach(&mut self) -> bool {
        let attached = self.attached.take().is_some();
        if attached {
            self.unmap();
        }
        attached
    }

    /// Only without a ring.
    fn unmap(&self) {
        for window in self.windows {
            // SAFETY: only the ring used these ranges, and it is gone or never existed. Pages that are
            // not mapped are skipped.
            let _ = unsafe { libtoren::mem_unmap(libtoren::window(window), nl::BYTES as u64) };
        }
    }

    fn attach(&self, card: Card) -> Result<Attached, Error> {
        let [mine_at, theirs_at] = self.windows.map(libtoren::window);
        let mine = mem_create(nl::PAGES)?;
        // SAFETY: the range is reserved for our object and free: the previous link is gone.
        unsafe { libtoren::mem_map_object(mine.handle(), mine_at, true)? };
        let mut request = [0; nl::ATTACH_BYTES];
        request[..6].copy_from_slice(&card.mac);
        request[6..8].copy_from_slice(&nl::ETHERNET.to_le_bytes());
        request[8..].copy_from_slice(&u32::from(card.mtu).to_le_bytes());
        let share = |handle: Handle, rights| handle.derive(rights, flags::TRANSFERABLE);
        let caps = [
            share(mine.handle(), rights::READ | rights::MAP)?,
            share(self.wake.0, rights::SEND)?,
        ];
        let (Some(theirs), Some(bell)) = self.call(nl::ATTACH, &request, Some(caps))? else {
            return Err(Error::InvalidArgument);
        };
        // SAFETY: the range is reserved for the service's object (see `new`) and free.
        let pages = unsafe { libtoren::mem_map_object(theirs.handle(), theirs_at, false)? };
        if pages != nl::PAGES {
            // SAFETY: just mapped, and nothing uses it.
            let _ = unsafe { libtoren::mem_unmap(theirs_at, pages * PAGE) };
            return Err(Error::InvalidArgument);
        }
        // SAFETY: both objects are mapped, `BYTES` long, and unmapped only after the ring is
        // gone.
        let ring = unsafe { nl::Ring::new(mine_at as *mut u8, theirs_at as *const u8) };
        Ok(Attached {
            ring,
            bell,
            carrier: None,
            broken: false,
            silence: None,
            _mine: mine,
            _theirs: theirs,
        })
    }

    /// One call to the service: the two capabilities of an answer to `ATTACH`.
    #[allow(clippy::type_complexity)]
    fn call(
        &self,
        op: u32,
        payload: &[u8],
        caps: Option<[OwnedHandle; 2]>,
    ) -> Result<(Option<OwnedHandle>, Option<OwnedHandle>), Error> {
        let mut buffer = [0; HEADER_SIZE + nl::ATTACH_BYTES];
        let length = header(&mut buffer, nl::PROTOCOL, nl::VERSION, op, 0, payload.len())
            .map_err(|_| Error::InvalidArgument)?;
        buffer[HEADER_SIZE..length].copy_from_slice(payload);
        let mut message = Message::new(&mut buffer)?;
        message.set_len(length)?;
        for cap in caps.iter().flatten() {
            message.push_cap(cap.handle())?;
        }
        let end = clock_get()?.saturating_add(CALL_NS);
        self.service.call(&mut message, Deadline::At(end))?;
        let mut received = message.caps().map(OwnedHandle::from_received);
        let answer = (received.next(), received.next());
        received.for_each(drop);
        match Packet::decode(message.bytes()) {
            Ok(p)
                if (p.protocol, p.version, p.op) == (nl::PROTOCOL, nl::VERSION, nl::OK)
                    && p.payload.is_empty() =>
            {
                Ok(answer)
            }
            Ok(p) if p.op == nl::FAILURE && p.payload == nl::ERR_BUSY.to_le_bytes() => {
                Err(Error::WouldBlock)
            }
            _ => Err(Error::InvalidArgument),
        }
    }
}
