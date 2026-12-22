// SPDX-License-Identifier: MIT OR Apache-2.0
//! The TFS file service protocol (protocol 3, version 3), shared by `tfs-server`, `tfs-client`
//! and `toren-fs`. Ops 1-9 are path based and stateless: every request names an absolute path.
//! Ops 10-12 (`GRANT`, `REVOKE`, `REVOKE_APP`) come only through the `tfs-powerbox` endpoint
//! without a badge; ops 20-27 only through a capability that `GRANT`, `OPEN` or `CREATE`
//! minted (a badged sender on `tfs-powerbox`, ADR-0037): they name no path, the badge selects
//! one file or folder. See user/README.md, "TFS file service".

use libtoren::wire::{DecodeError, Packet, header};

pub const PROTOCOL: u16 = 3;
pub const VERSION: u16 = 3;

/// `u32 start` + path. Reply: `u32 total`, then entries from `start` while they fit:
/// `u8 kind`, `u8 name_len`, `u64 size`, name.
pub const LIST: u32 = 1;
/// `u64 offset` + path. Reply: `u64 file_size`, then file bytes from `offset` while they fit.
pub const READ: u32 = 2;
/// `u64 offset`, `u16 path_len`, path, data. Offset 0 creates the file if needed and
/// truncates it first. Reply: empty.
pub const WRITE: u32 = 3;
/// Path. Reply: empty.
pub const MKDIR: u32 = 4;
/// Path of a file or an empty directory. Reply: empty.
pub const REMOVE: u32 = 5;
/// `u32 from`: the disk behind the server and its partitions, for `lsblk`. Reply: the disk
/// driver's `DESCRIBE` reply, unchanged (`../block-protocol.rs`). `ERR_NO_DISK` without a disk.
pub const DISKS: u32 = 6;
/// `u16 from_len`, from path, to path: move or rename `from` to `to` in one transaction. An
/// existing file at `to` is replaced atomically (write a temporary file, then rename it over the
/// real one); an existing directory at `to` only if both are directories and it is empty.
/// Reply: empty.
pub const RENAME: u32 = 7;
/// Only on the `tfs-unlock` endpoint: `u8 kind` ([`SECRET_RECOVERY`] with the 32-byte key, or
/// [`SECRET_PASSWORD`] with the password's bytes), then the secret. Mounts the encrypted pool
/// the server found locked. Reply: empty. `ERR_WRONG_SECRET`, `ERR_UNLOCK_COST`, or
/// `ERR_NOT_LOCKED` when there is nothing to unlock.
pub const UNLOCK: u32 = 8;
/// Only on the `tfs-unlock` endpoint: empty. Reply: `u8` pool state (`STATE_*`), `u32` the
/// Argon2id memory budget in KiB (0: a password slot cannot be opened on this computer).
pub const POOL_STATE: u32 = 9;
/// Only unbadged on `tfs-powerbox`: `u8 rights` (`RIGHT_*`), `u64 app`, path of a file or
/// folder. Reply: `u64 badge`, `u8 kind`, `u64 object` (its TFS object number, never reused),
/// `u64 parent` (the object number of the folder it is in; the root's is its own), the name,
/// and one capability (attached): a send capability on `tfs-powerbox` carrying `badge`, for
/// the object ops below. The settings directories and the powerbox's private directory are
/// refused as for `tfs`. `app` is the powerbox's name for the app the grant is for
/// (`REVOKE_APP`); the server only stores it.
pub const GRANT: u32 = 10;
/// Only unbadged on `tfs-powerbox`: `u64 badge`. Removes that grant and everything opened or
/// created through it (version 3; version 2 left those): every later call through any of them
/// fails with `ERR_REVOKED`. Reply: empty. `ERR_NOT_FOUND` if
/// there is no such grant.
pub const REVOKE: u32 = 11;
/// Only unbadged on `tfs-powerbox`: `u64 app`. Removes every grant of `app`, including the ones
/// opened or created through them. Reply: `u32` grants removed.
pub const REVOKE_APP: u32 = 12;
/// Only unbadged on `tfs-powerbox`: `u8 rights`, `u64 app`, `u64 object`, `u64 parent`, as a
/// `GRANT` reply gave them: grant that object again (a grant the user made permanent, ADR-0037
/// section 4), wherever it was renamed to inside `parent`. Reply as `GRANT`, with the name it
/// has now. `ERR_NOT_FOUND` once it was removed or moved to another folder; `ERR_DENIED` if
/// `parent` lies in a protected directory.
pub const GRANT_OBJECT: u32 = 13;

