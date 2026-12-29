// SPDX-License-Identifier: MIT OR Apache-2.0
//! The memory of files that are only memory, in the service that the programs share. They count in its memory,
//! which ends with the programs, and not in the file service's.

use super::host::host_error;
use super::{PAGE, SHARED, direct};
use libtoren::{Error, OwnedHandle, flags, mem_create, rights, window};
use toren_linux::HostError;
use toren_linux::shared::Memory;

pub struct Object {
    memory: OwnedHandle,
    /// What the capabilities of programs that write come from.
    writers: Option<OwnedHandle>,
    /// The graphics card has it too, and uses it until it says otherwise.
    is_on_card: bool,
}

const READ: u32 = rights::READ | rights::MAP;
const WRITE: u32 = READ | rights::WRITE;

impl Object {
    /// The capability for the graphics guest. The memory is there until the guest lets go of it, also when nobody has the file any
    /// more: what a program drew last is still being carried out then.
    pub fn share_with_card(&mut self) -> Result<OwnedHandle, Error> {
        let shared = self.memory.handle().derive(WRITE, flags::TRANSFERABLE)?;
        self.is_on_card = true;
        Ok(shared)
    }

    /// The capability for a program.
    pub fn share(&mut self, writable: bool) -> Result<OwnedHandle, Error> {
        let memory = self.memory.handle();
        if !writable {
            return memory.derive(READ, flags::TRANSFERABLE);
        }
        let writers = match self.writers.take() {
            Some(writers) => writers,
            None => memory.derive(WRITE | rights::REVOKE, flags::TRANSFERABLE)?,
        };
        let writers = self.writers.insert(writers);
        writers.handle().derive(WRITE, flags::TRANSFERABLE)
    }

    /// Map `pages` pages from page `first` at `address`, to read.
    ///
    /// # Safety
    /// As for [`libtoren::mem_map_object_part`].
    pub unsafe fn map(&self, address: u64, first: u32, pages: u32) -> Result<(), Error> {
        let memory = self.memory.handle();
        // SAFETY: from the contract.
        unsafe { libtoren::mem_map_object_part(memory, address, false, first, pages) }
    }

    /// Map the pages of the `len` bytes from `at` here while `with` gets the address of the first byte.
    fn with(
        &self,
        at: u64,
        len: usize,
        writable: bool,
        with: impl FnOnce(*mut u8),
    ) -> Result<(), HostError> {
        if len == 0 {
            return Ok(());
        }
        let (first, within) = (at / PAGE, at % PAGE);
        let pages = (within + len as u64).div_ceil(PAGE);
        let numbers = (u32::try_from(first), u32::try_from(pages));
        let (Ok(first), Ok(count)) = numbers else {
            return Err(HostError::Io);
        };
        let address = window(SHARED);
        let memory = self.memory.handle();
        // SAFETY: the service uses this part of the window only here and for the length of a read from the file
        // service, both with its lock.
        unsafe { libtoren::mem_map_object_part(memory, address, writable, first, count) }
            .map_err(host_error)?;
        with((address + within) as *mut u8);
        // SAFETY: just mapped, and `with` left no references.
        unsafe { libtoren::mem_unmap(address, pages * PAGE) }
            .map(drop)
            .map_err(host_error)
    }
}

impl Memory for Object {
    type Ring = direct::Memory;

    fn new_ring() -> Option<direct::Memory> {
        direct::Memory::new()
    }

    fn new(len: u64) -> Option<Object> {
        let memory = mem_create(len / PAGE).ok()?;
        Some(Object {
            memory,
            writers: None,
            is_on_card: false,
        })
    }

    fn read(&self, at: u64, out: &mut [u8]) -> Result<(), HostError> {
        self.with(at, out.len(), false, |from| {
            // SAFETY: `with` mapped the pages of all these bytes. Programs can write there meanwhile: then
            // the reader gets some mixture, as it would from Linux.
            unsafe { core::ptr::copy(from, out.as_mut_ptr(), out.len()) };
        })
    }

    fn write(&self, at: u64, data: &[u8]) -> Result<(), HostError> {
        self.with(at, data.len(), true, |to| {
            // SAFETY: as in `read`, and writable.
            unsafe { core::ptr::copy(data.as_ptr(), to, data.len()) };
        })
    }

    fn take_writers(&mut self) {
        if let Some(writers) = self.writers.take() {
            // Cannot fail: the capability has the right.
            let _ = writers.handle().revoke();
        }
    }
}

impl Drop for Object {
    /// Nobody holds the file any more, but a process that ends may still have its pages.
    fn drop(&mut self) {
        if self.is_on_card {
            return self.take_writers();
        }
        let _ = self.memory.handle().revoke();
    }
}
