// SPDX-License-Identifier: MIT OR Apache-2.0
//! Reading ahead: a block device that asks the one below it for more when the reads follow each other.
//!
//! TFS stores a file in chunks of 16 KiB, mostly side by side, and reads them one at a time. Each read is a message to
//! the driver and a request to the disk, and that takes longer than the bytes do. So a read that starts where the last
//! one ended gets 64 KiB, and the reads after it find their blocks here. If they did come, the
//! first read somewhere else gets as much too: programs that are started want 64 KiB here and 64 KiB there.
//!
//! When the reads go on after that, each request is twice as long as the one before, up to the most that the disk takes, and the one
//! after it is started at the same time ([`Background`]): then the disk reads while TFS checks and decrypts.
//!
//! Every block is given out once. TFS checks what it reads, and if it asks for the same block again, it wants to know
//! what the disk says now.

use crate::together::Background;
use alloc::vec::Vec;
use tfs::dev::{BlockDevice, IoError, check_range};
use tfs::format::BLOCK_SIZE;

/// The blocks of the first request that is longer than the read it is for.
const FIRST: u64 = 16;

pub struct ReadsAhead<D> {
    pub(crate) device: D,
    /// The most to ask for at once, in blocks.
    most: u64,
    /// The block after the last read of a file's contents. A single block somewhere else is a node of the tree, and
    /// the file goes on after it.
    next: u64,
    /// What was read ahead: the blocks from `kept_at` on. The memory can be longer.
    kept: Vec<u8>,
    kept_at: u64,
    /// The first of them that nobody has asked for yet, and the block after the last.
    kept_from: u64,
    kept_to: u64,
    /// Somebody wanted more of what was read ahead last than the read that it was for.
    was_wanted: bool,
    /// The blocks that the next request gets, while the reads follow each other.
    size: u64,
    /// The first block and the number of blocks that the device reads meanwhile.
    started: Option<(u64, u64)>,
}

impl<D: Background> ReadsAhead<D> {
    /// `most` is how many bytes one request to the device can have.
    pub fn new(device: D, most: usize) -> ReadsAhead<D> {
        ReadsAhead {
            device,
            most: (most / BLOCK_SIZE) as u64,
            next: u64::MAX,
            kept: Vec::new(),
            kept_at: 0,
            kept_from: 0,
            kept_to: 0,
            was_wanted: false,
            size: FIRST,
            started: None,
        }
    }

    /// The bytes of blocks `kept_from..end`.
    fn take(&mut self, end: u64) -> Option<&[u8]> {
        let at = |block: u64| Some(block.checked_sub(self.kept_at)? as usize * BLOCK_SIZE);
        let range = at(self.kept_from)?..at(end)?;
        self.kept_from = end;
        self.kept.get(range)
    }

    fn forget(&mut self) {
        self.kept_from = self.kept_to;
    }

    /// The blocks from `block` on are about to change.
    fn changes(&mut self, block: u64, count: u64) {
        let end = block.saturating_add(count);
        if block < self.kept_to && self.kept_from < end {
            self.forget();
        }
        if self
            .started
            .is_some_and(|(at, count)| block < at + count && at < end)
        {
            self.started = None;
        }
    }

    /// Get more blocks than the `count` that a read is for. Whether it worked out.
    fn read_ahead(&mut self, block: u64, count: u64, follows: bool) -> bool {
        self.forget();
        if !follows {
            self.size = FIRST;
        }
        let blocks = self.device.block_count();
        let started = self
            .started
            .take()
            .filter(|(at, started)| *at == block && *started >= count);
        let size = started.map_or(
            self.size.clamp(count, self.most.max(count)),
            |(_, count)| count,
        );
        let end = blocks.min(block.saturating_add(size));
        let len = end.saturating_sub(block) as usize * BLOCK_SIZE;
        if self.kept.len() < len {
            // The memory stays, so this only asks for it while the requests become longer.
            if self.kept.try_reserve_exact(len - self.kept.len()).is_err() {
                return false;
            }
            self.kept.resize(len, 0);
        }
        let kept = &mut self.kept[..len];
        // A block after the ones that are wanted can be the one that cannot be read.
        if !(started.is_some() && self.device.finish_read(block, kept))
            && self.device.read(block, kept).is_err()
        {
            return false;
        }
        (self.kept_at, self.kept_from, self.kept_to) = (block, block, end);
        self.was_wanted = false;
        if follows {
            let is_first = self.size == FIRST;
            self.size = (self.size * 2).min(self.most).max(FIRST);
            let count = self.size.min(blocks - end);
            if !is_first && count > 0 && self.device.start_read(end, count) {
                self.started = Some((end, count));
            }
        }
        true
    }
}