/// Object op: empty. Reply: `u8 kind`, `u8 rights`, `u64 size` (0 for a folder),
/// `u64 modified` (ns), display name (the name it was granted, opened or created under).
pub const STAT: u32 = 20;
/// Object op on a file: `u64 offset`. Reply: `u64 file_size`, then bytes from `offset` while
/// they fit (as `READ`).
pub const READ_AT: u32 = 21;
/// Object op on a folder: `u32 start`. Reply as `LIST`.
pub const LIST_AT: u32 = 22;
/// Object op on a folder: `u8 rights`, relative path below it (names separated by `/`; no
/// `.`, `..`, empty names or leading `/`). Reply: `u8 kind` and a capability for that object,
/// with at most the folder's rights. The settings directories are refused.
pub const OPEN: u32 = 23;
/// Object op on a folder, needs `RIGHT_WRITE`: `u8 kind` (`KIND_FILE` or `KIND_DIR`),
/// `u8 rights`, one name. Creates an empty file or folder there. Reply: a capability for it
/// (no payload).
pub const CREATE: u32 = 24;
/// Object op on a file, needs `RIGHT_WRITE`: `u64 total`, the new contents' size (at most
/// [`MAX_REPLACE`]). Starts a replace; an earlier unfinished one through the same capability
/// is dropped. Reply: empty. `ERR_TOO_LARGE`, or `ERR_BUSY` while other saves hold the
/// server's staging memory.
pub const REPLACE_BEGIN: u32 = 25;
/// Object op: the next bytes of the new contents. Reply: empty.
pub const REPLACE_CHUNK: u32 = 26;
/// Object op: empty. Once exactly `total` bytes arrived, replaces the file's contents in one
/// transaction: a crash leaves the old or the new contents, never a mix. The file keeps its
/// identity, so every grant to it stays valid. Reply: empty. `ERR_REPLACE_STATE` without a
/// begun replace or with the wrong byte count (the replace is dropped either way).
pub const REPLACE_COMMIT: u32 = 27;
/// Reply only: `u32` error code (`ERR_*`).
pub const FAILURE: u32 = 0xffff_ffff;

/// `UNLOCK` secret kinds.
pub const SECRET_RECOVERY: u8 = 1;
pub const SECRET_PASSWORD: u8 = 2;
/// The longest password `UNLOCK` takes, in bytes.
pub const MAX_PASSWORD: usize = 1024;

/// `POOL_STATE` values. Locked: an encrypted pool waits for `UNLOCK`; every file request fails
/// with `ERR_LOCKED` until then.
pub const STATE_RAM: u8 = 0;
pub const STATE_LOCKED: u8 = 1;
pub const STATE_OPEN: u8 = 2;
pub const STATE_OPEN_ENCRYPTED: u8 = 3;

/// Grant rights. Every grant can read; `RIGHT_WRITE` adds changing (replace, create).
pub const RIGHT_READ: u8 = 1;
pub const RIGHT_WRITE: u8 = 2;

/// The largest file `REPLACE_*` takes, in bytes. The server stages the new contents in its
/// memory until `REPLACE_COMMIT` (ADR-0037: larger files will get in-place writes).
pub const MAX_REPLACE: u64 = 1024 * 1024;

pub const KIND_FILE: u8 = 1;
pub const KIND_DIR: u8 = 2;
/// A symbolic link, which Linux programs make. Only `LIST`, `LIST_AT`, `REMOVE` and `RENAME` take
/// one: the service never follows it, so a link cannot lead anybody out of a granted folder.
/// Its size is the length of its target.
pub const KIND_LINK: u8 = 3;
/// Fixed bytes of one `LIST` entry before its name.
pub const ENTRY_HEADER: usize = 10;

