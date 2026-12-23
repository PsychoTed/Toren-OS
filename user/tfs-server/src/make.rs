// SPDX-License-Identifier: MIT OR Apache-2.0
//! `tfs-server IMAGE OFFSET BYTES` on the build host: a new, unencrypted TFS pool in part of a
//! disk image, the same as the service makes on a virtual test disk. Only zeros are written over:
//! a range that holds anything is refused.

use crate::service::{DiskKind, Service, classify};
use std::fs::File;
use std::io::Read as _;
use std::os::unix::fs::FileExt as _;
use std::process::ExitCode;
use std::string::{String, ToString as _};
use std::time::{SystemTime, UNIX_EPOCH};
use tfs::dev::{BlockDevice, IoError, check_range};
use tfs::format::BLOCK_SIZE;

struct Part {
    file: File,
    offset: u64,
    blocks: u64,
}

impl Part {
    fn at(&self, block: u64, len: usize) -> Result<u64, IoError> {
        check_range(self.blocks, block, len)?;
        Ok(self.offset + block * BLOCK_SIZE as u64)
    }
}

impl BlockDevice for Part {
    fn block_count(&self) -> u64 {
        self.blocks
    }
    fn read(&mut self, block: u64, buf: &mut [u8]) -> Result<(), IoError> {
        let at = self.at(block, buf.len())?;
        self.file
            .read_exact_at(buf, at)
            .map_err(|_| IoError::Medium { block })
    }
    fn write(&mut self, block: u64, buf: &[u8]) -> Result<(), IoError> {
        let at = self.at(block, buf.len())?;
        self.file
            .write_all_at(buf, at)
            .map_err(|_| IoError::Medium { block })
    }
    fn flush(&mut self) -> Result<(), IoError> {
        self.file
            .sync_data()
            .map_err(|_| IoError::Medium { block: 0 })
    }
    fn discard(&mut self, _block: u64, _count: u64) -> Result<(), IoError> {
        Ok(())
    }
}

pub fn main() -> ExitCode {
    match run() {
        Ok(()) => ExitCode::SUCCESS,
        Err(why) => {
            std::eprintln!("tfs-server: {why}");
            ExitCode::FAILURE
        }
    }
}

fn run() -> Result<(), String> {
    let args: std::vec::Vec<_> = std::env::args().skip(1).collect();
    let [image, offset, bytes] = args.as_slice() else {
        return Err("usage: tfs-server IMAGE OFFSET BYTES".to_string());
    };
    let number = |text: &String| {
        let n = text.parse().ok();
        n.filter(|n: &u64| n.is_multiple_of(BLOCK_SIZE as u64))
            .ok_or_else(|| std::format!("not a multiple of {BLOCK_SIZE}: {text}"))
    };
    let io = |e: std::io::Error| e.to_string();
    let (offset, bytes) = (number(offset)?, number(bytes)?);
    let file = File::options()
        .read(true)
        .write(true)
        .open(image)
        .map_err(io)?;
    if offset
        .checked_add(bytes)
        .is_none_or(|end| file.metadata().is_ok_and(|m| end > m.len()))
    {
        return Err("the pool would end after the image".to_string());
    }
    let mut part = Part {
        file,
        offset,
        blocks: bytes / BLOCK_SIZE as u64,
    };
    if classify(&mut part).ok() != Some(DiskKind::Blank) {
        return Err("that part of the image is not empty".to_string());
    }
    let mut seed = [0; 32];
    File::open("/dev/urandom")
        .and_then(|mut f| f.read_exact(&mut seed))
        .map_err(io)?;
    let now = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0, |t| t.as_nanos() as u64);
    Service::create(part, seed, now)
        .map(|_| ())
        .map_err(|e| std::format!("no pool: {e:?}"))
}
