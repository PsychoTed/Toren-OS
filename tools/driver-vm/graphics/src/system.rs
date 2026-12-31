// SPDX-License-Identifier: MIT OR Apache-2.0
//! The few things that Rust's library has no safe way to: descriptors sent over sockets, shared memory, and the device
//! `/dev/toren-area` (`../toren-area.c`).

use std::ffi::CStr;
use std::fs::File;
use std::io;
use std::os::fd::{AsRawFd, FromRawFd, OwnedFd, RawFd};
use std::sync::atomic::AtomicU32;
use std::time::Duration;
use std::{mem, ptr};

pub fn check(result: libc::c_int) -> io::Result<libc::c_int> {
    if result < 0 {
        Err(io::Error::last_os_error())
    } else {
        Ok(result)
    }
}

/// Takes a descriptor that a call has just made.
fn own(result: libc::c_int) -> io::Result<OwnedFd> {
    // SAFETY: the call has succeeded, so this is a new descriptor that nobody else has.
    check(result).map(|fd| unsafe { OwnedFd::from_raw_fd(fd) })
}

/// A pair of sockets that keep messages apart. Both are closed when a program is started.
pub fn socket_pair() -> io::Result<(OwnedFd, OwnedFd)> {
    let mut pair = [-1; 2];
    let kind = libc::SOCK_SEQPACKET | libc::SOCK_CLOEXEC;
    // SAFETY: there is room for two descriptors.
    check(unsafe { libc::socketpair(libc::AF_UNIX, kind, 0, pair.as_mut_ptr()) })?;
    Ok((own(pair[0])?, own(pair[1])?))
}

/// Sends one message, with at most two descriptors. Does not wait: `WouldBlock`.
pub fn send(socket: &OwnedFd, data: &[u8], files: &[RawFd]) -> io::Result<()> {
    let mut part = libc::iovec {
        iov_base: data.as_ptr().cast_mut().cast(),
        iov_len: data.len(),
    };
    // Aligned for `cmsghdr`, and enough for two descriptors.
    let mut control = [0_u64; 4];
    // SAFETY: zeros are a valid empty `msghdr`.
    let mut message: libc::msghdr = unsafe { mem::zeroed() };
    message.msg_iov = &raw mut part;
    message.msg_iovlen = 1;
    if !files.is_empty() {
        let bytes = mem::size_of_val(files);
        assert!(files.len() <= 2);
        // SAFETY: `control` has the room that these macros count with, asserted above.
        unsafe {
            message.msg_control = control.as_mut_ptr().cast();
            message.msg_controllen = libc::CMSG_SPACE(bytes as u32) as _;
            let head = libc::CMSG_FIRSTHDR(&raw const message);
            (*head).cmsg_level = libc::SOL_SOCKET;
            (*head).cmsg_type = libc::SCM_RIGHTS;
            (*head).cmsg_len = libc::CMSG_LEN(bytes as u32) as _;
            ptr::copy_nonoverlapping(files.as_ptr().cast(), libc::CMSG_DATA(head), bytes);
        }
    }
    let flags = libc::MSG_NOSIGNAL | libc::MSG_DONTWAIT;
    // SAFETY: the message and all it points to live until the call returns.
    let sent = unsafe { libc::sendmsg(socket.as_raw_fd(), &raw const message, flags) };
    if sent < 0 {
        return Err(io::Error::last_os_error());
    }
    Ok(())
}

/// Waits for one message, and the descriptor that came with it.
pub fn receive(socket: &OwnedFd, data: &mut [u8]) -> io::Result<(usize, Option<OwnedFd>)> {
    let mut part = libc::iovec {
        iov_base: data.as_mut_ptr().cast(),
        iov_len: data.len(),
    };
    let mut control = [0_u64; 3];
    // SAFETY: zeros are a valid empty `msghdr`.
    let mut message: libc::msghdr = unsafe { mem::zeroed() };
    message.msg_iov = &raw mut part;
    message.msg_iovlen = 1;
    message.msg_control = control.as_mut_ptr().cast();
    message.msg_controllen = mem::size_of_val(&control) as _;
    let flags = libc::MSG_CMSG_CLOEXEC;
    // SAFETY: everything in the message points to memory of the length it says.
    let length = unsafe { libc::recvmsg(socket.as_raw_fd(), &raw mut message, flags) };
    if length < 0 {
        return Err(io::Error::last_os_error());
    }
    // SAFETY: Linux has filled in the message. A head that is there has a whole descriptor behind it when it says so.
    let file = unsafe {
        let head = libc::CMSG_FIRSTHDR(&raw const message);
        (!head.is_null()
            && (*head).cmsg_level == libc::SOL_SOCKET
            && (*head).cmsg_type == libc::SCM_RIGHTS
            && (*head).cmsg_len as usize >= libc::CMSG_LEN(4) as usize)
            .then(|| own(libc::CMSG_DATA(head).cast::<RawFd>().read_unaligned()))
    };
    Ok((length as usize, file.transpose()?))
}

