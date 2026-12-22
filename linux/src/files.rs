// SPDX-License-Identifier: MIT OR Apache-2.0

//! The program's file descriptors.

use crate::{Errno, Stream};
use alloc::vec::Vec;

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum File {
    Input,
    Output(Stream),
}

#[derive(Clone, Copy, Debug)]
struct Descriptor {
    file: File,
    close_on_exec: bool,
}

#[derive(Debug)]
pub struct Files {
    table: Vec<Option<Descriptor>>,
}

/// The index of a file descriptor argument: an `int`, so the upper half does not count.
fn index(fd: u64) -> Result<usize, Errno> {
    usize::try_from(fd as u32 as i32).map_err(|_| Errno::EBADF)
}

impl Files {
    /// Input, output and errors on the console.
    pub fn new() -> Files {
        let open = |file| {
            Some(Descriptor {
                file,
                close_on_exec: false,
            })
        };
        Files {
            table: [
                File::Input,
                File::Output(Stream::Output),
                File::Output(Stream::Error),
            ]
            .map(open)
            .into(),
        }
    }

    fn slot(&mut self, fd: u64) -> Result<&mut Descriptor, Errno> {
        self.table
            .get_mut(index(fd)?)
            .and_then(Option::as_mut)
            .ok_or(Errno::EBADF)
    }

    pub fn get(&self, fd: u64) -> Result<File, Errno> {
        self.table
            .get(index(fd)?)
            .copied()
            .flatten()
            .map(|d| d.file)
            .ok_or(Errno::EBADF)
    }

    pub fn close(&mut self, fd: u64) -> Result<(), Errno> {
        self.get(fd)?;
        if let Some(slot) = self.table.get_mut(index(fd)?) {
            *slot = None;
        }
        Ok(())
    }

    pub fn close_on_exec(&mut self, fd: u64) -> Result<bool, Errno> {
        Ok(self.slot(fd)?.close_on_exec)
    }

    pub fn set_close_on_exec(&mut self, fd: u64, on: bool) -> Result<(), Errno> {
        self.slot(fd)?.close_on_exec = on;
        Ok(())
    }

    /// A copy of `fd` in the lowest free place from `lowest`, below `limit`.
    pub fn duplicate(
        &mut self,
        fd: u64,
        lowest: usize,
        limit: usize,
        close_on_exec: bool,
    ) -> Result<u64, Errno> {
        let file = self.get(fd)?;
        let free = (lowest..limit)
            .find(|i| self.table.get(*i).is_none_or(Option::is_none))
            .ok_or(Errno::EMFILE)?;
        self.put(
            free,
            Descriptor {
                file,
                close_on_exec,
            },
        );
        Ok(free as u64)
    }

    /// A copy of `fd` at `to`, which is closed first if it was open.
    pub fn duplicate_to(
        &mut self,
        fd: u64,
        to: u64,
        limit: usize,
        close_on_exec: bool,
    ) -> Result<u64, Errno> {
        let file = self.get(fd)?;
        let to = index(to)
            .ok()
            .filter(|to| *to < limit)
            .ok_or(Errno::EBADF)?;
        self.put(
            to,
            Descriptor {
                file,
                close_on_exec,
            },
        );
        Ok(to as u64)
    }

    fn put(&mut self, at: usize, descriptor: Descriptor) {
        if at >= self.table.len() {
            self.table.resize(at.saturating_add(1), None);
        }
        if let Some(slot) = self.table.get_mut(at) {
            *slot = Some(descriptor);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn descriptors_take_the_lowest_free_number() {
        let mut f = Files::new();
        assert_eq!(f.duplicate(1, 0, 8, true), Ok(3));
        assert_eq!(f.close(0), Ok(()));
        assert_eq!(f.duplicate(3, 0, 8, false), Ok(0));
        assert_eq!(f.get(0), Ok(File::Output(Stream::Output)));
        assert_eq!(
            (f.close_on_exec(3), f.close_on_exec(0)),
            (Ok(true), Ok(false))
        );
        assert_eq!(f.duplicate(1, 6, 8, false), Ok(6));
        assert_eq!(f.duplicate(1, 6, 8, false), Ok(7));
        assert_eq!(f.duplicate(1, 6, 8, false), Err(Errno::EMFILE));
        assert_eq!(f.duplicate_to(2, 1, 8, false), Ok(1));
        assert_eq!(f.get(1), Ok(File::Output(Stream::Error)));
        assert_eq!(f.duplicate_to(2, 8, 8, false), Err(Errno::EBADF));
    }

    #[test]
    fn only_the_lower_half_of_the_register_counts() {
        let mut f = Files::new();
        assert!(f.get(0xFFFF_FFFF_0000_0001).is_ok());
        for bad in [3, u64::MAX, 0x8000_0000] {
            assert_eq!(f.close(bad), Err(Errno::EBADF));
        }
    }
}
