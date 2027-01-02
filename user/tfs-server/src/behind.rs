// SPDX-License-Identifier: MIT OR Apache-2.0
//! One request to the disk goes on behind the others, while TFS works.
//!
//! TFS asks for one thing and waits for it, and then checks and decrypts what it got while the disk has nothing to do.
//! [`crate::ahead`] and [`crate::together`] know what comes next, and hand it over here: a read whose data is fetched later, or
//! a write that nobody waits for. There is room for one of them.
//!
//! The contract of [`BlockDevice`] stays. What touches the blocks of a write that goes on waits for it, and `flush` waits for
//! every write. One that failed is told by the next request that has to wait, and by everything after that.

use crate::together::Background;
use tfs::dev::{BlockDevice, IoError, check_blocks, check_range};
use tfs::format::BLOCK_SIZE;

/// A device that can do one request while its user does something else.
pub trait Hand: BlockDevice {
    /// Start to read `count` blocks, or to write them from `data`. The last request is finished, and the blocks are on the
    /// disk and no more than one request can have.
    fn begin(&mut self, block: u64, count: u64, data: Option<&[u8]>);
    /// Start a flush. `false`: there is none to wait for here.
    fn begin_flush(&mut self) -> bool;
    /// Whether it is done.
    fn is_done(&self) -> bool;
    /// Wait until it is done.
    fn finish(&mut self) -> Result<(), IoError>;
    /// What a finished read got.
    fn collect(&mut self, buf: &mut [u8]);
}

#[derive(Clone, Copy, PartialEq)]
enum Job {
    None,
    /// `spared`: a write was told to go another way once, because of it.
    Read {
        block: u64,
        count: u64,
        spared: bool,
    },
    Write {
        block: u64,
        count: u64,
    },
    /// Nothing else goes on behind until [`BlockDevice::finish_flush`] has fetched what came of it.
    Flush,
}

pub struct Behind<D: Hand> {
    device: D,
    /// The most bytes that go on behind. 0: nothing does.
    most: usize,
    job: Job,
    /// A write that somebody was told is done could not be done.
    failed: Option<IoError>,
}

impl<D: Hand> Behind<D> {
    pub fn new(device: D, most: usize) -> Behind<D> {
        Behind {
            device,
            most,
            job: Job::None,
            failed: None,
        }
    }

    fn check(&self) -> Result<(), IoError> {
        self.failed.map_or(Ok(()), Err)
    }

    /// Wait for what goes on. What a read got is lost if nobody collects it now.
    fn finish(&mut self) -> Result<(), IoError> {
        let job = core::mem::replace(&mut self.job, Job::None);
        let done = match job {
            Job::None => Ok(()),
            _ => self.device.finish(),
        };
        if let Job::Write { .. } = job {
            self.failed = self.failed.or(done.err());
            return self.check();
        }
        done
    }

    /// Wait for a write of any of these blocks.
    fn settle(&mut self, block: u64, count: u64) -> Result<(), IoError> {
        self.check()?;
        match self.job {
            Job::Write {
                block: at,
                count: of,
            } if block < at + of && at < block.saturating_add(count) => self.finish(),
            _ => Ok(()),
        }
    }

    fn can(&self, block: u64, bytes: usize) -> bool {
        bytes <= self.most && check_range(self.device.block_count(), block, bytes).is_ok()
    }
}

impl<D: Hand> Background for Behind<D> {
    fn start_read(&mut self, block: u64, count: u64) -> bool {
        let bytes = usize::try_from(count).map_or(usize::MAX, |n| n.saturating_mul(BLOCK_SIZE));
        let is_busy = match self.job {
            Job::Write { .. } => !self.device.is_done(),
            Job::Flush => true,
            Job::None | Job::Read { .. } => false,
        };
        if is_busy || !self.can(block, bytes) {
            return false;
        }
        // An old read that nobody fetched does not matter, and a write says itself that it failed.
        let _ = self.finish();
        if self.check().is_err() {
            return false;
        }
        self.device.begin(block, count, None);
        self.job = Job::Read {
            block,
            count,
            spared: false,
        };
        true
    }