impl<D: Background> BlockDevice for ReadsAhead<D> {
    fn block_count(&self) -> u64 {
        self.device.block_count()
    }

    fn read(&mut self, block: u64, buf: &mut [u8]) -> Result<(), IoError> {
        let count = check_range(self.device.block_count(), block, buf.len())?;
        let end = block + count;
        let follows = block == self.next;
        let is_file = follows || count > 1;
        if is_file {
            self.next = end;
        }
        let is_kept = block == self.kept_from && end <= self.kept_to;
        self.was_wanted |= is_kept;
        let pays = follows || is_file && self.was_wanted;
        if (is_kept || pays && count < self.most && self.read_ahead(block, count, follows))
            && let Some(data) = self.take(end)
        {
            buf.copy_from_slice(data);
            return Ok(());
        }
        self.device.read(block, buf)
    }

    fn write(&mut self, block: u64, buf: &[u8]) -> Result<(), IoError> {
        self.changes(block, (buf.len() / BLOCK_SIZE) as u64);
        self.device.write(block, buf)
    }

    fn flush(&mut self) -> Result<(), IoError> {
        self.device.flush()
    }

    fn start_flush(&mut self) -> Result<(), IoError> {
        self.device.start_flush()
    }

    fn flush_is_done(&mut self) -> bool {
        self.device.flush_is_done()
    }

    fn finish_flush(&mut self) -> Result<(), IoError> {
        self.device.finish_flush()
    }

