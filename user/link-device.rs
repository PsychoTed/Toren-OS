// SPDX-License-Identifier: MIT OR Apache-2.0
//! How a device driver connects to the program that uses its device: one call, after which each side owns one
//! shared object that only it can write, and signals the other's notification. `net-device.rs` (to `net-service`)
//! and the USB driver (to the driver VM) include this file.

use libtoren::wire::{HEADER_SIZE, Packet, header};
use libtoren::{
    Deadline, Endpoint, Error, Handle, Message, Notification, OwnedHandle, clock_get, flags,
    mem_create, rights,
};

const PAGE: u64 = 4096;
/// The longest a call may hold up the caller: the USB driver also has a keyboard.
const CALL_NS: u64 = 200_000_000;
/// The longest request.
const REQUEST: usize = 16;

/// The numbers of one such protocol. Its replies are `OK` = 0 and `FAILURE` = all ones with a `u32` code.
#[derive(Clone, Copy)]
pub struct Terms {
    pub protocol: u16,
    pub version: u16,
    pub attach: u32,
    /// Each side's object.
    pub pages: u64,
    /// The code for "another device is attached".
    pub busy: u32,
}

const OK: u32 = 0;
const FAILURE: u32 = 0xffff_ffff;

/// The far end, as one program knows it.
#[derive(Clone, Copy)]
pub struct Peer {
    pub service: Endpoint,
    /// What the other side signals.
    pub wake: Notification,
    /// Two free ranges in [`libtoren::window`]: `pages` for our object, and 48 MiB for the other's, because an
    /// object can be that large (docs/ABI.md). Nothing else in the program may use them.
    pub windows: [u64; 2],
    pub terms: Terms,
}

/// Both objects are mapped until [`Peer::unmap`].
pub struct Connection {
    pub mine: *mut u8,
    pub theirs: *const u8,
    /// What wakes the other side.
    pub bell: OwnedHandle,
    _objects: [OwnedHandle; 2],
}

impl Peer {
    /// Offers the device that `request` describes. After an error, call [`Peer::unmap`].
    pub fn attach(&self, request: &[u8]) -> Result<Connection, Error> {
        let [mine_at, theirs_at] = self.windows.map(libtoren::window);
        let mine = mem_create(self.terms.pages)?;
        // SAFETY: the range is reserved for our object and free: the previous connection is gone.
        unsafe { libtoren::mem_map_object(mine.handle(), mine_at, true)? };
        let share = |handle: Handle, rights| handle.derive(rights, flags::TRANSFERABLE);
        let caps = [
            share(mine.handle(), rights::READ | rights::MAP)?,
            share(self.wake.0, rights::SEND)?,
        ];
        let (Some(theirs), Some(bell)) = self.call(self.terms.attach, request, Some(caps))? else {
            return Err(Error::InvalidArgument);
        };
        // SAFETY: the range is reserved for the other object (see `windows`) and free.
        let pages = unsafe { libtoren::mem_map_object(theirs.handle(), theirs_at, false)? };
        if pages != self.terms.pages {
            // SAFETY: just mapped, and nothing uses it.
            let _ = unsafe { libtoren::mem_unmap(theirs_at, pages * PAGE) };
            return Err(Error::InvalidArgument);
        }
        Ok(Connection {
            mine: mine_at as *mut u8,
            theirs: theirs_at as *const u8,
            bell,
            _objects: [mine, theirs],
        })
    }

    /// # Safety
    /// Nothing uses the memory of a [`Connection`] any more.
    pub unsafe fn unmap(&self) {
        for window in self.windows {
            // SAFETY: only a connection used these ranges, and it is gone or never existed. Pages that are
            // not mapped are skipped.
            let _ =
                unsafe { libtoren::mem_unmap(libtoren::window(window), self.terms.pages * PAGE) };
        }
    }

    /// One call: the two capabilities of an answer to an attach. `WouldBlock`: another device is attached.
    #[allow(clippy::type_complexity)]
    pub fn call(
        &self,
        op: u32,
        payload: &[u8],
        caps: Option<[OwnedHandle; 2]>,
    ) -> Result<(Option<OwnedHandle>, Option<OwnedHandle>), Error> {
        let Terms {
            protocol, version, ..
        } = self.terms;
        let mut buffer = [0; HEADER_SIZE + REQUEST];
        let length = header(&mut buffer, protocol, version, op, 0, payload.len())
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
                if (p.protocol, p.version, p.op) == (protocol, version, OK)
                    && p.payload.is_empty() =>
            {
                Ok(answer)
            }
            Ok(p) if p.op == FAILURE && p.payload == self.terms.busy.to_le_bytes() => {
                Err(Error::WouldBlock)
            }
            _ => Err(Error::InvalidArgument),
        }
    }
}
