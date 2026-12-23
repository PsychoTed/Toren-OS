// SPDX-License-Identifier: MIT OR Apache-2.0
//! The shared memory for `TREE_READ_SHARED`.
//!
//! The server makes the memory, and clients get a capability to read it only. So no client can take
//! it away while the server writes, or make it the server's to pay for more than this. Before an
//! object is used again, the last client's capability and mapping are revoked.

use crate::protocol::{SHARED_BYTES, SHARED_PAGES};
use core::sync::atomic::{AtomicU64, Ordering, fence};
use libtoren::{Error, OwnedHandle, flags, mem_create, rights, window};

/// Above the window of `block.rs`.
const START: u64 = 0x3900_0000;
const PAGE: u64 = 4096;
const WORD: usize = 8;
/// So many clients can read at the same time. One more only makes the slowest start over.
const OBJECTS: usize = 8;
const _: () = assert!(SHARED_BYTES.is_multiple_of(WORD));

#[derive(Default)]
pub struct Buffers {
    objects: [Option<OwnedHandle>; OBJECTS],
    next: usize,
}

/// An object that no client can see yet.
pub struct Buffer<'a> {
    object: &'a OwnedHandle,
    address: u64,
}

impl Buffers {
    /// The one that was used longest ago.
    pub fn take(&mut self) -> Result<Buffer<'_>, Error> {
        let i = self.next;
        self.next = (i + 1) % OBJECTS;
        let address = window(START) + i as u64 * SHARED_PAGES * PAGE;
        let slot = &mut self.objects[i];
        if slot.is_none() {
            let object = mem_create(SHARED_PAGES)?;
            // SAFETY: the range is reserved for this object, and only `Buffer` uses it.
            unsafe { libtoren::mem_map_object(object.handle(), address, true)? };
            *slot = Some(object);
        }
        let object = slot.as_ref().ok_or(Error::InvalidArgument)?;
        let buffer = Buffer { object, address };
        buffer.word(0).store(0, Ordering::Relaxed);
        // A client that finds zeros or anything new in the rest must then find this 0.
        fence(Ordering::SeqCst);
        object.handle().revoke()?;
        Ok(buffer)
    }

    /// Nobody uses them now.
    pub fn clear(&mut self) {
        for (i, slot) in self.objects.iter_mut().enumerate() {
            if slot.take().is_some() {
                let address = window(START) + i as u64 * SHARED_PAGES * PAGE;
                // SAFETY: mapped by `take`, and no `Buffer` is left.
                let _ = unsafe { libtoren::mem_unmap(address, SHARED_PAGES * PAGE) };
            }
        }
    }
}

impl Buffer<'_> {
    fn word(&self, index: usize) -> &AtomicU64 {
        assert!(index < SHARED_PAGES as usize * PAGE as usize / WORD);
        // SAFETY: inside the mapping, which `Buffers` keeps, and aligned. Its root capability made it,
        // so nobody can revoke it. All access is atomic.
        unsafe { AtomicU64::from_ptr((self.address as *mut u64).add(index)) }
    }

    /// Fill the bytes from `at`, a multiple of 8. An end that is no such multiple is filled up with
    /// zeros.
    pub fn write(&self, at: usize, data: &[u8]) {
        let first = (PAGE as usize + at) / WORD;
        for (i, bytes) in data.chunks(WORD).enumerate() {
            let mut word = [0; WORD];
            word[..bytes.len()].copy_from_slice(bytes);
            self.word(first + i)
                .store(u64::from_ne_bytes(word), Ordering::Relaxed);
        }
    }

    /// The first `len` bytes are filled: the capability for the client.
    pub fn finish(self, len: usize) -> Result<OwnedHandle, Error> {
        // What another client read stays its own.
        for i in len.div_ceil(WORD)..SHARED_BYTES / WORD {
            self.word(PAGE as usize / WORD + i)
                .store(0, Ordering::Relaxed);
        }
        self.word(0).store(1, Ordering::Release);
        self.object
            .handle()
            .derive(rights::READ | rights::MAP, flags::TRANSFERABLE)
    }
}
