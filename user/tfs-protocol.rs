// SPDX-License-Identifier: MIT OR Apache-2.0
//! The TFS file service protocol (protocol 3, version 1), shared by `tfs-server` and
//! `tfs-client`. Path-based and stateless: every request names an absolute path, so the
//! server keeps no per-client state. See user/README.md, "TFS file service".

use libtoren::wire::{DecodeError, Packet, header};

pub const PROTOCOL: u16 = 3;
pub const VERSION: u16 = 1;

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

pub const KIND_FILE: u8 = 1;
pub const KIND_DIR: u8 = 2;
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
