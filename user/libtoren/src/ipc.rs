// SPDX-License-Identifier: MIT OR Apache-2.0

use crate::{Deadline, Error, Handle, OwnedHandle, call, wire::MAX_MESSAGE};

/// The most capabilities in one message.
pub const MAX_CAPS: usize = 4;

#[repr(C)]
struct Descriptor {
    data: u64,
    len: u32,
    capacity: u32,
    caps: [u32; MAX_CAPS],
    cap_count: u32,
    reply_capacity: u32,
}

const _: () = {
    assert!(core::mem::size_of::<Descriptor>() == 40);
    assert!(core::mem::offset_of!(Descriptor, caps) == 16);
    assert!(core::mem::offset_of!(Descriptor, reply_capacity) == 36);
};

/// A caller-owned IPC buffer. Handles sent by the kernel are moved, so derive a
/// separate handle when the original must remain valid after the call.
pub struct Message<'a> {
    buffer: &'a mut [u8],
    len: usize,
    caps: [u32; MAX_CAPS],
    cap_count: usize,
}

impl<'a> Message<'a> {
    pub fn new(buffer: &'a mut [u8]) -> Result<Self, Error> {
        if buffer.len() > MAX_MESSAGE {
            return Err(Error::InvalidArgument);
        }
        Ok(Self {
            buffer,
            len: 0,
            caps: [0; MAX_CAPS],
            cap_count: 0,
        })
    }

    pub fn buffer_mut(&mut self) -> &mut [u8] {
        self.buffer
    }

    pub fn set_len(&mut self, len: usize) -> Result<(), Error> {
        if len > self.buffer.len() {
            return Err(Error::InvalidArgument);
        }
        self.len = len;
        Ok(())
    }

    pub fn bytes(&self) -> &[u8] {
        &self.buffer[..self.len]
    }

    pub fn push_cap(&mut self, handle: Handle) -> Result<(), Error> {
        let slot = self
            .caps
            .get_mut(self.cap_count)
            .ok_or(Error::InvalidArgument)?;
        *slot = handle.raw();
        self.cap_count += 1;
        Ok(())
    }

    pub fn caps(&self) -> impl Iterator<Item = Handle> + '_ {
        self.caps[..self.cap_count]
            .iter()
            .filter_map(|&id| Handle::from_raw(id).ok())
    }

    fn descriptor(&mut self) -> Descriptor {
        Descriptor {
            data: self.buffer.as_mut_ptr() as u64,
            len: self.len as u32,
            capacity: self.buffer.len() as u32,
            caps: self.caps,
            cap_count: self.cap_count as u32,
            reply_capacity: 0,
        }
    }

    fn accept(&mut self, desc: &Descriptor) -> Result<(), Error> {
        let count = desc.cap_count as usize;
        if desc.len as usize > self.buffer.len()
            || count > MAX_CAPS
            || desc.caps[..count]
                .iter()
                .any(|&id| Handle::from_raw(id).is_err())
        {
            return Err(Error::InvalidArgument);
        }
        self.len = desc.len as usize;
        self.caps = desc.caps;
        self.cap_count = count;
        Ok(())
    }
}

#[derive(Clone, Copy, Debug)]
pub struct Endpoint(pub Handle);

impl Endpoint {
    pub fn create() -> Result<OwnedHandle, Error> {
        OwnedHandle::from_result(call(14, [0; 6]))
    }

    /// The sent capabilities may have moved even if this returns an error.
    /// On success the message contains the reply and its received handles.
    pub fn call(self, message: &mut Message<'_>, deadline: Deadline) -> Result<(), Error> {
        let deadline = deadline.encode()?;
        self.call_with(message, deadline, |handle, desc, deadline| {
            call(
                15,
                [handle.into(), (&raw mut *desc) as u64, deadline, 0, 0, 0],
            )
        })
    }

    fn call_with(
        self,
        message: &mut Message<'_>,
        deadline: u64,
        invoke: impl FnOnce(u32, &mut Descriptor, u64) -> Result<u64, Error>,
    ) -> Result<(), Error> {
        let mut desc = message.descriptor();
        let result = invoke(self.0.raw(), &mut desc, deadline);
        message.cap_count = 0;
        result?;
        message.accept(&desc)
    }

    /// A send capability on this endpoint carrying `badge` (not 0), which
    /// the server reads back with [`ReplyToken::badge`] for every call made
    /// through it or anything derived from it (ABI 0.39, ADR-0037). Needs
    /// `RECEIVE` on an unbadged capability; `rights` may not include
    /// `RECEIVE`.
    pub fn mint(self, rights: u32, flags: u32, badge: u64) -> Result<OwnedHandle, Error> {
        OwnedHandle::from_result(call(
            46,
            [
                self.0.raw().into(),
                rights.into(),
                flags.into(),
                badge,
                0,
                0,
            ],
        ))
    }

    /// Raise notification bits when a call is queued or the last sender
    /// leaves. Passing None clears the binding (ABI 0.11).
    pub fn bind(self, binding: Option<(Notification, u64)>) -> Result<(), Error> {
        let (notify, bits) = binding.map_or((0, 0), |(notify, bits)| (notify.0.raw().into(), bits));
        call(26, [self.0.raw().into(), notify, bits, 0, 0, 0]).map(|_| ())
    }

