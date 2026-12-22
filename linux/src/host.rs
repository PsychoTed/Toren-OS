// SPDX-License-Identifier: MIT OR Apache-2.0

/// Access to a mapped range. Writable and executable at once does not exist (W^X, ADR-0015).
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Protection {
    None,
    Read,
    ReadWrite,
    ReadExecute,
}

impl Protection {
    pub fn readable(self) -> bool {
        self != Protection::None
    }

    pub fn writable(self) -> bool {
        self == Protection::ReadWrite
    }
}

/// The two output streams a program starts with.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Stream {
    Output,
    Error,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Clock {
    /// Nanoseconds since 1970.
    Real,
    /// Nanoseconds since boot.
    Monotonic,
}

/// Why the host could not do something. There is one Linux error number for each.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum HostError {
    /// The memory is not accessible.
    Fault,
    NoMemory,
    /// The process lacks the capability.
    Denied,
    NotSupported,
    Io,
}

/// What the translation needs from the system below it. On Toren that is the native system calls
/// and IPC; in the tests it is a traced process on Linux.
///
/// The library checks every address against its own map of the program before it calls the host,
/// but the program can change its memory by other means, so the host must still answer
/// [`HostError::Fault`] instead of crashing.
pub trait Host {
    fn read_memory(&mut self, addr: u64, buf: &mut [u8]) -> Result<(), HostError>;
    fn write_memory(&mut self, addr: u64, data: &[u8]) -> Result<(), HostError>;

    /// Map zeroed pages at exactly `addr`, where nothing is mapped. Page-aligned.
    fn map(&mut self, addr: u64, len: u64, prot: Protection) -> Result<(), HostError>;
    /// Remove mapped pages. The whole range is mapped.
    fn unmap(&mut self, addr: u64, len: u64) -> Result<(), HostError>;
    /// Change the access of mapped pages. The whole range is mapped.
    fn protect(&mut self, addr: u64, len: u64, prot: Protection) -> Result<(), HostError>;

    /// Set the calling thread's FS base, used for thread-local storage.
    fn set_fs_base(&mut self, value: u64) -> Result<(), HostError>;

    /// Write to the console and return how many bytes were taken (at least one).
    fn write_console(&mut self, stream: Stream, data: &[u8]) -> Result<usize, HostError>;
    /// Wait for input and return how many bytes were read, 0 at the end of the input.
    fn read_console(&mut self, buf: &mut [u8]) -> Result<usize, HostError>;
    /// Wait for console input until `deadline` (monotonic nanoseconds, `u64::MAX` for no limit).
    /// True when a read would not wait.
    fn wait_console(&mut self, deadline: u64) -> bool;
    /// Columns and rows, or `None` when the program does not run on a terminal.
    fn console_size(&mut self) -> Option<(u16, u16)>;

    fn now(&mut self, clock: Clock) -> u64;
    /// Sleep until `deadline` (monotonic nanoseconds, `u64::MAX` for no limit).
    fn sleep_until(&mut self, deadline: u64);
    fn yield_now(&mut self);
    fn random(&mut self, buf: &mut [u8]) -> Result<(), HostError>;
}

#[cfg(test)]
pub mod testing {
    use super::*;
    use crate::memory::PAGE;
    use std::collections::BTreeMap;

    pub struct Page {
        pub prot: Protection,
        pub data: Vec<u8>,
    }

    /// A host in memory. It panics when the library breaks the contract of [`Host`].
    #[derive(Default)]
    pub struct TestHost {
        pub pages: BTreeMap<u64, Page>,
        pub fs_base: u64,
        pub output: Vec<u8>,
        pub errors: Vec<u8>,
        pub input: Vec<u8>,
        pub size: Option<(u16, u16)>,
        pub time: u64,
        /// The most bytes one console call takes; 0 for no limit.
        pub console_limit: usize,
    }

    fn pages(addr: u64, len: u64) -> impl Iterator<Item = u64> {
        assert!(
            addr.is_multiple_of(PAGE) && len.is_multiple_of(PAGE) && len > 0,
            "{addr:#x}+{len:#x}"
        );
        (addr..addr + len).step_by(PAGE as usize)
    }

    impl Host for TestHost {
        fn read_memory(&mut self, addr: u64, buf: &mut [u8]) -> Result<(), HostError> {
            for (at, byte) in (addr..).zip(buf) {
                let page = self
                    .pages
                    .get(&(at & !(PAGE - 1)))
                    .filter(|p| p.prot.readable())
                    .ok_or(HostError::Fault)?;
                *byte = page.data[(at % PAGE) as usize];
            }
            Ok(())
        }

        fn write_memory(&mut self, addr: u64, data: &[u8]) -> Result<(), HostError> {
            for (at, byte) in (addr..).zip(data) {
                let page = self
                    .pages
                    .get_mut(&(at & !(PAGE - 1)))
                    .filter(|p| p.prot.writable());
                page.ok_or(HostError::Fault)?.data[(at % PAGE) as usize] = *byte;
            }
            Ok(())
        }

        fn map(&mut self, addr: u64, len: u64, prot: Protection) -> Result<(), HostError> {
            for at in pages(addr, len) {
                let old = self.pages.insert(
                    at,
                    Page {
                        prot,
                        data: vec![0; PAGE as usize],
                    },
                );
                assert!(old.is_none(), "page {at:#x} mapped twice");
            }
            Ok(())
        }

        fn unmap(&mut self, addr: u64, len: u64) -> Result<(), HostError> {
            for at in pages(addr, len) {
                self.pages.remove(&at).expect("unmapped page");
            }
            Ok(())
        }

        fn protect(&mut self, addr: u64, len: u64, prot: Protection) -> Result<(), HostError> {
            for at in pages(addr, len) {
                self.pages.get_mut(&at).expect("unmapped page").prot = prot;
            }
            Ok(())
        }

        fn set_fs_base(&mut self, value: u64) -> Result<(), HostError> {
            self.fs_base = value;
            Ok(())
        }

        fn write_console(&mut self, stream: Stream, data: &[u8]) -> Result<usize, HostError> {
            let n = if self.console_limit == 0 {
                data.len()
            } else {
                data.len().min(self.console_limit)
            };
            match stream {
                Stream::Output => self.output.extend_from_slice(&data[..n]),
                Stream::Error => self.errors.extend_from_slice(&data[..n]),
            }
            Ok(n)
        }

        fn read_console(&mut self, buf: &mut [u8]) -> Result<usize, HostError> {
            let n = buf.len().min(self.input.len());
            buf[..n].copy_from_slice(&self.input[..n]);
            self.input.drain(..n);
            Ok(n)
        }

        fn wait_console(&mut self, deadline: u64) -> bool {
            if self.input.is_empty() {
                self.sleep_until(deadline);
            }
            !self.input.is_empty()
        }

        fn console_size(&mut self) -> Option<(u16, u16)> {
            self.size
        }

        fn now(&mut self, clock: Clock) -> u64 {
            match clock {
                Clock::Real => self.time + 1_000_000_000_000,
                Clock::Monotonic => self.time,
            }
        }

        fn sleep_until(&mut self, deadline: u64) {
            assert_ne!(deadline, u64::MAX, "the program would sleep forever");
            self.time = self.time.max(deadline);
        }

        fn yield_now(&mut self) {}

        fn random(&mut self, buf: &mut [u8]) -> Result<(), HostError> {
            buf.fill(0xA5);
            Ok(())
        }
    }
}
