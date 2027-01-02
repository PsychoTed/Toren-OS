// SPDX-License-Identifier: MIT OR Apache-2.0
//! Writing together: a block device that puts writes that follow each other into one request to the one below it.
//!
//! TFS writes a file in chunks of 16 KiB and the nodes of its tree in blocks of 4 KiB, nearly all of them side by side.
//! Each write is a message to the driver and a command to the disk. A USB stick takes one command at a time and
//! is often slow at small ones, and an app that is installed is tens of thousands of them. So a write waits here until one comes that
//! does not go on where it ended, or until there is as much as fits in one request.
//!
//! The contract of [`BlockDevice`] stays: a write need not be on the disk before `flush` has said so, and a read sees what was
//! written last. A write that fails can be noticed later than before. Then everything fails from there on, `flush` first of
//! all, and TFS calls that before it writes the block that makes a transaction count.

use alloc::vec::Vec;
use tfs::dev::{BlockDevice, IoError, check_range};
use tfs::format::BLOCK_SIZE;

/// A device that may be able to do one request while TFS works. Who has it can ask, and has to do without if the answer is no.
pub trait Background: BlockDevice {
    /// Start to read `count` blocks from `block` on. Whoever changes any of them before they are fetched must not fetch them.
    fn start_read(&mut self, _block: u64, _count: u64) -> bool {
        false
    }
    /// What the started read of exactly these blocks got. `false`: read them again.
    fn finish_read(&mut self, _block: u64, _buf: &mut [u8]) -> bool {
        false
    }
    /// Start to write. `false`: nothing was done. Later requests see what was written, and `flush` says if it failed.
    fn start_write(&mut self, _block: u64, _data: &[u8]) -> Result<bool, IoError> {
        Ok(false)
    }
}

pub struct WritesTogether<D> {
    pub(crate) device: D,
    /// The most to write at once, in bytes. 0: every write goes on at once.
    most: usize,
    /// What waits, from the block `start` on.
    waiting: Vec<u8>,
    start: u64,
    /// A write that somebody was told is done could not be done.
    failed: Option<IoError>,
}

impl<D: Background> WritesTogether<D> {
    /// `most` is how many bytes one request to the device can have. With 0 nothing waits: for a device that cannot be written,
    /// so that who tries is told at once.
    pub fn new(device: D, most: usize) -> WritesTogether<D> {
        WritesTogether {
            device,
            most,
            waiting: Vec::new(),
            start: 0,
            failed: None,
        }
    }

    /// The block after the last that waits.
    fn end(&self) -> u64 {
        self.start
            .saturating_add((self.waiting.len() / BLOCK_SIZE) as u64)
    }

    fn check(&self) -> Result<(), IoError> {
        self.failed.map_or(Ok(()), Err)
    }

    /// Hands what waits to the device.
    fn write_waiting(&mut self) -> Result<(), IoError> {
        self.check()?;
        if self.waiting.is_empty() {
            return Ok(());
        }
        let written = self.device.write(self.start, &self.waiting);
        self.waiting.clear();
        self.failed = written.err();
        written
    }

    /// The same, and if the device can it goes on while TFS makes the next.
    fn start_waiting(&mut self) -> Result<(), IoError> {
        self.check()?;
        if self.waiting.is_empty() {
            return Ok(());
        }
        match self.device.start_write(self.start, &self.waiting) {
            Ok(true) => {
                self.waiting.clear();
                Ok(())
            }
            Ok(false) => self.write_waiting(),
            Err(error) => {
                self.failed = Some(error);
                Err(error)
            }
        }
    }

    /// The same, if any of the blocks from `block` on are among it.
    fn settle(&mut self, block: u64, count: u64) -> Result<(), IoError> {
        self.check()?;
        if block < self.end() && self.start < block.saturating_add(count) {
            self.write_waiting()?;
        }
        Ok(())
    }
}

impl<D: Background> Background for WritesTogether<D> {
    fn start_read(&mut self, block: u64, count: u64) -> bool {
        self.settle(block, count).is_ok() && self.device.start_read(block, count)
    }
    fn finish_read(&mut self, block: u64, buf: &mut [u8]) -> bool {
        self.check().is_ok() && self.device.finish_read(block, buf)
    }
}

impl<D: Background> BlockDevice for WritesTogether<D> {
    fn block_count(&self) -> u64 {
        self.device.block_count()
    }

    fn read(&mut self, block: u64, buf: &mut [u8]) -> Result<(), IoError> {
        self.settle(block, (buf.len() / BLOCK_SIZE) as u64)?;
        self.device.read(block, buf)
    }