    fn finish_read(&mut self, block: u64, buf: &mut [u8]) -> bool {
        let wanted = (buf.len() / BLOCK_SIZE) as u64;
        if !matches!(self.job, Job::Read { block: at, count, .. } if (at, count) == (block, wanted))
            || self.finish().is_err()
        {
            return false;
        }
        self.device.collect(buf);
        true
    }

    fn start_write(&mut self, block: u64, data: &[u8]) -> Result<bool, IoError> {
        self.check()?;
        if self.job == Job::Flush || !self.can(block, data.len()) {
            return Ok(false);
        }
        // A file that is copied is read and written in turn, and what is read ahead is fetched in between. What is still there
        // at the second write is from a file that nobody reads any longer.
        if let Job::Read { spared, .. } = &mut self.job
            && !core::mem::replace(spared, true)
        {
            return Ok(false);
        }
        let _ = self.finish();
        self.check()?;
        let count = (data.len() / BLOCK_SIZE) as u64;
        self.device.begin(block, count, Some(data));
        self.job = Job::Write { block, count };
        Ok(true)
    }
}

impl<D: Hand> BlockDevice for Behind<D> {
    fn block_count(&self) -> u64 {
        self.device.block_count()
    }

    fn read(&mut self, block: u64, buf: &mut [u8]) -> Result<(), IoError> {
        self.settle(block, (buf.len() / BLOCK_SIZE) as u64)?;
        self.device.read(block, buf)
    }

    fn write(&mut self, block: u64, buf: &[u8]) -> Result<(), IoError> {
        self.settle(block, (buf.len() / BLOCK_SIZE) as u64)?;
        self.device.write(block, buf)
    }

    fn flush(&mut self) -> Result<(), IoError> {
        if let Job::Write { .. } = self.job {
            self.finish()?;
        }
        self.check()?;
        self.device.flush()
    }

    fn start_flush(&mut self) -> Result<(), IoError> {
        // What a read got nobody fetches after this, also not that it failed.
        let is_read = matches!(self.job, Job::Read { .. });
        let done = self.finish();
        if !is_read {
            done?;
        }
        self.check()?;
        if self.most > 0 && self.device.begin_flush() {
            self.job = Job::Flush;
        }
        Ok(())
    }

    fn flush_is_done(&mut self) -> bool {
        self.job != Job::Flush || self.device.is_done()
    }

    fn finish_flush(&mut self) -> Result<(), IoError> {
        if self.job != Job::Flush {
            return self.flush();
        }
        self.finish()?;
        self.check()
    }

    fn discard(&mut self, block: u64, count: u64) -> Result<(), IoError> {
        check_blocks(self.device.block_count(), block, count)?;
        self.settle(block, count)?;
        self.device.discard(block, count)
    }
}

