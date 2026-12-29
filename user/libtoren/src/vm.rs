// SPDX-License-Identifier: MIT OR Apache-2.0
//! Virtual machines (docs/ABI.md "Virtual machines", ADR-0044).

use crate::sys::invoke;
use crate::{Error, Handle, OwnedHandle};

/// The most memory objects a guest can have.
pub const MAX_REGIONS: usize = 4;

/// Where a guest starts.
#[derive(Clone, Copy, Debug)]
pub struct Start {
    pub entry: u64,
    /// CR3.
    pub page_tables: u64,
    /// RSI.
    pub argument: u64,
}

/// Why [`Vm::run`] returned.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Exit {
    /// The next `run` takes the answer.
    PortRead {
        port: u16,
        width: usize,
    },
    PortWrite {
        port: u16,
        width: usize,
        value: u32,
    },
    /// The next `run` takes the answer.
    MemoryRead {
        address: u64,
        width: usize,
    },
    MemoryWrite {
        address: u64,
        width: usize,
        value: u64,
    },
    /// [`Caller::call_back`] was called.
    CalledBack,
    Shutdown,
    /// It cannot go on. An address if an access to it is why.
    Failed {
        address: u64,
    },
    /// From a newer kernel.
    Unknown(u32),
}

/// A virtual machine with one CPU.
pub struct Vm(OwnedHandle);

impl Vm {
    /// `regions`: memory objects and the guest addresses they start at. `start` is told the speed of the
    /// guest's clock in kHz only when the machine exists, so what depends on it is written to the
    /// guest's memory after this call. That is safe: nothing runs before [`run`](Self::run).
    pub fn create(
        creator: Handle,
        regions: &[(Handle, u64)],
        start: Start,
    ) -> Result<(Self, u64), Error> {
        if regions.len() > MAX_REGIONS {
            return Err(Error::InvalidArgument);
        }
        let mut words = [0u64; 4 + 2 * MAX_REGIONS];
        words[..4].copy_from_slice(&[
            regions.len() as u64,
            start.entry,
            start.page_tables,
            start.argument,
        ]);
        for (pair, (handle, address)) in words[4..].as_chunks_mut::<2>().0.iter_mut().zip(regions) {
            pair.copy_from_slice(&[handle.raw().into(), *address]);
        }
        let vm = invoke(
            51,
            [creator.raw().into(), words.as_mut_ptr() as u64, 0, 0, 0, 0],
        );
        Ok((Self(OwnedHandle::from_result(vm)?), words[0]))
    }

    /// Give the guest the network card `device`, before it has run (ABI `vm-lend`). Its BARs in memory come one after another
    /// from `base` on. Answers the guest address and the size of each, or zeros.
    pub fn lend(&self, device: Handle, base: u64) -> Result<[[u64; 2]; 6], Error> {
        let mut bars = [[0; 2]; 6];
        crate::pci_call(
            60,
            [
                self.0.handle().raw().into(),
                device.raw().into(),
                base,
                bars.as_mut_ptr() as u64,
                0,
                0,
            ],
        )?;
        Ok(bars)
    }

    /// Let the guest, which may be running, and the cards it has been lent reach a memory object (READ | WRITE | MAP) from `start` on,
    /// 4 GiB or higher (ABI `vm-map`). `pages` is its size, and another is refused. `own`: it is the guest's own memory, which may
    /// hold code. `memory` can be closed afterwards.
    pub fn map(&self, memory: Handle, start: u64, pages: u64, own: bool) -> Result<(), Error> {
        let vm = self.0.handle().raw().into();
        invoke(63, [vm, memory.raw().into(), start, pages, own.into(), 0]).map(|_| ())
    }

    /// Take back what [`map`](Self::map) gave at `start`. `CapRevoked`: a card did not let go, and the guest has been stopped for
    /// good.
    pub fn unmap(&self, start: u64) -> Result<(), Error> {
        invoke(64, [self.0.handle().raw().into(), start, 0, 0, 0, 0]).map(|_| ())
    }

    /// The calling thread is the guest's CPU until something needs the program. `answer` is for the read
    /// that the last call returned, and ignored after anything else.
    pub fn run(&self, answer: u64) -> Result<Exit, Error> {
        // u32 kind, u32 width, u64 address, u64 value.
        let mut exit = [0, 0, answer];
        invoke(
            52,
            [
                self.0.handle().raw().into(),
                exit.as_mut_ptr() as u64,
                0,
                0,
                0,
                0,
            ],
        )?;
        let [head, address, value] = exit;
        let width = (head >> 32) as usize;
        Ok(match head as u32 {
            1 => Exit::PortRead {
                port: address as u16,
                width,
            },
            2 => Exit::PortWrite {
                port: address as u16,
                width,
                value: value as u32,
            },
            3 => Exit::MemoryRead { address, width },
            4 => Exit::MemoryWrite {
                address,
                width,
                value,
            },
            5 => Exit::CalledBack,
            6 => Exit::Shutdown,
            7 => Exit::Failed { address },
            kind => Exit::Unknown(kind),
        })
    }

    /// Give the guest an edge-triggered interrupt, from any thread. Vectors below 16 are refused.
    pub fn interrupt(&self, vector: u8) -> Result<(), Error> {
        if vector == 0 {
            return Err(Error::InvalidArgument);
        }
        invoke(
            53,
            [self.0.handle().raw().into(), vector.into(), 0, 0, 0, 0],
        )
        .map(|_| ())
    }

    /// For the threads that do not run the guest.
    pub fn caller(&self) -> Caller {
        Caller(self.0.handle())
    }
}

/// Makes [`Vm::run`] return. Of no effect once the `Vm` is dropped.
#[derive(Clone, Copy)]
pub struct Caller(pub Handle);

impl Caller {
    /// Make [`Vm::run`] return, now or at the next call. From any thread.
    pub fn call_back(self) -> Result<(), Error> {
        invoke(53, [self.0.raw().into(), 0, 0, 0, 0, 0]).map(|_| ())
    }

    /// [`Vm::interrupt`].
    pub fn interrupt(self, vector: u8) -> Result<(), Error> {
        if vector == 0 {
            return Err(Error::InvalidArgument);
        }
        invoke(53, [self.0.raw().into(), vector.into(), 0, 0, 0, 0]).map(|_| ())
    }
}