    pub fn recv(self, message: &mut Message<'_>, deadline: Deadline) -> Result<ReplyToken, Error> {
        if message.len != 0 || message.cap_count != 0 {
            return Err(Error::InvalidArgument);
        }
        let deadline = deadline.encode()?;
        let mut desc = message.descriptor();
        let id = call(
            16,
            [
                self.0.raw().into(),
                (&raw mut desc) as u64,
                deadline,
                0,
                0,
                0,
            ],
        )?;
        message.accept(&desc)?;
        let capacity = usize::try_from(desc.reply_capacity).map_err(|_| Error::InvalidArgument)?;
        if capacity > MAX_MESSAGE {
            return Err(Error::InvalidArgument);
        }
        Ok(ReplyToken {
            id,
            capacity,
            used: false,
        })
    }
}

/// A pending request. If the reply is too large, the token can still be used
/// to send a smaller reply. Callers must reply or let the process terminate.
#[must_use]
pub struct ReplyToken {
    id: u64,
    capacity: usize,
    used: bool,
}

impl ReplyToken {
    pub fn capacity(&self) -> usize {
        self.capacity
    }

    /// The badge of the capability this call came through, 0 for an
    /// unbadged one (ABI 0.39, ADR-0037). Only before replying.
    pub fn badge(&self) -> Result<u64, Error> {
        if self.used {
            return Err(Error::InvalidArgument);
        }
        call(47, [self.id, 0, 0, 0, 0, 0])
    }

    /// Like [`Self::reply`], for a server that others cannot do without: see [`crate::when_there_is_memory`].
    pub fn reply_in_time(&mut self, mut message: Message<'_>) -> Result<(), Error> {
        crate::when_there_is_memory(|| self.try_reply(&mut message))
    }

    pub fn reply(&mut self, mut message: Message<'_>) -> Result<(), Error> {
        self.try_reply(&mut message)
    }

    fn try_reply(&mut self, message: &mut Message<'_>) -> Result<(), Error> {
        if self.used || message.len > self.capacity {
            return Err(Error::InvalidArgument);
        }
        let desc = message.descriptor();
        let result = call(17, [self.id, (&raw const desc) as u64, 0, 0, 0, 0]);
        if matches!(result, Ok(_) | Err(Error::PeerDead)) {
            self.used = true;
        }
        result.map(|_| ())
    }
}

#[derive(Clone, Copy, Debug)]
pub struct Notification(pub Handle);

impl Notification {
    pub fn create() -> Result<OwnedHandle, Error> {
        OwnedHandle::from_result(call(18, [0; 6]))
    }

    pub fn signal(self, bits: u64) -> Result<(), Error> {
        call(19, [self.0.raw().into(), bits, 0, 0, 0, 0]).map(|_| ())
    }

    /// Whether anybody can still wait on it. `false` when the program that got the signals has ended.
    pub fn is_heard(self) -> bool {
        self.signal(0) != Err(Error::PeerDead)
    }

    pub fn wait(self, deadline: Deadline) -> Result<u64, Error> {
        call(20, [self.0.raw().into(), deadline.encode()?, 0, 0, 0, 0])
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use proptest::prelude::*;

    proptest! {
        #[test]
        fn validates_kernel_descriptor_before_slicing(
            len in any::<u32>(), count in any::<u32>(), caps in any::<[u32; 4]>(),
        ) {
            let mut storage = [0; 64];
            let mut msg = Message::new(&mut storage).unwrap();
            let mut desc = msg.descriptor();
            desc.len = len;
            desc.cap_count = count;
            desc.caps = caps;
            let expected = len <= 64 && count <= 4 && caps[..(count.min(4) as usize)]
                .iter().all(|&id| Handle::from_raw(id).is_ok());
            prop_assert_eq!(msg.accept(&desc).is_ok(), expected);
        }
    }

    #[test]
    fn mock_call_checks_the_descriptor_and_replaces_sent_handles() {
        let mut storage = [0; 16];
        let mut message = Message::new(&mut storage).unwrap();
        message.set_len(8).unwrap();
        message.push_cap(Handle::from_raw(2).unwrap()).unwrap();
        let endpoint = Endpoint(Handle::from_raw(1).unwrap());
        endpoint
            .call_with(&mut message, 123, |handle, desc, deadline| {
                assert_eq!((handle, deadline), (1, 123));
                assert_eq!(
                    (desc.len, desc.capacity, desc.cap_count, desc.reply_capacity),
                    (8, 16, 1, 0)
                );
                assert_eq!(desc.caps[0], 2);
                desc.len = 4;
                desc.caps[0] = 3;
                Ok(0)
            })
            .unwrap();
        assert_eq!(message.bytes().len(), 4);
        assert_eq!(message.caps().next(), Some(Handle::from_raw(3).unwrap()));

        let result = endpoint.call_with(&mut message, 123, |_, _, _| Err(Error::PeerDead));
        assert_eq!(result, Err(Error::PeerDead));
        assert_eq!(message.caps().next(), None);
    }

    #[test]
    fn host_transport_does_not_invoke_native_syscalls() {
        let mut storage = [0; 64];
        let mut msg = Message::new(&mut storage).unwrap();
        let endpoint = Endpoint(Handle::from_raw(1).unwrap());
        assert_eq!(
            endpoint.call(&mut msg, Deadline::Now),
            Err(Error::NotSupported)
        );
        assert!(matches!(
            endpoint.recv(&mut msg, Deadline::Never),
            Err(Error::NotSupported)
        ));
    }
}
