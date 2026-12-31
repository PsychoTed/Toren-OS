// SPDX-License-Identifier: MIT OR Apache-2.0
//! The Wi-Fi protocol (protocol 11, version 1): the shell or the desktop's panel names a network, and `vm-host` hands name and password to
//! Linux in the driver VM, which logs in (docs/DRIVER_VM.md, "Wi-Fi"). They go straight to `vm-host`: `net-service`
//! never sees them. Neither side prints a password. `vm-host` keeps one on the disk if the user wants that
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
/// Empty: look for the networks in reach. Reply: empty. [`NEARBY`] has them some seconds later.
pub const LOOK: u32 = 7;
/// Empty. Reply: empty until they are found, then how many (a byte) and for each the length of its name (a byte), the
/// name, the kind of login below (a byte) and the strength, 0 to 100 (a byte). The strongest is first. Whoever has an access
/// point nearby chose the names, and the list comes through Linux: nothing in it is certain.
pub const NEARBY: u32 = 8;

/// How the file with the remembered networks begins (ADR-0048). Each of them follows as [`encode`] writes it.
pub const KNOWN_MARK: &[u8] = b"wifi1\n";

/// Empty. Reply: a status as for [`STATUS`], with [`CABLE`] and [`EXPOSED`] added if they are so, then the name of the network that it is about: the one that was asked for
/// last, unless it was left or its password was wrong.
pub const STATE: u32 = 9;
/// The name of a network that the user is about to join with a password. Reply: one byte, whether it could be remembered:
/// [`POSSIBLE`], [`POSSIBLE_PLAIN`], or why not. Nothing is changed, and no network has to be joined.
pub const CAN_REMEMBER: u32 = 10;

/// Added to the status in a reply to [`STATE`]: Linux passes on the frames of a wired card with a cable, whether or not a
/// Wi-Fi network is joined.
pub const CABLE: u8 = 0x80;
/// Added there too: nothing shields a network card of the driver VM fully (ADR-0067, the amendment).
pub const EXPOSED: u8 = 0x40;

pub const NO_LOGIN: u8 = 0;
pub const PASSWORD_LOGIN: u8 = 1;
/// One that Toren cannot do: an old, broken one, or one with user names. So is every higher number.
pub const OTHER_LOGIN: u8 = 2;
pub const IN_REACH_MAX: usize = 32;
/// The longest list, and the longest reply of all.
pub const NEARBY_MAX: usize = 1 + IN_REACH_MAX * (3 + NAME_MAX);

/// It is remembered, or was.
pub const KEPT: u8 = 0;
/// It is not remembered, and can be.
pub const POSSIBLE: u8 = 1;
/// Toren runs without a disk, so nothing is kept.
pub const NO_DISK: u8 = 2;
/// The network has no password, so anybody can have one of that name.
pub const OPEN: u8 = 3;
/// There are [`REMEMBERED_MAX`] already.
pub const FULL: u8 = 4;
/// No network of that name is remembered, or none is joined.
pub const UNKNOWN: u8 = 5;
/// The disk is locked or failed.
pub const NOT_SAVED: u8 = 6;
/// As [`POSSIBLE`], but the disk is not encrypted: whoever takes it can read the password. The user is told before
/// they choose.
pub const POSSIBLE_PLAIN: u8 = 7;
pub const REMEMBERED_MAX: usize = 16;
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
/// As [`IDLE`], but Linux has ended and was started again: a network that was joined is no longer.
pub const LOST: u8 = 8;

/// The standard's limits. A password has at least 8 characters, all printable ASCII; none means an open network.
pub const NAME_MAX: usize = 32;
pub const PASSWORD_MIN: usize = 8;
pub const PASSWORD_MAX: usize = 63;
pub const JOIN_MAX: usize = 2 + NAME_MAX + PASSWORD_MAX;
/// Added to the length of the name: the network hides it. Linux then calls out the name to find the network, which
/// everybody nearby can hear, and does so for no other network.
pub const HIDDEN: u8 = 0x80;

/// Name and password, each after a byte with its length. Answers the length of the whole, `None` if a network cannot
/// have them.
pub fn encode(
    name: &[u8],
    hidden: bool,
    password: &[u8],
    out: &mut [u8; JOIN_MAX],
) -> Option<usize> {
    if !valid(name, password) {
        return None;
    }
    let (first, second) = (1 + name.len(), 2 + name.len() + password.len());
    out[0] = name.len() as u8 | if hidden { HIDDEN } else { 0 };
    out[1..first].copy_from_slice(name);
    out[first] = password.len() as u8;
    out[first + 1..second].copy_from_slice(password);
    Some(second)
}

/// `true` for exactly what [`encode`] writes.
pub fn is_join(bytes: &[u8]) -> bool {
    let name = name(bytes);
    let Some((&length, password)) = bytes.get(1 + name.len()..).and_then(<[u8]>::split_first)
    else {
        return false;
    };
    // Leaving has nothing to hide.
    usize::from(length) == password.len() && bytes[0] != HIDDEN && valid(name, password)
}

/// Of a network as [`encode`] writes it. Empty if there is less than its length says.
pub fn name(network: &[u8]) -> &[u8] {
    let (&length, rest) = network.split_first().unwrap_or((&0, &[]));
    rest.get(..usize::from(length & !HIDDEN)).unwrap_or(&[])
}

/// Where the list that `list` starts with ends, `None` if more is to come. An error: it is not a list.
pub fn nearby_end(list: &[u8]) -> Result<Option<usize>, ()> {
    let Some(&count) = list.first() else {
        return Ok(None);
    };
    if usize::from(count) > IN_REACH_MAX {
        return Err(());
    }
    let mut end = 1;
    for _ in 0..count {
        match list.get(end) {
            None => return Ok(None),
            Some(&length) if (1..=NAME_MAX).contains(&usize::from(length)) => {
                end += 3 + usize::from(length)
            }
            Some(_) => return Err(()),
        }
    }
    Ok((end <= list.len()).then_some(end))
}

/// The name, kind of login and strength of each network in a reply to [`NEARBY`].
pub fn networks(list: &[u8]) -> impl Iterator<Item = (&[u8], u8, u8)> {
    let mut rest = match nearby_end(list) {
        Ok(Some(end)) => &list[1..end],
        _ => &[],
    };
    core::iter::from_fn(move || {
        let (&length, more) = rest.split_first()?;
        let (name, more) = more.split_at_checked(length.into())?;
        let (&[login, strength], more) = more.split_first_chunk()?;
        rest = more;
        Some((name, login, strength))
    })
}

fn valid(name: &[u8], password: &[u8]) -> bool {
    name.len() <= NAME_MAX
        && (password.is_empty() || (PASSWORD_MIN..=PASSWORD_MAX).contains(&password.len()))
        && password.iter().all(|byte| (b' '..=b'~').contains(byte))
}
