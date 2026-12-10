// SPDX-License-Identifier: MIT OR Apache-2.0
//! Enhet i RAM: allt är beständigt direkt. Används för snabba tester och som avbild efter ett
//! simulerat strömavbrott.

use alloc::vec;
use alloc::vec::Vec;

use super::{BlockDevice, IoError, check_blocks, check_range};
use crate::format::BLOCK_SIZE;

/// En enhet i RAM.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct MemDevice {
    data: Vec<u8>,
}

impl MemDevice {
    /// Ny enhet med `blocks` nollställda block.
    pub fn new(blocks: u64) -> Self {
        Self {
            data: vec![0; blocks as usize * BLOCK_SIZE],
        }
    }

    /// Enhet från en avbild. Längden måste vara en multipel av blockstorleken.
    pub fn from_image(data: Vec<u8>) -> Result<Self, IoError> {
        if !data.len().is_multiple_of(BLOCK_SIZE) {
            return Err(IoError::BadLength { len: data.len() });
        }
        Ok(Self { data })
    }

    /// Hela avbilden.
    pub fn image(&self) -> &[u8] {
        &self.data
    }

    /// Ett block (för tester). Panik om blocket ligger utanför enheten.
    pub fn block(&self, block: u64) -> &[u8] {
        let off = block as usize * BLOCK_SIZE;
        &self.data[off..off + BLOCK_SIZE]
    }

    /// Avbilden, för att t.ex. skrivas till en fil.
    pub fn into_image(self) -> Vec<u8> {
        self.data
    }
}

impl BlockDevice for MemDevice {
    fn block_count(&self) -> u64 {
        (self.data.len() / BLOCK_SIZE) as u64
    }

    fn read(&mut self, block: u64, buf: &mut [u8]) -> Result<(), IoError> {
        check_range(self.block_count(), block, buf.len())?;
        let off = block as usize * BLOCK_SIZE;
        buf.copy_from_slice(&self.data[off..off + buf.len()]);
        Ok(())
    }

    fn write(&mut self, block: u64, buf: &[u8]) -> Result<(), IoError> {
        check_range(self.block_count(), block, buf.len())?;
        let off = block as usize * BLOCK_SIZE;
        self.data[off..off + buf.len()].copy_from_slice(buf);
        Ok(())
    }

    fn flush(&mut self) -> Result<(), IoError> {
        Ok(())
    }

    /// Nollställer blocken (som en SSD med "deterministic zeroes after TRIM").
    fn discard(&mut self, block: u64, count: u64) -> Result<(), IoError> {
        check_blocks(self.block_count(), block, count)?;
        let off = block as usize * BLOCK_SIZE;
        self.data[off..off + count as usize * BLOCK_SIZE].fill(0);
        Ok(())
    }
}