pub const ERR_MALFORMED: u32 = 1;
pub const ERR_NOT_FOUND: u32 = 2;
pub const ERR_EXISTS: u32 = 3;
pub const ERR_NOT_A_DIRECTORY: u32 = 4;
pub const ERR_IS_A_DIRECTORY: u32 = 5;
pub const ERR_NOT_EMPTY: u32 = 6;
pub const ERR_NO_SPACE: u32 = 7;
pub const ERR_INVALID_NAME: u32 = 8;
pub const ERR_INTERNAL: u32 = 9;
pub const ERR_NO_DISK: u32 = 10;
/// The disk driver did not answer (`DISKS`).
pub const ERR_DISK: u32 = 11;
/// The endpoint the request came through may not do this (the settings directories, see
/// `tfs-server/src/access.rs`).
pub const ERR_DENIED: u32 = 12;
/// A directory cannot be moved into itself (`RENAME`).
pub const ERR_INVALID_RENAME: u32 = 13;
/// The pool is encrypted and not unlocked yet.
pub const ERR_LOCKED: u32 = 14;
/// `UNLOCK`: no key slot opened with the secret.
pub const ERR_WRONG_SECRET: u32 = 15;
/// `UNLOCK`: the password slots need more Argon2id memory than this computer may spend.
pub const ERR_UNLOCK_COST: u32 = 16;
/// `UNLOCK`: the pool is not locked.
pub const ERR_NOT_LOCKED: u32 = 17;
/// The grant this capability carried was removed (`REVOKE`, `REVOKE_APP`).
pub const ERR_REVOKED: u32 = 18;
/// The server's grant table, or the app's share of it, is full.
pub const ERR_GRANTS_FULL: u32 = 19;
/// `REPLACE_*` out of order, or the byte count did not match.
pub const ERR_REPLACE_STATE: u32 = 20;
/// `REPLACE_BEGIN`: larger than [`MAX_REPLACE`].
pub const ERR_TOO_LARGE: u32 = 21;
/// `REPLACE_BEGIN`: other saves hold the staging memory; try again.
pub const ERR_BUSY: u32 = 22;
/// The path or name is a symbolic link ([`KIND_LINK`]), which this op does not take.
pub const ERR_IS_A_LINK: u32 = 23;

#[allow(dead_code)] // the server does not print errors
pub fn error_text(code: u32) -> &'static str {
    match code {
        ERR_MALFORMED => "malformed request",
        ERR_NOT_FOUND => "no such file or directory",
        ERR_EXISTS => "already exists",
        ERR_NOT_A_DIRECTORY => "not a directory",
        ERR_IS_A_DIRECTORY => "is a directory",
        ERR_NOT_EMPTY => "directory not empty",
        ERR_NO_SPACE => "no space left",
        ERR_INVALID_NAME => "invalid name",
        ERR_NO_DISK => "no disk",
        ERR_DISK => "the disk driver did not answer",
        ERR_DENIED => "permission denied",
        ERR_INVALID_RENAME => "cannot move a directory into itself",
        ERR_LOCKED => "the disk is encrypted and locked",
        ERR_WRONG_SECRET => "wrong password or recovery key",
        ERR_UNLOCK_COST => {
            "this computer has too little memory for the password; use the recovery key"
        }
        ERR_NOT_LOCKED => "not locked",
        ERR_REVOKED => "access was removed",
        ERR_GRANTS_FULL => "too many open files",
        ERR_REPLACE_STATE => "save interrupted",
        ERR_TOO_LARGE => "file too large to save",
        ERR_BUSY => "busy, try again",
        ERR_IS_A_LINK => "is a symbolic link",
        _ => "internal error",
    }
}

pub fn decode(bytes: &[u8]) -> Result<Packet<'_>, DecodeError> {
    let packet = Packet::decode(bytes)?;
    if packet.protocol != PROTOCOL {
        return Err(DecodeError::Protocol);
    }
    if packet.version != VERSION {
        return Err(DecodeError::Version);
    }
    if packet.flags != 0 {
        return Err(DecodeError::Flags);
    }
    Ok(packet)
}

pub fn encode(buf: &mut [u8], op: u32, length: usize) -> Result<usize, DecodeError> {
    header(buf, PROTOCOL, VERSION, op, 0, length)
}