    fn write(&mut self, block: u64, buf: &[u8]) -> Result<(), IoError> {
        self.check()?;
        // What is wrong with the request itself is told now.
        check_range(self.device.block_count(), block, buf.len())?;
        let fits = self.waiting.len().saturating_add(buf.len()) <= self.most;
        if block != self.end() || !fits {
            self.start_waiting()?;
        }
        // The memory stays, so this only asks for it the first time.
        let room = self.most.saturating_sub(self.waiting.len());
        if buf.len() >= self.most || self.waiting.try_reserve_exact(room).is_err() {
            self.write_waiting()?;
            return self.device.write(block, buf);
        }
        if self.waiting.is_empty() {
            self.start = block;
        }
        self.waiting.extend_from_slice(buf);
        Ok(())
    }

    fn flush(&mut self) -> Result<(), IoError> {
        self.write_waiting()?;
        self.device.flush()
    }

    fn start_flush(&mut self) -> Result<(), IoError> {
        self.write_waiting()?;
        self.device.start_flush()
    }

    fn flush_is_done(&mut self) -> bool {
        self.device.flush_is_done()
    }

    fn finish_flush(&mut self) -> Result<(), IoError> {
        self.device.finish_flush().and(self.check())
    }

    fn discard(&mut self, block: u64, count: u64) -> Result<(), IoError> {
        self.settle(block, count)?;
        self.device.discard(block, count)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use proptest::prelude::*;
    use tfs::dev::MemDevice;

    const BLOCKS: u64 = 64;
    const MOST: usize = 16 * BLOCK_SIZE;

    #[derive(Clone, Debug, PartialEq)]
    enum Did {
        Write(u64, u64),
        Flush,
    }

    /// A disk that says what it was told, and may have a block that cannot be written.
    struct Disk {
        inner: MemDevice,
        did: Vec<Did>,
        broken: Option<u64>,
    }

    impl Background for Disk {}

    impl BlockDevice for Disk {
        fn block_count(&self) -> u64 {
            self.inner.block_count()
        }
        fn read(&mut self, block: u64, buf: &mut [u8]) -> Result<(), IoError> {
            self.inner.read(block, buf)
        }
        fn write(&mut self, block: u64, buf: &[u8]) -> Result<(), IoError> {
            let count = check_range(self.block_count(), block, buf.len())?;
            self.did.push(Did::Write(block, count));
            match self.broken {
                Some(broken) if (block..block + count).contains(&broken) => {
                    Err(IoError::Medium { block: broken })
                }
                _ => self.inner.write(block, buf),
            }
        }
        fn flush(&mut self) -> Result<(), IoError> {
            self.did.push(Did::Flush);
            self.inner.flush()
        }
        fn discard(&mut self, block: u64, count: u64) -> Result<(), IoError> {
            self.inner.discard(block, count)
        }
    }

    fn disk(most: usize) -> WritesTogether<Disk> {
        let disk = Disk {
            inner: MemDevice::new(BLOCKS),
            did: Vec::new(),
            broken: None,
        };
        WritesTogether::new(disk, most)
    }

    fn blocks(count: u64, byte: u8) -> Vec<u8> {
        alloc::vec![byte; count as usize * BLOCK_SIZE]
    }

    fn did(disk: &mut WritesTogether<Disk>) -> Vec<Did> {
        core::mem::take(&mut disk.device.did)
    }

    #[test]
    fn writes_in_order_are_few_requests() {
        let mut d = disk(MOST);
        for at in (0..40).step_by(4) {
            d.write(at, &blocks(4, at as u8)).unwrap();
        }
        assert_eq!(did(&mut d), [Did::Write(0, 16), Did::Write(16, 16)]);
        // Somewhere else, and then the end.
        d.write(63, &blocks(1, 1)).unwrap();
        assert_eq!(did(&mut d), [Did::Write(32, 8)]);
        d.flush().unwrap();
        d.flush().unwrap();
        assert_eq!(did(&mut d), [Did::Write(63, 1), Did::Flush, Did::Flush]);
        // As long as a request can be, or longer: nothing to wait for.
        d.write(0, &blocks(1, 1)).unwrap();
        d.write(1, &blocks(20, 2)).unwrap();
        assert_eq!(did(&mut d), [Did::Write(0, 1), Did::Write(1, 20)]);
    }

    #[test]
    fn reads_only_write_what_they_want() {
        let mut d = disk(MOST);
        d.write(8, &blocks(4, 7)).unwrap();
        let mut buf = blocks(4, 0);
        for at in [4, 12] {
            d.read(at, &mut buf).unwrap();
        }
        assert_eq!(did(&mut d), []);
        d.read(5, &mut buf).unwrap();
        assert_eq!(buf[3 * BLOCK_SIZE..], blocks(1, 7));
        assert_eq!(did(&mut d), [Did::Write(8, 4)]);
    }

    #[test]
    fn a_write_that_failed_is_never_forgotten() {
        let error = Err(IoError::Medium { block: 9 });
        let mut buf = blocks(1, 0);
        for who_notices in 0..4 {
            let mut d = disk(MOST);
            d.device.broken = Some(9);
            d.write(8, &blocks(4, 7)).unwrap();
            let noticed = match who_notices {
                0 => d.flush(),
                1 => d.read(8, &mut buf),
                2 => d.write(30, &blocks(1, 1)),
                _ => d.discard(8, 1),
            };
            assert_eq!(noticed, error, "{who_notices}");
            d.device.broken = None;
            assert_eq!(d.flush(), error);
            assert_eq!(d.write(30, &blocks(1, 1)), error);
            assert_eq!(d.read(30, &mut buf), error);
            // No flush came after it, so nothing can count on it.
            assert_eq!(did(&mut d), [Did::Write(8, 4)]);
        }
    }

    #[test]
    fn wrong_requests_and_disks_to_read_only_are_told_at_once() {
        let mut d = disk(MOST);
        let beyond = IoError::OutOfRange {
            block: 62,
            count: 4,
        };
        assert_eq!(d.write(62, &blocks(4, 1)), Err(beyond));
        assert_eq!(d.write(0, &[1; 5]), Err(IoError::BadLength { len: 5 }));
        assert_eq!(d.write(0, &[]), Err(IoError::BadLength { len: 0 }));
        d.flush().unwrap();
        assert_eq!(did(&mut d), [Did::Flush]);

        let mut d = disk(0);
        d.device.broken = Some(3);
        assert_eq!(d.write(3, &blocks(1, 1)), Err(IoError::Medium { block: 3 }));
        // Others are as good as before.
        d.write(4, &blocks(1, 1)).unwrap();
        d.flush().unwrap();
    }

    #[derive(Clone, Debug)]
    enum Op {
        Read(u64, u64),
        Write(u64, u64, u8),
        /// From where the last write ended.
        Follow(u64, u8),
        Discard(u64, u64),
        Flush,
    }

    fn arb_op() -> impl Strategy<Value = Op> {
        let part = || (0..BLOCKS, 1..20_u64);
        prop_oneof![
            2 => part().prop_map(|(at, n)| Op::Read(at, n)),
            2 => (part(), any::<u8>()).prop_map(|((at, n), byte)| Op::Write(at, n, byte)),
            6 => (1..6_u64, any::<u8>()).prop_map(|(n, byte)| Op::Follow(n, byte)),
            1 => part().prop_map(|(at, n)| Op::Discard(at, n)),
            1 => Just(Op::Flush),
        ]
    }

    proptest! {
        #[test]
        fn the_same_as_without(ops in prop::collection::vec(arb_op(), 1..80)) {
            let mut d = disk(MOST);
            let mut plain = d.device.inner.clone();
            let mut next = 0;
            for op in ops {
                match op {
                    Op::Read(at, n) => {
                        let mut bufs = [blocks(n, 0), blocks(n, 0)];
                        let results = [d.read(at, &mut bufs[0]), plain.read(at, &mut bufs[1])];
                        prop_assert_eq!(&results[0], &results[1]);
                        prop_assert_eq!(&bufs[0], &bufs[1]);
                    }
                    Op::Write(_, n, byte) | Op::Follow(n, byte) => {
                        let at = if let Op::Write(at, ..) = op { at } else { next };
                        let data = blocks(n, byte);
                        prop_assert_eq!(d.write(at, &data), plain.write(at, &data));
                        next = at + n;
                    }
                    Op::Discard(at, n) => {
                        prop_assert_eq!(d.discard(at, n), plain.discard(at, n));
                    }
                    Op::Flush => {
                        prop_assert_eq!(d.flush(), plain.flush());
                        // Now all of it is on the disk itself.
                        let mut bufs = [blocks(BLOCKS, 0), blocks(BLOCKS, 0)];
                        d.device.inner.read(0, &mut bufs[0]).unwrap();
                        plain.read(0, &mut bufs[1]).unwrap();
                        prop_assert_eq!(&bufs[0], &bufs[1]);
                    }
                }
            }
        }
    }
}
