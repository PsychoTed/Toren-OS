// SPDX-License-Identifier: MIT OR Apache-2.0
//! Räknare för I/O. Grunden för mätvärdet skrivförstärkning: byte som når enheten delat med byte
//! som användaren skrev (DFS.md, "Slitage på flash och hårddiskar").

use super::{BlockDevice, IoError};
use crate::format::BLOCK_SIZE;

/// Räknade operationer. Bara lyckade anrop räknas.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct IoStats {
    /// Antal läsanrop.
    pub reads: u64,
    /// Antal lästa block.
    pub blocks_read: u64,
    /// Antal skrivanrop.
    pub writes: u64,
    /// Antal skrivna block.
    pub blocks_written: u64,
    /// Antal flush.
    pub flushes: u64,
    /// Antal discard-anrop.
    pub discards: u64,
    /// Antal kastade block.
    pub blocks_discarded: u64,
}

impl IoStats {
    /// Byte som skrivits till enheten.
    pub fn bytes_written(&self) -> u64 {
        self.blocks_written * BLOCK_SIZE as u64
    }

    /// Skrivförstärkning: byte till enheten per byte användardata, i tusendelar (1000 = ingen
    /// förstärkning). Heltal, så att testernas budget är exakt och lika på alla maskiner.
    /// `None` om ingen användardata skrivits.
    pub fn write_amplification_milli(&self, user_bytes: u64) -> Option<u64> {
        if user_bytes == 0 {
            return None;
        }
        Some((self.bytes_written() as u128 * 1000 / user_bytes as u128) as u64)
    }
}

/// Lägger räknare runt en annan enhet.
#[derive(Debug)]
pub struct CountingDevice<D> {
    inner: D,
    stats: IoStats,
}

impl<D: BlockDevice> CountingDevice<D> {
    /// Räknar operationerna mot `inner`.
    pub fn new(inner: D) -> Self {
        Self {
            inner,
            stats: IoStats::default(),
        }
    }

    /// Räknarna hittills.
    pub fn stats(&self) -> IoStats {
        self.stats
    }

    /// Nollställer räknarna.
    pub fn reset_stats(&mut self) {
        self.stats = IoStats::default();
    }

    /// Den inre enheten.
    pub fn inner(&self) -> &D {
        &self.inner
    }

    /// Tar tillbaka den inre enheten.
    pub fn into_inner(self) -> D {
        self.inner
    }
}

impl<D: BlockDevice> BlockDevice for CountingDevice<D> {
    fn block_count(&self) -> u64 {
        self.inner.block_count()
    }

    fn read(&mut self, block: u64, buf: &mut [u8]) -> Result<(), IoError> {
        self.inner.read(block, buf)?;
        self.stats.reads += 1;
        self.stats.blocks_read += (buf.len() / BLOCK_SIZE) as u64;
        Ok(())
    }

    fn write(&mut self, block: u64, buf: &[u8]) -> Result<(), IoError> {
        self.inner.write(block, buf)?;
        self.stats.writes += 1;
        self.stats.blocks_written += (buf.len() / BLOCK_SIZE) as u64;
        Ok(())
    }

    fn flush(&mut self) -> Result<(), IoError> {
        self.inner.flush()?;
        self.stats.flushes += 1;
        Ok(())
    }

    fn discard(&mut self, block: u64, count: u64) -> Result<(), IoError> {
        self.inner.discard(block, count)?;
        self.stats.discards += 1;
        self.stats.blocks_discarded += count;
        Ok(())
    }
}
