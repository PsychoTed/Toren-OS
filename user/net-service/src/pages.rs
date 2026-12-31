// SPDX-License-Identifier: MIT OR Apache-2.0
//! A page for each socket whose holder reads the state there (`LEND_STATE`).

use crate::doors::DOORS;
use crate::net_link as nl;
use crate::protocol::{STATE_WORDS, SocketState, write_state};
use crate::server::THEIRS_VA;
use core::sync::atomic::AtomicU64;
use libtoren::{Error, OwnedHandle, flags, mem_create, rights, window};

const START: u64 = 0x3c00_0000;
const PAGE: u64 = 4096;
const _: () = assert!(THEIRS_VA + nl::PAGES * PAGE <= START);
const _: () = assert!(START + DOORS as u64 * PAGE <= 0x4000_0000);

pub struct Page {
    memory: OwnedHandle,
    address: u64,
    /// What it says.
    state: Option<SocketState>,
}

impl Page {
    /// For the door `id`, which has none.
    pub fn new(id: usize) -> Result<Page, Error> {
        assert!(id < DOORS);
        let memory = mem_create(1)?;
        let address = window(START) + id as u64 * PAGE;
        // SAFETY: the page is reserved for this door.
        unsafe { libtoren::mem_map_object(memory.handle(), address, true)? };
        Ok(Page {
            memory,
            address,
            state: None,
        })
    }

    /// The capability for the socket's holder.
    pub fn share(&self) -> Result<OwnedHandle, Error> {
        let may = rights::READ | rights::MAP;
        self.memory.handle().derive(may, flags::TRANSFERABLE)
    }

    pub fn say(&mut self, state: Option<SocketState>) {
        if self.state != state {
            // SAFETY: mapped by `new`, writable, until this is dropped. Its root capability made it, so nobody can revoke it.
            // The holder only reads.
            let words = unsafe { &*(self.address as *const [AtomicU64; STATE_WORDS]) };
            write_state(words, state.as_ref());
            self.state = state;
        }
    }
}

impl Drop for Page {
    /// The holder sees zeros from now on.
    fn drop(&mut self) {
        let _ = self.memory.handle().revoke();
        // SAFETY: mapped by `new`, and there are no references.
        let _ = unsafe { libtoren::mem_unmap(self.address, PAGE) };
    }
}