pub fn event() -> io::Result<OwnedFd> {
    // SAFETY: no pointers.
    own(unsafe { libc::eventfd(0, libc::EFD_CLOEXEC | libc::EFD_NONBLOCK) })
}

/// A page of counters that another process writes.
pub struct Counters {
    page: ptr::NonNull<AtomicU32>,
    pub file: OwnedFd,
}

impl Counters {
    const BYTES: usize = 4096;

    pub fn new() -> io::Result<Self> {
        // SAFETY: the name is zero-terminated.
        let file = own(unsafe {
            libc::memfd_create(
                c"fences".as_ptr(),
                libc::MFD_CLOEXEC | libc::MFD_ALLOW_SEALING,
            )
        })?;
        // SAFETY: no pointers.
        check(unsafe { libc::ftruncate(file.as_raw_fd(), Self::BYTES as libc::off_t) })?;
        // Or a render process could make it shorter, and reading it would end this program.
        let seals = libc::F_SEAL_SHRINK | libc::F_SEAL_GROW | libc::F_SEAL_SEAL;
        // SAFETY: no pointers.
        check(unsafe { libc::fcntl(file.as_raw_fd(), libc::F_ADD_SEALS, seals) })?;
        // SAFETY: a new mapping, anywhere.
        let page = unsafe {
            libc::mmap(
                ptr::null_mut(),
                Self::BYTES,
                libc::PROT_READ,
                libc::MAP_SHARED,
                file.as_raw_fd(),
                0,
            )
        };
        if page == libc::MAP_FAILED {
            return Err(io::Error::last_os_error());
        }
        let page = ptr::NonNull::new(page.cast()).ok_or(io::ErrorKind::OutOfMemory)?;
        Ok(Self { page, file })
    }

    pub fn get(&self) -> &[AtomicU32] {
        // SAFETY: mapped until this is dropped, aligned, never shorter, and only ever used as atomic numbers.
        unsafe { std::slice::from_raw_parts(self.page.as_ptr(), Self::BYTES / 4) }
    }
}

impl Drop for Counters {
    fn drop(&mut self) {
        // SAFETY: made by `new`, and no reference from `get` can be left.
        unsafe { libc::munmap(self.page.as_ptr().cast(), Self::BYTES) };
    }
}

/// `struct toren_area`.
#[repr(C)]
struct Area {
    start: u64,
    size: u64,
    number: u64,
}
const AREA_OPEN: libc::c_ulong =
    1 << 30 | (size_of::<Area>() as libc::c_ulong) << 16 | (b'T' as libc::c_ulong) << 8 | 0xa0;

/// A descriptor for memory that Toren shows the guest. Reading `device` answers with `number` when nobody has it any more.
pub fn area(device: &File, start: u64, size: u64, number: u64) -> io::Result<OwnedFd> {
    let area = Area {
        start,
        size,
        number,
    };
    // SAFETY: the driver reads one `struct toren_area` and answers with a new descriptor.
    own(unsafe { libc::ioctl(device.as_raw_fd(), AREA_OPEN as _, &raw const area) })
}

/// Waits until one of them has something, and says what, but not longer than `time`.
pub fn wait(files: &mut [libc::pollfd], time: Duration) -> io::Result<()> {
    let time = i32::try_from(time.as_millis()).unwrap_or(i32::MAX);
    // SAFETY: as many valid entries as it says.
    match check(unsafe { libc::poll(files.as_mut_ptr(), files.len() as libc::nfds_t, time) }) {
        Err(error) if error.kind() != io::ErrorKind::Interrupted => Err(error),
        _ => Ok(()),
    }
}

/// Makes a file system visible. There may be one already.
pub fn mount(kind: &CStr, at: &CStr, options: &CStr) {
    let _ = std::fs::create_dir_all(at.to_str().unwrap_or("/"));
    let options = options.as_ptr().cast();
    // SAFETY: all strings are zero-terminated.
    unsafe { libc::mount(kind.as_ptr(), at.as_ptr(), kind.as_ptr(), 0, options) };
}

/// Makes the files in `image` visible. Only what is in use is unpacked, and Linux can forget it again when memory is short.
pub fn open_image(image: &CStr, at: &CStr) -> io::Result<()> {
    std::fs::create_dir_all(at.to_str().unwrap_or("/"))?;
    let flags = libc::MS_RDONLY | libc::MS_NODEV | libc::MS_NOSUID;
    let kind = c"erofs".as_ptr();
    // SAFETY: all strings are zero-terminated, and it takes no data.
    check(unsafe { libc::mount(image.as_ptr(), at.as_ptr(), kind, flags, ptr::null()) })?;
    Ok(())
}
