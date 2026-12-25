// SPDX-License-Identifier: MIT OR Apache-2.0

//! What Intel's and AMD's IOMMUs have in common (ADR-0062). Pure logic, like [`super::intel`] and
//! [`super::amd`], which use it.

use super::routes::Senders;

/// How long the unit has for any one thing. It takes microseconds.
pub const PATIENCE_NS: u64 = 100_000_000;

/// The unit's registers, and what else touches the world.
pub trait Registers {
    fn read32(&self, at: u64) -> u32;
    fn write32(&mut self, at: u64, value: u32);
    fn read64(&self, at: u64) -> u64;
    fn write64(&mut self, at: u64, value: u64);
    /// The number that the unit last wrote in answer to a command.
    fn answer(&self) -> u32;
    fn now_ns(&self) -> u64;
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Error {
    /// The unit cannot do what is needed, so it is left off.
    Unsupported(&'static str),
    /// No answer in time. What the unit still remembers is unknown.
    Timeout,
    /// It refused a command or stopped its queue.
    Queue,
    Memory,
    /// Something that failed cannot be turned off either.
    Stuck,
}

/// A device: its bus, and device and function in one byte.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub struct Source(pub u16);

/// An interrupt that a device may send.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub struct Interrupt {
    pub vector: u8,
    /// The CPU's local APIC.
    pub cpu: u8,
    pub level: bool,
    pub from: Senders,
}

/// An access that a unit has stopped.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub struct Fault {
    pub source: Source,
    /// The page that the device asked for.
    pub address: u64,
    pub write: bool,
    /// It was an interrupt, and the address means little.
    pub interrupt: bool,
    /// Intel: section 7.1.3, table 30. AMD: the kind of event, section 2.5, table 42.
    pub reason: u8,
}

/// Wait until the unit has done something.
pub fn until<R: Registers, T>(registers: &mut R, check: impl Fn(&R) -> Option<T>) -> Result<T, Error> {
    let end = registers.now_ns().saturating_add(PATIENCE_NS);
    loop {
        // The time first: a CPU that was away for long still looks once more.
        let late = registers.now_ns() > end;
        if let Some(value) = check(registers) {
            return Ok(value);
        }
        if late {
            return Err(Error::Timeout);
        }
        core::hint::spin_loop();
    }
}