impl<D: Hand> Drop for Behind<D> {
    /// The device can be used again only when nothing goes on.
    fn drop(&mut self) {
        let _ = self.finish();
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::ahead::ReadsAhead;
    use crate::together::WritesTogether;
    use alloc::vec::Vec;
    use proptest::prelude::*;
    use tfs::dev::MemDevice;

    const BLOCKS: u64 = 400;
    const MOST: usize = 64 * BLOCK_SIZE;

    /// A disk whose second request is done as late as it can be.
    struct Late {
        disk: MemDevice,
        begun: Option<(u64, u64, Option<Vec<u8>>)>,
        got: Vec<u8>,
        /// A flush is under way, and what the disk had then.
        flushing: Option<MemDevice>,
        /// What survives a power cut.
        safe: MemDevice,
        behind: Vec<(char, u64, u64)>,
        front: Vec<(char, u64, u64)>,
        fails: bool,
    }

    impl Late {
        fn new(disk: MemDevice) -> Late {
            Late {
                safe: disk.clone(),
                flushing: None,
                disk,
                begun: None,
                got: Vec::new(),
                behind: Vec::new(),
                front: Vec::new(),
                fails: false,
            }
        }
    }

    impl Hand for Late {
        fn begin(&mut self, block: u64, count: u64, data: Option<&[u8]>) {
            assert!(self.begun.is_none() && self.flushing.is_none());
            let kind = if data.is_some() { 'w' } else { 'r' };
            self.behind.push((kind, block, count));
            self.begun = Some((block, count, data.map(<[u8]>::to_vec)));
        }
        fn begin_flush(&mut self) -> bool {
            assert!(self.begun.is_none() && self.flushing.is_none());
            self.behind.push(('f', 0, 0));
            self.flushing = Some(self.disk.clone());
            true
        }
        fn is_done(&self) -> bool {
            self.begun.is_none() && self.flushing.is_none()
        }
        fn finish(&mut self) -> Result<(), IoError> {
            if let Some(had) = self.flushing.take() {
                if self.fails {
                    return Err(IoError::Medium { block: 0 });
                }
                self.safe = had;
                return Ok(());
            }
            let Some((block, count, data)) = self.begun.take() else {
                return Ok(());
            };
            if self.fails {
                return Err(IoError::Medium { block });
            }
            match data {
                Some(data) => self.disk.write(block, &data),
                None => {
                    self.got = alloc::vec![0; count as usize * BLOCK_SIZE];
                    self.disk.read(block, &mut self.got)
                }
            }
        }
        fn collect(&mut self, buf: &mut [u8]) {
            buf.copy_from_slice(&self.got);
        }
    }

    impl BlockDevice for Late {
        fn block_count(&self) -> u64 {
            self.disk.block_count()
        }
        fn read(&mut self, block: u64, buf: &mut [u8]) -> Result<(), IoError> {
            self.front
                .push(('r', block, (buf.len() / BLOCK_SIZE) as u64));
            self.disk.read(block, buf)
        }
        fn write(&mut self, block: u64, buf: &[u8]) -> Result<(), IoError> {
            self.front
                .push(('w', block, (buf.len() / BLOCK_SIZE) as u64));
            self.disk.write(block, buf)
        }
        fn flush(&mut self) -> Result<(), IoError> {
            self.safe = self.disk.clone();
            self.disk.flush()
        }
        fn discard(&mut self, block: u64, count: u64) -> Result<(), IoError> {
            self.disk.discard(block, count)
        }
    }

    fn plain() -> MemDevice {
        let mut disk = MemDevice::new(BLOCKS);
        for block in 0..BLOCKS {
            disk.write(block, &[block as u8; BLOCK_SIZE]).unwrap();
        }
        disk
    }

    fn data(count: u64, byte: u8) -> Vec<u8> {
        alloc::vec![byte; count as usize * BLOCK_SIZE]
    }

    #[test]
    fn a_file_that_is_read_in_order_is_always_one_request_ahead() {
        let mut d = ReadsAhead::new(Behind::new(Late::new(plain()), MOST), MOST);
        for at in (0..240).step_by(4) {
            let mut buf = data(4, 0);
            d.read(at, &mut buf).unwrap();
            assert_eq!(buf[0], at as u8);
            assert_eq!(buf[3 * BLOCK_SIZE], at as u8 + 3);
        }
        let late = &d.device.device;
        assert_eq!(late.front, [('r', 0, 4), ('r', 4, 16), ('r', 20, 32)]);
        let (behind, last) = late.behind.split_at(3);
        assert_eq!(behind, [('r', 52, 64), ('r', 116, 64), ('r', 180, 64)]);
        assert_eq!(last, [('r', 244, 64)]);
    }

    #[test]
    fn a_long_write_goes_on_behind_and_flush_waits_for_it() {
        let mut d = WritesTogether::new(Behind::new(Late::new(plain()), MOST), MOST);
        for at in (0..100).step_by(4) {
            d.write(at, &data(4, 7)).unwrap();
        }
        assert_eq!(d.device.device.behind, [('w', 0, 64)]);
        assert!(!d.device.device.is_done());
        let mut buf = data(1, 0);
        d.read(63, &mut buf).unwrap();
        assert_eq!(buf, data(1, 7));
        d.flush().unwrap();
        assert!(d.device.device.is_done());
        let mut all = data(101, 0);
        d.device.device.disk.read(0, &mut all).unwrap();
        assert!(all[..100 * BLOCK_SIZE].iter().all(|byte| *byte == 7));
        assert_eq!(all[100 * BLOCK_SIZE], 100);
    }

    #[test]
    fn a_write_that_failed_is_told_by_flush_and_by_everything_after() {
        let mut d = Behind::new(Late::new(plain()), MOST);
        assert_eq!(d.start_write(8, &data(4, 7)), Ok(true));
        d.device.fails = true;
        let error = Err(IoError::Medium { block: 8 });
        assert_eq!(d.flush(), error);
        d.device.fails = false;
        assert_eq!(d.flush(), error);
        assert_eq!(d.write(100, &data(1, 1)), error);
        assert_eq!(d.read(100, &mut data(1, 1)), error);
        assert_eq!(d.discard(100, 1), error);
        assert_eq!(d.start_write(100, &data(1, 1)), error.map(|()| true));
        assert!(!d.start_read(100, 1));
    }

    #[test]
    fn a_read_ahead_that_failed_is_only_not_there() {
        let mut d = Behind::new(Late::new(plain()), MOST);
        assert!(d.start_read(8, 4));
        d.device.fails = true;
        assert!(!d.finish_read(8, &mut data(4, 0)));
        assert_eq!(d.read(8, &mut data(4, 0)), Ok(()));
        assert_eq!(d.flush(), Ok(()));
    }

    #[test]
    fn a_read_gives_way_to_the_second_write() {
        let mut d = Behind::new(Late::new(plain()), MOST);
        assert!(d.start_read(8, 4));
        assert_eq!(d.start_write(100, &data(4, 7)), Ok(false));
        assert!(d.finish_read(8, &mut data(4, 0)));
        assert!(d.start_read(8, 4));
        assert_eq!(d.start_write(100, &data(4, 7)), Ok(false));
        assert_eq!(d.start_write(100, &data(4, 7)), Ok(true));
        assert!(!d.finish_read(8, &mut data(4, 0)));
        // The write is under way, and nothing takes its place.
        assert!(!d.start_read(8, 4));
        assert!(!d.start_read(BLOCKS, 1) && !d.start_read(0, 65) && !d.start_read(0, u64::MAX));
    }

    #[test]
    fn a_flush_goes_on_behind_and_says_what_came_of_it() {
        let mut d = WritesTogether::new(Behind::new(Late::new(plain()), MOST), MOST);
        // A write that is put together, or is on its way, comes before it.
        d.write(8, &data(70, 7)).unwrap();
        d.start_flush().unwrap();
        assert!(!d.flush_is_done());
        // Others read and write meanwhile. That is not part of it, and nothing else goes on behind.
        let mut buf = data(1, 0);
        d.read(8, &mut buf).unwrap();
        assert_eq!(buf, data(1, 7));
        d.write(8, &data(1, 9)).unwrap();
        assert!(!d.device.start_read(100, 4));
        assert_eq!(d.device.start_write(100, &data(4, 1)), Ok(false));
        d.finish_flush().unwrap();
        assert!(d.flush_is_done());
        d.device.device.safe.read(8, &mut buf).unwrap();
        assert_eq!(buf, data(1, 7));

        d.start_flush().unwrap();
        d.device.device.fails = true;
        let error = Err(IoError::Medium { block: 0 });
        assert_eq!(d.finish_flush(), error);
        // It is told once, as by an ordinary one, also if the next one comes first.
        d.start_flush().unwrap();
        assert_eq!(d.start_flush(), error);
        d.device.device.fails = false;
        d.flush().unwrap();

        // Without a part of the work behind it is an ordinary flush.
        let mut d = Behind::new(Late::new(plain()), 0);
        d.write(8, &data(1, 7)).unwrap();
        d.start_flush().unwrap();
        assert!(d.flush_is_done() && d.device.behind.is_empty());
        d.finish_flush().unwrap();
        d.device.safe.read(8, &mut buf).unwrap();
        assert_eq!(buf, data(1, 7));
    }

    #[derive(Clone, Debug)]
    enum Op {
        Read(u64, u64),
        Follow(u64),
        Write(u64, u64, u8),
        /// From where the last write ended.
        Append(u64, u8),
        Discard(u64, u64),
        Flush,
        StartFlush,
        FinishFlush,
    }

    fn arb_op() -> impl Strategy<Value = Op> {
        let part = || (0..BLOCKS, 1..80_u64);
        prop_oneof![
            1 => part().prop_map(|(at, n)| Op::Read(at, n)),
            9 => (1..20_u64).prop_map(Op::Follow),
            1 => (part(), any::<u8>()).prop_map(|((at, n), byte)| Op::Write(at, n, byte)),
            6 => (1..20_u64, any::<u8>()).prop_map(|(n, byte)| Op::Append(n, byte)),
            1 => part().prop_map(|(at, n)| Op::Discard(at, n)),
            1 => Just(Op::Flush),
            2 => Just(Op::StartFlush),
            2 => Just(Op::FinishFlush),
        ]
    }

    proptest! {
        /// All three layers say the same as the disk alone, and after a flush the disk has everything.
        #[test]
        fn the_same_as_without(ops in prop::collection::vec(arb_op(), 1..120)) {
            let mut plain = plain();
            let behind = Behind::new(Late::new(plain.clone()), MOST);
            let mut d = ReadsAhead::new(WritesTogether::new(behind, MOST), MOST);
            let (mut read_to, mut written_to) = (0, 0);
            // What the disk has to have for good once the flush that was started is done.
            let mut started = None;
            for op in ops.into_iter().chain([Op::Flush]) {
                match op {
                    Op::Read(_, n) | Op::Follow(n) => {
                        let at = if let Op::Read(at, _) = op { at } else { read_to };
                        let mut bufs = [data(n, 0), data(n, 0)];
                        let results = [d.read(at, &mut bufs[0]), plain.read(at, &mut bufs[1])];
                        prop_assert_eq!(&results[0], &results[1]);
                        prop_assert_eq!(&bufs[0], &bufs[1]);
                        read_to = if results[0].is_ok() { at + n } else { 0 };
                    }
                    Op::Write(_, n, byte) | Op::Append(n, byte) => {
                        let at = if let Op::Write(at, ..) = op { at } else { written_to };
                        let result = d.write(at, &data(n, byte));
                        prop_assert_eq!(&result, &plain.write(at, &data(n, byte)));
                        written_to = if result.is_ok() { at + n } else { 0 };
                    }
                    Op::Discard(at, n) => {
                        prop_assert_eq!(d.discard(at, n), plain.discard(at, n));
                    }
                    Op::StartFlush if started.is_none() => {
                        d.start_flush().unwrap();
                        started = Some(plain.clone());
                    }
                    Op::FinishFlush if let Some(mut had) = started.take() => {
                        d.finish_flush().unwrap();
                        prop_assert!(d.flush_is_done());
                        let mut all = [data(BLOCKS, 0), data(BLOCKS, 0)];
                        d.device.device.device.safe.read(0, &mut all[0]).unwrap();
                        had.read(0, &mut all[1]).unwrap();
                        prop_assert!(all[0] == all[1]);
                    }
                    Op::StartFlush | Op::FinishFlush => {}
                    Op::Flush => {
                        prop_assert_eq!(d.flush(), plain.flush());
                        let mut all = [data(BLOCKS, 0), data(BLOCKS, 0)];
                        let disk = &mut d.device.device.device.disk;
                        disk.read(0, &mut all[0]).unwrap();
                        plain.read(0, &mut all[1]).unwrap();
                        prop_assert!(all[0] == all[1]);
                    }
                }
            }
        }
    }
}
