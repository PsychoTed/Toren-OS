// SPDX-License-Identifier: MIT OR Apache-2.0

use crate::HostError;
use linux_raw_sys::errno as raw;

/// A Linux error number (1 to 4095).
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct Errno(u16);

macro_rules! errnos {
    ($($name:ident)*) => {
        impl Errno {
            $(pub const $name: Errno = Errno(raw::$name as u16);)*
        }
    };
}

errnos! {
    E2BIG EACCES EAGAIN EBADF EBUSY ECHILD EEXIST EFAULT EINVAL EIO EISDIR ELIBBAD ELOOP EMFILE ENAMETOOLONG EINTR ENODEV ENOEXEC EFBIG EPIPE EOVERFLOW EAFNOSUPPORT ENOTSOCK
    ENOENT ENOMEM ENOSPC EXDEV ENOSYS ENOTDIR ENOTEMPTY ENOTTY EOPNOTSUPP EPERM ERANGE ENXIO EROFS ESPIPE ESRCH
    ETIMEDOUT EISCONN ENOBUFS ENOTCONN EADDRINUSE EADDRNOTAVAIL ECONNREFUSED ECONNRESET ECONNABORTED EINPROGRESS EALREADY EDESTADDRREQ EMSGSIZE ENETUNREACH ENOPROTOOPT EPROTONOSUPPORT EPROTOTYPE ESOCKTNOSUPPORT
}

impl Errno {
    /// Not for programs: the call has to wait, see [`Process::wait`].
    ///
    /// [`Process::wait`]: crate::Process::wait
    pub(crate) const WAIT: Errno = Errno(4096);

    /// What a filter for system calls answers with (`SECCOMP_RET_ERRNO`). `None` for 0, which is no error.
    pub(crate) fn from_filter(data: u32) -> Option<Errno> {
        (data != 0).then_some(Errno(data.min(4095) as u16))
    }

    pub fn code(self) -> u16 {
        self.0
    }

    /// The value a Linux system call returns in `rax` for this error.
    pub fn to_register(self) -> u64 {
        i64::from(self.0).wrapping_neg() as u64
    }
}

impl From<HostError> for Errno {
    fn from(e: HostError) -> Self {
        match e {
            HostError::Fault => Errno::EFAULT,
            HostError::NoMemory => Errno::ENOMEM,
            HostError::Denied => Errno::EACCES,
            HostError::NotSupported => Errno::ENOSYS,
            HostError::Io => Errno::EIO,
            HostError::NotFound => Errno::ENOENT,
            HostError::Exists => Errno::EEXIST,
            HostError::NotFolder => Errno::ENOTDIR,
            HostError::IsFolder => Errno::EISDIR,
            HostError::NotEmpty => Errno::ENOTEMPTY,
            HostError::NoSpace => Errno::ENOSPC,
            HostError::ReadOnly => Errno::EROFS,
            HostError::TooLarge => Errno::EFBIG,
            HostError::Broken => Errno::EPIPE,
            HostError::BadName => Errno::EINVAL,
            HostError::Sealed => Errno::EPERM,
            HostError::OtherPlace => Errno::EXDEV,
            HostError::Busy => Errno::EBUSY,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn errors_are_small_negative_numbers() {
        assert_eq!(Errno::EPERM.to_register(), u64::MAX);
        assert_eq!(Errno::ENOSYS.to_register() as i64, -38);
        assert_eq!(Errno::from(HostError::Fault).code(), 14);
    }
}
