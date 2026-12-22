// SPDX-License-Identifier: MIT OR Apache-2.0

//! The program's file descriptors, and the open files they stand for.

use crate::paths::Location;
use crate::{End, Entry, Errno, Node, Pipe, Stream};
use alloc::vec::Vec;
use linux_raw_sys::general as raw;

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Device {
    Null,
    Zero,
    Random,
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub enum Object {
    /// The console: which directions work, and where output goes.
    Console {
        input: bool,
        output: Option<Stream>,
    },
    Device(Device),
    Pipe(Pipe, End),
    File(Node),
    Folder(Location),
}

/// An open file. `dup` gives two descriptors for the same one, with one offset.
#[derive(Clone, Debug)]
pub struct Open {
    pub file: Object,
    pub offset: u64,
    /// The `O_*` flags that `fcntl(F_GETFL)` returns.
    pub flags: u32,
    /// The folder's contents, read when the program starts to list it, so that removing files
    /// while listing never skips one.
    pub listing: Option<Vec<Entry>>,
}

impl Open {
    pub fn new(file: Object, flags: u32) -> Open {
        Open {
            file,
            offset: 0,
            flags,
            listing: None,
        }
    }

    pub fn readable(&self) -> bool {
        self.flags & raw::O_PATH == 0 && self.flags & raw::O_ACCMODE != raw::O_WRONLY
    }

    pub fn writable(&self) -> bool {
        self.flags & raw::O_PATH == 0 && self.flags & raw::O_ACCMODE != raw::O_RDONLY
    }
}

#[derive(Clone, Copy, Debug)]
struct Descriptor {
    open: usize,
    close_on_exec: bool,
}

#[derive(Debug)]
pub struct Descriptors {
    table: Vec<Option<Descriptor>>,
    /// Open files with the number of descriptors for each.
    opens: Vec<Option<(Open, usize)>>,
}

/// The index of a file descriptor argument: an `int`, so the upper half does not count.
fn index(fd: u64) -> Result<usize, Errno> {
    usize::try_from(fd as u32 as i32).map_err(|_| Errno::EBADF)
}

/// The first empty place in `table` from `lowest`, which may be past its end.
fn free_slot<T>(table: &[Option<T>], lowest: usize) -> usize {
    (lowest..table.len())
        .find(|i| matches!(table.get(*i), Some(None)))
        .unwrap_or(table.len().max(lowest))
}

fn put<T: Clone>(table: &mut Vec<Option<T>>, at: usize, value: T) {
    if at >= table.len() {
        table.resize(at.saturating_add(1), None);
    }
    if let Some(slot) = table.get_mut(at) {
        *slot = Some(value);
    }
}

impl Descriptors {
    /// Input, output and errors on the console. On a terminal all three go both ways.
    pub fn new(terminal: bool) -> Descriptors {
        let mut files = Descriptors {
            table: Vec::new(),
            opens: Vec::new(),
        };
        for output in [None, Some(Stream::Output), Some(Stream::Error)] {
            let (file, flags) = if terminal {
                (
                    Object::Console {
                        input: true,
                        output: output.or(Some(Stream::Output)),
                    },
                    raw::O_RDWR,
                )
            } else {
                let flags = if output.is_some() {
                    raw::O_WRONLY
                } else {
                    raw::O_RDONLY
                };
                (
                    Object::Console {
                        input: output.is_none(),
                        output,
                    },
                    flags,
                )
            };
            // Three descriptors always fit.
            let _ = files.open(Open::new(file, flags), usize::MAX, false);
        }
        files
    }

    /// Whether one more file can be opened.
    pub fn check_room(&self, limit: usize) -> Result<(), Errno> {
        if free_slot(&self.table, 0) < limit {
            Ok(())
        } else {
            Err(Errno::EMFILE)
        }
    }

    /// The folders that are open.
    pub fn folders_mut(&mut self) -> impl Iterator<Item = &mut Location> {
        self.opens
            .iter_mut()
            .flatten()
            .filter_map(|(open, _)| match &mut open.file {
                Object::Folder(location) => Some(location),
                _ => None,
            })
    }

    fn descriptor(&self, fd: u64) -> Result<Descriptor, Errno> {
        self.table
            .get(index(fd)?)
            .copied()
            .flatten()
            .ok_or(Errno::EBADF)
    }

    pub fn get(&self, fd: u64) -> Result<&Open, Errno> {
        let open = self.descriptor(fd)?.open;
        self.opens
            .get(open)
            .and_then(Option::as_ref)
            .map(|(open, _)| open)
            .ok_or(Errno::EBADF)
    }

    pub fn get_mut(&mut self, fd: u64) -> Result<&mut Open, Errno> {
        let open = self.descriptor(fd)?.open;
        self.opens
            .get_mut(open)
            .and_then(Option::as_mut)
            .map(|(open, _)| open)
            .ok_or(Errno::EBADF)
    }

    /// The lowest free descriptor below `limit` for a newly opened file.
    pub fn open(&mut self, open: Open, limit: usize, close_on_exec: bool) -> Result<u64, Errno> {
        let fd = free_slot(&self.table, 0);
        if fd >= limit {
            return Err(Errno::EMFILE);
        }
        let place = free_slot(&self.opens, 0);
        put(&mut self.opens, place, (open, 1));
        put(
            &mut self.table,
            fd,
            Descriptor {
                open: place,
                close_on_exec,
            },
        );
        Ok(fd as u64)
    }

    /// Close `fd`. Returns the open file when that was its last descriptor.
    pub fn close(&mut self, fd: u64) -> Result<Option<Open>, Errno> {
        let place = self.descriptor(fd)?.open;
        if let Some(slot) = self.table.get_mut(index(fd)?) {
            *slot = None;
        }
        let slot = self.opens.get_mut(place).ok_or(Errno::EBADF)?;
        match slot {
            Some((_, count)) if *count > 1 => {
                *count = count.saturating_sub(1);
                Ok(None)
            }
            _ => Ok(slot.take().map(|(open, _)| open)),
        }
    }

    pub fn close_on_exec(&self, fd: u64) -> Result<bool, Errno> {
        Ok(self.descriptor(fd)?.close_on_exec)
    }

    pub fn set_close_on_exec(&mut self, fd: u64, on: bool) -> Result<(), Errno> {
        let slot = self
            .table
            .get_mut(index(fd)?)
            .and_then(Option::as_mut)
            .ok_or(Errno::EBADF)?;
        slot.close_on_exec = on;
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
        let open = self.descriptor(fd)?.open;
        let to = free_slot(&self.table, lowest);
        if to >= limit {
            return Err(Errno::EMFILE);
        }
        self.share(open, to, close_on_exec);
        Ok(to as u64)
    }

    /// A copy of `fd` at `to`, another number, which is closed first if it was open. Returns what
    /// [`Descriptors::close`] does.
    pub fn duplicate_to(
        &mut self,
        fd: u64,
        to: u64,
        limit: usize,
        close_on_exec: bool,
    ) -> Result<Option<Open>, Errno> {
        let open = self.descriptor(fd)?.open;
        let place = index(to)
            .ok()
            .filter(|to| *to < limit)
            .ok_or(Errno::EBADF)?;
        let closed = self.close(to).unwrap_or(None);
        self.share(open, place, close_on_exec);
        Ok(closed)
    }

    fn share(&mut self, open: usize, to: usize, close_on_exec: bool) {
        if let Some(Some((_, count))) = self.opens.get_mut(open) {
            *count = count.saturating_add(1);
        }
        put(
            &mut self.table,
            to,
            Descriptor {
                open,
                close_on_exec,
            },
        );
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn descriptors_take_the_lowest_free_number() {
        let mut f = Descriptors::new(false);
        assert_eq!(f.duplicate(1, 0, 8, true), Ok(3));
        assert!(f.close(0).unwrap().is_some());
        assert_eq!(f.duplicate(3, 0, 8, false), Ok(0));
        assert_eq!(
            f.get(0).unwrap().file,
            Object::Console {
                input: false,
                output: Some(Stream::Output)
            }
        );
        assert_eq!(
            (f.close_on_exec(3), f.close_on_exec(0)),
            (Ok(true), Ok(false))
        );
        assert_eq!(f.duplicate(1, 6, 8, false), Ok(6));
        assert_eq!(f.duplicate(1, 6, 8, false), Ok(7));
        assert_eq!(f.duplicate(1, 6, 8, false), Err(Errno::EMFILE));
        assert!(f.duplicate_to(2, 8, 8, false).is_err());
    }

    #[test]
    fn copies_share_one_open_file_until_the_last_is_closed() {
        let mut f = Descriptors::new(false);
        assert_eq!(f.open(Open::new(Object::File(9), 0), 8, false), Ok(3));
        assert!(f.duplicate_to(3, 1, 8, false).unwrap().is_some());
        f.get_mut(1).unwrap().offset = 5;
        assert_eq!(f.get(3).unwrap().offset, 5);
        assert!(f.close(3).unwrap().is_none());
        assert_eq!(f.close(1).unwrap().unwrap().file, Object::File(9));
        // The place of the open file is used again.
        assert_eq!(f.open(Open::new(Object::File(8), 0), 8, false), Ok(1));
        assert_eq!(f.get(1).unwrap().offset, 0);
        assert_eq!(f.get(3).err(), Some(Errno::EBADF));
    }

    #[test]
    fn only_the_lower_half_of_the_register_counts() {
        let mut f = Descriptors::new(false);
        assert!(f.get(0xFFFF_FFFF_0000_0001).is_ok());
        for bad in [3, u64::MAX, 0x8000_0000] {
            assert_eq!(f.close(bad).err(), Some(Errno::EBADF));
        }
    }
}
