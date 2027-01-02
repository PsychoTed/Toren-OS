// SPDX-License-Identifier: MIT OR Apache-2.0
//! Blockenheter: gränssnittet mellan TFS och lagringen.
//!
//! TFS ser en enhet som en följd av block på [`BLOCK_SIZE`] byte. Kontraktet ([`BlockDevice`]) är
//! medvetet svagt, som en verklig disk med skrivcache:
//!
//! - En skrivning är **inte beständig** förrän en efterföljande [`BlockDevice::flush`] har
//!   returnerat `Ok`. Före det kan den gå förlorad vid strömavbrott.
//! - Skrivningar mellan två flush kan bli beständiga **i vilken ordning som helst**, var för sig,
//!   och ett block kan bli **halvskrivet** (sektor för sektor).
//! - Läsning ser alltid det senast skrivna, även om det inte är flushat.
//! - Efter [`BlockDevice::discard`] (TRIM) är blockens innehåll ospecificerat. TFS får aldrig läsa
//!   ett block det har kastat och lita på innehållet.
//!
//! Simuleringarna i [`sim`] bygger exakt det kontraktet, så att TFS testas mot det sämsta en disk
//! får göra, inte mot en snäll disk.

#[expect(clippy::arithmetic_side_effects, reason = "counters for tests")]
mod counting;
#[expect(
    clippy::arithmetic_side_effects,
    reason = "every range is checked against the size of the buffer first"
)]
mod mem;
#[expect(clippy::arithmetic_side_effects, reason = "a simulated disk for tests")]
pub mod sim;

pub use counting::{CountingDevice, IoStats};
pub use mem::MemDevice;

use core::fmt;

use crate::format::BLOCK_SIZE;

/// Fel från en blockenhet.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum IoError {
    /// Området ligger (delvis) utanför enheten.
    OutOfRange {
        /// Första blocket i anropet.
        block: u64,
        /// Antal block i anropet.
        count: u64,
    },
    /// Bufferten är tom eller inte en multipel av blockstorleken.
    BadLength {
        /// Buffertens längd i byte.
        len: usize,
    },
    /// Enheten kunde inte läsa eller skriva blocket (t.ex. trasig sektor).
    Medium {
        /// Blocket som felade.
        block: u64,
    },
    /// Strömmen har gått (simulering): inget mer når disken.
    PowerLost,
}

impl fmt::Display for IoError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match *self {
            Self::OutOfRange { block, count } => {
                write!(f, "blocks {block}..+{count} outside device")
            }
            Self::BadLength { len } => write!(f, "buffer length {len} is not a block multiple"),
            Self::Medium { block } => write!(f, "medium error at block {block}"),
            Self::PowerLost => f.write_str("power lost"),
        }
    }
}

#[cfg(feature = "std")]
impl std::error::Error for IoError {}

/// En blockenhet. Se modulens dokumentation för kontraktet.
///
/// Metoderna tar `&mut self`: en enhet ägs av en användare i taget. Asynkron I/O med köer
/// (IPC.md) kommer när TFS integreras, ovanpå samma kontrakt.
pub trait BlockDevice {
    /// Enhetens storlek i block.
    fn block_count(&self) -> u64;

    /// Läser `buf.len() / BLOCK_SIZE` block från och med `block`.
    fn read(&mut self, block: u64, buf: &mut [u8]) -> Result<(), IoError>;

    /// Skriver `buf.len() / BLOCK_SIZE` block från och med `block`. Inte beständigt före nästa
    /// lyckade [`flush`](Self::flush).
    fn write(&mut self, block: u64, buf: &[u8]) -> Result<(), IoError>;

    /// Gör alla tidigare skrivningar beständiga. När `Ok` returneras överlever de ett strömavbrott.
    fn flush(&mut self) -> Result<(), IoError>;

    /// Starts a [`flush`](Self::flush) of all writes until now and goes on, for a device that can do that while it gets
    /// other requests. Writes from now on can still be lost after it. Every start is followed by
    /// [`finish_flush`](Self::finish_flush) before the next start; other flushes may come in between.
    fn start_flush(&mut self) -> Result<(), IoError> {
        Ok(())
    }

    /// Whether [`finish_flush`](Self::finish_flush) would not wait for the device, or whether this device does the whole
    /// flush there.
    fn flush_is_done(&mut self) -> bool {
        true
    }

    /// Waits until the started flush is done. `Ok`: what was written before [`start_flush`](Self::start_flush) survives a
    /// power cut.
    fn finish_flush(&mut self) -> Result<(), IoError> {
        self.flush()
    }

    /// Talar om att blocken inte längre används (TRIM). Innehållet blir ospecificerat.
    fn discard(&mut self, block: u64, count: u64) -> Result<(), IoError>;
}

/// Kontrollerar ett anrop och returnerar antal block. Gemensam för alla enheter, så att alla
/// avvisar samma felaktiga anrop.
pub fn check_range(device_blocks: u64, block: u64, len: usize) -> Result<u64, IoError> {
    if len == 0 || !len.is_multiple_of(BLOCK_SIZE) {
        return Err(IoError::BadLength { len });
    }
    let count = (len / BLOCK_SIZE) as u64;
    check_blocks(device_blocks, block, count)?;
    Ok(count)
}

/// Kontrollerar att `[block, block + count)` ligger på enheten och inte är tomt.
pub fn check_blocks(device_blocks: u64, block: u64, count: u64) -> Result<(), IoError> {
    match block.checked_add(count) {
        Some(end) if count > 0 && end <= device_blocks => Ok(()),
        _ => Err(IoError::OutOfRange { block, count }),
    }
}

/// En lånad enhet är också en enhet, så att en pool kan använda en enhet som anroparen behåller
/// (t.ex. för att undersöka den efter ett fel).
impl<T: BlockDevice + ?Sized> BlockDevice for &mut T {
    fn block_count(&self) -> u64 {
        (**self).block_count()
    }

    fn read(&mut self, block: u64, buf: &mut [u8]) -> Result<(), IoError> {
        (**self).read(block, buf)
    }

    fn write(&mut self, block: u64, buf: &[u8]) -> Result<(), IoError> {
        (**self).write(block, buf)
    }

    fn flush(&mut self) -> Result<(), IoError> {
        (**self).flush()
    }

    fn start_flush(&mut self) -> Result<(), IoError> {
        (**self).start_flush()
    }

    fn flush_is_done(&mut self) -> bool {
        (**self).flush_is_done()
    }

    fn finish_flush(&mut self) -> Result<(), IoError> {
        (**self).finish_flush()
    }

    fn discard(&mut self, block: u64, count: u64) -> Result<(), IoError> {
        (**self).discard(block, count)
    }
}
