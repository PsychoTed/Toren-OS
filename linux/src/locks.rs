// SPDX-License-Identifier: MIT OR Apache-2.0

//! Locks on files: `fcntl` locks parts of a file, `flock` all of it. They keep out only programs that
//! ask for a lock too, and the two kinds do not see each other.

use crate::calls::{Reply, int};
use crate::files::Object;
use crate::process::Process;
use crate::{Errno, Files, Host, Lock, LockOwner, Node, Source};
use linux_raw_sys::general as raw;

/// The end of a lock on everything after its start.
const NO_END: u64 = 1 << 63;

/// `struct flock`: type and whence, start, length, owner.
type Flock = [u8; 32];

impl Process {
    pub(crate) fn fcntl_lock(
        &mut self,
        host: &mut impl Host,
        fd: u64,
        command: u32,
        addr: u64,
    ) -> Reply {
        let open = self.files.get(fd)?;
        if open.flags & raw::O_PATH != 0 {
            return Err(Errno::EBADF);
        }
        let (readable, writable, shared) = (open.readable(), open.writable(), open.shared);
        let node = lockable(&open.object);
        let mut data: Flock = self.get(host, addr)?;
        let [k0, k1, w0, w1, _, _, _, _, rest @ ..] = data;
        let (kind, whence) = (u16::from_le_bytes([k0, k1]), u16::from_le_bytes([w0, w1]));
        let ([start, len, owner], _) = rest.as_chunks::<8>() else {
            return Err(Errno::EINVAL);
        };
        let base = match whence.into() {
            raw::SEEK_SET => 0,
            raw::SEEK_CUR => host.files().open_state(shared).position,
            raw::SEEK_END => match node {
                Some(node) => host.files().metadata(node)?.size,
                None => 0,
            },
            _ => return Err(Errno::EINVAL),
        };
        let (start, end) = part(base, i64::from_le_bytes(*start), i64::from_le_bytes(*len))?;
        let own = matches!(command, raw::F_GETLK | raw::F_SETLK | raw::F_SETLKW);
        // A number here is refused, so that it can get a meaning later.
        if !own && int(u64::from_le_bytes(*owner)) != 0 {
            return Err(Errno::EINVAL);
        }
        let owner = if own {
            LockOwner::Program
        } else {
            LockOwner::Open(shared)
        };
        let ask = matches!(command, raw::F_GETLK | raw::F_OFD_GETLK);
        let write = match kind.into() {
            raw::F_RDLCK if ask || readable => false,
            raw::F_WRLCK if ask || writable => true,
            raw::F_RDLCK | raw::F_WRLCK => return Err(Errno::EBADF),
            raw::F_UNLCK if !ask => {
                if let Some(node) = node {
                    host.files().unlock(node, owner, start, end)?;
                }
                return Ok(0);
            }
            _ => return Err(Errno::EINVAL),
        };
        let lock = Lock {
            owner,
            write,
            start,
            end,
        };
        if !ask {
            let wait = matches!(command, raw::F_SETLKW | raw::F_OFD_SETLKW);
            return self.lock(host, node, lock, wait);
        }
        let found = match node {
            Some(node) => host.files().find_lock(node, lock),
            None => None,
        };
        let Some((found, pid)) = found else {
            data[..2].copy_from_slice(&(raw::F_UNLCK as u16).to_le_bytes());
            self.memory.write(host, addr, &data)?;
            return Ok(0);
        };
        let kind = if found.write {
            raw::F_WRLCK
        } else {
            raw::F_RDLCK
        };
        let len = if found.end >= NO_END {
            0
        } else {
            found.end.saturating_sub(found.start)
        };
        // An open file can belong to several programs.
        let pid = if found.owner == LockOwner::Program {
            pid
        } else {
            u32::MAX
        };
        data[..2].copy_from_slice(&(kind as u16).to_le_bytes());
        data[2..4].copy_from_slice(&(raw::SEEK_SET as u16).to_le_bytes());
        data[8..16].copy_from_slice(&found.start.to_le_bytes());
        data[16..24].copy_from_slice(&len.to_le_bytes());
        data[24..28].copy_from_slice(&pid.to_le_bytes());
        self.memory.write(host, addr, &data)?;
        Ok(0)
    }

    pub(crate) fn flock(&mut self, host: &mut impl Host, fd: u64, operation: u64) -> Reply {
        let operation = int(operation);
        let write = match operation & !raw::LOCK_NB {
            raw::LOCK_SH => Some(false),
            raw::LOCK_EX => Some(true),
            raw::LOCK_UN => None,
            _ => return Err(Errno::EINVAL),
        };
        let open = self.files.get(fd)?;
        if open.flags & raw::O_PATH != 0 {
            return Err(Errno::EBADF);
        }
        let owner = LockOwner::Whole(open.shared);
        let node = lockable(&open.object);
        if let (Some(node), None) = (node, write) {
            host.files().unlock(node, owner, 0, NO_END)?;
        }
        let Some(write) = write else {
            return Ok(0);
        };
        let lock = Lock {
            owner,
            write,
            start: 0,
            end: NO_END,
        };
        match self.lock(host, node, lock, false) {
            Err(Errno::EAGAIN) => {}
            result => return result,
        }
        // Whoever cannot change its lock loses the one it had. Two programs that both want to go
        // from reading to writing would otherwise wait for each other.
        if let Some(node) = node {
            host.files().unlock(node, owner, 0, NO_END)?;
        }
        self.lock(host, node, lock, operation & raw::LOCK_NB == 0)
    }

    fn lock(&mut self, host: &mut impl Host, node: Option<Node>, lock: Lock, wait: bool) -> Reply {
        // Other programs cannot open our pipes, so nobody would notice a lock on one.
        let Some(node) = node else {
            return Ok(0);
        };
        let deadline = if wait { u64::MAX } else { 0 };
        while !host.files().lock(node, lock)? {
            if !wait || !self.wait(host, &[Source::Unlocked(node, lock)], deadline)? {
                return Err(Errno::EAGAIN);
            }
        }
        Ok(0)
    }
}

fn lockable(object: &Object) -> Option<Node> {
    match object {
        Object::File(node) => Some(*node),
        Object::Folder(location) => Some(location.node()),
        Object::Console { .. } | Object::Device(_) | Object::Pipe(..) => None,
    }
}

/// The first byte and the one after the last. A negative length is the part before the start.
fn part(base: u64, start: i64, len: i64) -> Result<(u64, u64), Errno> {
    let base = i64::try_from(base).map_err(|_| Errno::EOVERFLOW)?;
    let start = base.checked_add(start).ok_or(Errno::EOVERFLOW)?;
    let from = u64::try_from(start).map_err(|_| Errno::EINVAL)?;
    match len {
        0 => Ok((from, NO_END)),
        1.. => {
            let end = from.saturating_add(len.unsigned_abs());
            if end > NO_END {
                return Err(Errno::EOVERFLOW);
            }
            Ok((from, end))
        }
        _ => {
            let first = from.checked_sub(len.unsigned_abs()).ok_or(Errno::EINVAL)?;
            Ok((first, from))
        }
    }
}