    fn discard(&mut self, block: u64, count: u64) -> Result<(), IoError> {
        self.changes(block, count);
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

    /// A disk that says what it was asked, and has a block that cannot be read.
    struct Disk {
        inner: MemDevice,
        reads: Vec<(u64, u64)>,
        broken: Option<u64>,
    }

    impl Background for Disk {}

    impl BlockDevice for Disk {
        fn block_count(&self) -> u64 {
            self.inner.block_count()
        }
        fn read(&mut self, block: u64, buf: &mut [u8]) -> Result<(), IoError> {
            let count = check_range(self.block_count(), block, buf.len())?;
            self.reads.push((block, count));
            match self.broken {
                Some(broken) if (block..block + count).contains(&broken) => {
                    // As far as it came.
                    buf.fill(0xEE);
                    Err(IoError::Medium { block: broken })
                }
                _ => self.inner.read(block, buf),
            }
        }
        fn write(&mut self, block: u64, buf: &[u8]) -> Result<(), IoError> {
            self.inner.write(block, buf)
        }
        fn flush(&mut self) -> Result<(), IoError> {
            self.inner.flush()
        }
        fn discard(&mut self, block: u64, count: u64) -> Result<(), IoError> {
            self.inner.discard(block, count)
        }
    }

    /// Every block holds its number.
    fn disk() -> ReadsAhead<Disk> {
        let mut inner = MemDevice::new(BLOCKS);
        for block in 0..BLOCKS {
            inner.write(block, &[block as u8; BLOCK_SIZE]).unwrap();
        }
        let disk = Disk {
            inner,
            reads: Vec::new(),
            broken: None,
        };
        ReadsAhead::new(disk, MOST)
    }

    /// The first byte of each block.
    fn read(disk: &mut ReadsAhead<Disk>, block: u64, count: u64) -> Result<Vec<u8>, IoError> {
        let mut buf = alloc::vec![0xAA; count as usize * BLOCK_SIZE];
        disk.read(block, &mut buf)?;
        let blocks = buf.chunks(BLOCK_SIZE);
        Ok(blocks
            .map(|b| {
                assert!(b.iter().all(|byte| *byte == b[0]));
                b[0]
            })
            .collect())
    }

    fn asked(disk: &mut ReadsAhead<Disk>) -> Vec<(u64, u64)> {
        core::mem::take(&mut disk.device.reads)
    }

    #[test]
    fn chunks_in_order_are_few_requests() {
        let mut d = disk();
        for at in (0..40).step_by(4) {
            assert_eq!(
                read(&mut d, at, 4).unwrap(),
                [0, 1, 2, 3].map(|i| at as u8 + i)
            );
            // A node of the tree in between, which is not a part of the file.
            assert_eq!(read(&mut d, 63, 1).unwrap(), [63]);
        }
        let asked = asked(&mut d).into_iter().filter(|r| *r != (63, 1));
        assert_eq!(
            asked.collect::<Vec<_>>(),
            [(0, 4), (4, 16), (20, 16), (36, 16)]
        );
        // The disk ends before a whole request.
        for at in [40, 44, 48, 52, 56, 60] {
            assert_eq!(read(&mut d, at, 4).unwrap()[0], at as u8);
        }
        assert_eq!(d.device.reads, [(52, 12)]);
    }

    #[test]
    fn chunks_out_of_order_are_read_alone() {
        let mut d = disk();
        for at in [0, 8, 4, 16, 12, 40] {
            read(&mut d, at, 4).unwrap();
        }
        // As long as a request can be.
        read(&mut d, 44, 16).unwrap();
        let alone = [(0, 4), (8, 4), (4, 4), (16, 4), (12, 4), (40, 4), (44, 16)];
        assert_eq!(d.device.reads, alone);
    }

    #[test]
    fn long_parts_here_and_there_are_a_request_each() {
        let mut d = disk();
        for at in [0, 32, 16, 48]
            .into_iter()
            .flat_map(|part| (part..part + 16).step_by(4))
        {
            assert_eq!(read(&mut d, at, 4).unwrap()[0], at as u8);
        }
        assert_eq!(
            asked(&mut d),
            [(0, 4), (4, 16), (32, 16), (16, 16), (48, 16)]
        );
        // Short ones do not go on like that.
        for at in [4, 24, 40, 12] {
            read(&mut d, at, 4).unwrap();
        }
        assert_eq!(d.device.reads, [(4, 16), (24, 4), (40, 4), (12, 4)]);
    }

    #[test]
    fn who_asks_again_gets_what_the_disk_says_now() {
        let mut d = disk();
        for at in [0, 4, 8] {
            read(&mut d, at, 4).unwrap();
        }
        assert_eq!(asked(&mut d), [(0, 4), (4, 16)]);
        d.device.inner.write(8, &[99; BLOCK_SIZE]).unwrap();
        assert_eq!(read(&mut d, 8, 4).unwrap(), [99, 9, 10, 11]);
        assert_eq!(asked(&mut d), [(8, 16)]);
    }

    #[test]
    fn a_block_that_cannot_be_read_only_hurts_who_wants_it() {
        let mut d = disk();
        d.device.broken = Some(14);
        for at in [0, 4, 8] {
            assert_eq!(read(&mut d, at, 4).unwrap()[0], at as u8);
        }
        assert_eq!(read(&mut d, 12, 4), Err(IoError::Medium { block: 14 }));
        assert_eq!(read(&mut d, 16, 4).unwrap()[0], 16);
    }

    #[test]
    fn wrong_requests_are_refused_as_before() {
        let mut d = disk();
        read(&mut d, 56, 4).unwrap();
        let mut buf = [0; 8 * BLOCK_SIZE];
        let beyond = IoError::OutOfRange {
            block: 60,
            count: 8,
        };
        assert_eq!(d.read(60, &mut buf), Err(beyond));
        assert_eq!(
            d.read(60, &mut buf[..5]),
            Err(IoError::BadLength { len: 5 })
        );
        assert_eq!(d.read(60, &mut []), Err(IoError::BadLength { len: 0 }));
        assert_eq!(asked(&mut d), [(56, 4)]);
    }

    #[derive(Clone, Debug)]
    enum Op {
        Read(u64, u64),
        /// From where the last read ended.
        Follow(u64),
        Write(u64, u64, u8),
        Discard(u64, u64),
    }

    fn arb_op() -> impl Strategy<Value = Op> {
        let part = || (0..BLOCKS, 1..20_u64);
        prop_oneof![
            2 => part().prop_map(|(at, n)| Op::Read(at, n)),
            6 => (1..6_u64).prop_map(Op::Follow),
            2 => (part(), any::<u8>()).prop_map(|((at, n), byte)| Op::Write(at, n, byte)),
            1 => part().prop_map(|(at, n)| Op::Discard(at, n)),
        ]
    }

    proptest! {
        #[test]
        fn the_same_as_without(ops in prop::collection::vec(arb_op(), 1..80)) {
            let mut d = disk();
            let mut plain = d.device.inner.clone();
            let mut next = 0;
            for op in ops {
                match op {
                    Op::Read(_, n) | Op::Follow(n) => {
                        let at = if let Op::Read(at, _) = op { at } else { next };
                        let mut bufs = [(); 2].map(|()| alloc::vec![0; n as usize * BLOCK_SIZE]);
                        let results = [d.read(at, &mut bufs[0]), plain.read(at, &mut bufs[1])];
                        prop_assert_eq!(&results[0], &results[1]);
                        prop_assert_eq!(&bufs[0], &bufs[1]);
                        next = at + n;
                    }
                    Op::Write(at, n, byte) => {
                        let data = alloc::vec![byte; n as usize * BLOCK_SIZE];
                        prop_assert_eq!(d.write(at, &data), plain.write(at, &data));
                    }
                    Op::Discard(at, n) => {
                        prop_assert_eq!(d.discard(at, n), plain.discard(at, n));
                    }
                }
            }
        }
    }
}
