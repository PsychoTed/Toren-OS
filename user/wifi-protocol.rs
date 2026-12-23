// SPDX-License-Identifier: MIT OR Apache-2.0
//! The Wi-Fi protocol (protocol 11, version 1): the shell names a network, and `vm-host` hands name and password to
//! Linux in the driver VM, which logs in (docs/DRIVER_VM.md, "Wi-Fi"). They go straight to `vm-host`: `net-service`
//! never sees them. Neither side prints a password. `vm-host` keeps one on an encrypted disk if the user wants that
//! (ADR-0048), and no operation gives one back.

pub const PROTOCOL: u16 = 11;
pub const VERSION: u16 = 1;

/// A network as [`encode`] writes it. Replaces the one before; without a name it leaves. Reply: empty. What
/// became of it is asked with `STATUS`.
pub const JOIN: u32 = 1;
/// Empty. Reply: one byte, a status below.
pub const STATUS: u32 = 2;
/// The name of a remembered network: join it. Reply: one byte, [`KEPT`] or why not.
pub const JOIN_KNOWN: u32 = 3;
/// One byte. 1: remember the network that is joined now. 0: only say if that is possible. Reply: one byte below.
pub const REMEMBER: u32 = 4;
/// Empty. Reply: the names of the remembered networks, each after a byte with its length, the last used first.
pub const LIST: u32 = 5;
/// The name of a remembered network. Reply: one byte, [`KEPT`] if it is gone now, or why not.
pub const FORGET: u32 = 6;

/// It is remembered, or was.
pub const KEPT: u8 = 0;
/// It is not remembered, and can be.
pub const POSSIBLE: u8 = 1;
/// Passwords are kept only on an encrypted disk.
pub const NOT_ENCRYPTED: u8 = 2;
/// The network has no password, so anybody can have one of that name.
pub const OPEN: u8 = 3;
/// There are [`REMEMBERED_MAX`] already.
pub const FULL: u8 = 4;
/// No network of that name is remembered, or none is joined.
pub const UNKNOWN: u8 = 5;
/// The disk is locked or failed.
pub const NOT_SAVED: u8 = 6;
pub const REMEMBERED_MAX: usize = 16;
/// The longest reply.
pub const LIST_MAX: usize = REMEMBERED_MAX * (1 + NAME_MAX);

pub const OK: u32 = 0;
/// Reply only, empty: the request makes no sense.
pub const FAILURE: u32 = 0xffff_ffff;

/// 0 to 6 are what the guest says (tools/driver-vm/init/src/wifi.rs). 0: the card is ready, and no network is asked for.
pub const IDLE: u8 = 0;
pub const JOINING: u8 = 1;
pub const JOINED: u8 = 2;
pub const WRONG_PASSWORD: u8 = 3;
pub const NOT_FOUND: u8 = 4;
pub const BAD_REQUEST: u8 = 5;
/// Linux has found no Wi-Fi card that it can use, or not yet.
pub const NO_CARD: u8 = 6;
/// The guest has not said anything yet: it is starting, or has just got the name of a network.
pub const WAITING: u8 = 7;

/// The standard's limits. A password has at least 8 characters, all printable ASCII; none means an open network.
pub const NAME_MAX: usize = 32;
pub const PASSWORD_MIN: usize = 8;
pub const PASSWORD_MAX: usize = 63;
pub const JOIN_MAX: usize = 2 + NAME_MAX + PASSWORD_MAX;

/// Name and password, each after a byte with its length. Answers the length of the whole, `None` if a network cannot
/// have them.
pub fn encode(name: &[u8], password: &[u8], out: &mut [u8; JOIN_MAX]) -> Option<usize> {
    if !valid(name, password) {
        return None;
    }
    let (first, second) = (1 + name.len(), 2 + name.len() + password.len());
    out[0] = name.len() as u8;
    out[1..first].copy_from_slice(name);
    out[first] = password.len() as u8;
    out[first + 1..second].copy_from_slice(password);
    Some(second)
}

/// `true` for exactly what [`encode`] writes.
pub fn is_join(bytes: &[u8]) -> bool {
    let field = |bytes: &[u8]| {
        let (&length, rest) = bytes.split_first()?;
        (usize::from(length) <= rest.len()).then_some(1 + usize::from(length))
    };
    let Some(first) = field(bytes) else {
        return false;
    };
    let (name, password) = bytes.split_at(first);
    field(password) == Some(password.len()) && valid(&name[1..], &password[1..])
}

fn valid(name: &[u8], password: &[u8]) -> bool {
    name.len() <= NAME_MAX
        && (password.is_empty() || (PASSWORD_MIN..=PASSWORD_MAX).contains(&password.len()))
        && password.iter().all(|byte| (b' '..=b'~').contains(byte))
}
