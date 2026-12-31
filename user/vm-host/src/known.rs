// SPDX-License-Identifier: MIT OR Apache-2.0
//! The networks that Toren remembers (ADR-0048), as they are in the file: a mark, then each network as
//! `../../wifi-protocol.rs` writes it, the one used last first.

use super::login::wipe;
use super::wifi_protocol::{JOIN_MAX, KNOWN_MARK, LIST_MAX, REMEMBERED_MAX, is_join, name};

pub const FILE_MAX: usize = MARK.len() + REMEMBERED_MAX * JOIN_MAX;
const MARK: &[u8] = KNOWN_MARK;

/// The passwords are here only for as long as something is looked up or changed.
pub struct Known {
    bytes: [u8; FILE_MAX],
    length: usize,
}

impl Drop for Known {
    fn drop(&mut self) {
        wipe(&mut self.bytes);
    }
}

/// Where the network at the start of `bytes` ends.
fn end(bytes: &[u8]) -> Option<usize> {
    let name = name(bytes).len();
    let password = usize::from(*bytes.get(1 + name)?);
    let end = 2 + name + password;
    is_join(bytes.get(..end)?).then_some(end)
}

/// `true` for an open network. Anybody can have an access point of that name, so it is not remembered.
pub fn is_open(network: &[u8]) -> bool {
    network.len() <= 2 + name(network).len()
}

impl Known {
    pub fn new() -> Self {
        let mut bytes = [0; FILE_MAX];
        bytes[..MARK.len()].copy_from_slice(MARK);
        Self {
            bytes,
            length: MARK.len(),
        }
    }

    /// What was read from the file. A file that is not ours, or damaged, has no networks.
    pub fn read(fill: impl FnOnce(&mut [u8]) -> usize) -> Self {
        let mut known = Self {
            bytes: [0; FILE_MAX],
            length: 0,
        };
        known.length = fill(&mut known.bytes).min(FILE_MAX);
        if known.is_whole() { known } else { Self::new() }
    }

    fn is_whole(&self) -> bool {
        let Some(mut rest) = self.bytes().strip_prefix(MARK) else {
            return false;
        };
        let mut count = 0;
        while !rest.is_empty() {
            match end(rest) {
                Some(end) if !name(rest).is_empty() && !is_open(&rest[..end]) => {
                    rest = &rest[end..];
                }
                _ => return false,
            }
            count += 1;
        }
        count <= REMEMBERED_MAX
    }

    pub fn bytes(&self) -> &[u8] {
        &self.bytes[..self.length]
    }

    /// Each network, as the guest is asked to join it.
    pub fn networks(&self) -> impl Iterator<Item = &[u8]> {
        let mut rest = self.bytes().get(MARK.len()..).unwrap_or(&[]);
        core::iter::from_fn(move || {
            let (network, more) = rest.split_at(end(rest)?);
            rest = more;
            Some(network)
        })
    }

    pub fn find(&self, wanted: &[u8]) -> Option<usize> {
        self.networks().position(|network| name(network) == wanted)
    }

    /// `false`: it was not there.
    pub fn forget(&mut self, wanted: &[u8]) -> bool {
        let mut at = MARK.len();
        while let Some(length) = self.bytes().get(at..).and_then(end) {
            if name(&self.bytes[at..]) == wanted {
                self.bytes.copy_within(at + length..self.length, at);
                let old = self.length;
                self.length -= length;
                wipe(&mut self.bytes[self.length..old]);
                return true;
            }
            at += length;
        }
        false
    }

    /// Puts `network` first, in place of one with the same name. `false`: there are too many, or it is not one to
    /// remember.
    pub fn put_first(&mut self, network: &[u8]) -> bool {
        if end(network) != Some(network.len()) || name(network).is_empty() || is_open(network) {
            return false;
        }
        if self.find(name(network)).is_none() && self.networks().count() == REMEMBERED_MAX {
            return false;
        }
        self.forget(name(network));
        let at = MARK.len();
        self.bytes.copy_within(at..self.length, at + network.len());
        self.bytes[at..at + network.len()].copy_from_slice(network);
        self.length += network.len();
        true
    }

    /// Without the passwords. Answers how much of `out` it took.
    pub fn names(&self, out: &mut [u8; LIST_MAX]) -> usize {
        let mut at = 0;
        for network in self.networks() {
            let name = name(network);
            out[at] = name.len() as u8;
            out[at + 1..at + 1 + name.len()].copy_from_slice(name);
            at += 1 + name.len();
        }
        at
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::wifi_protocol::{HIDDEN, NAME_MAX, encode};

    fn network(name: &[u8], password: &[u8]) -> Vec<u8> {
        let mut out = [0; JOIN_MAX];
        let length = encode(name, false, password, &mut out).unwrap();
        out[..length].to_vec()
    }

    fn read(bytes: &[u8]) -> Known {
        Known::read(|out| {
            out[..bytes.len()].copy_from_slice(bytes);
            bytes.len()
        })
    }

    fn names(known: &Known) -> Vec<Vec<u8>> {
        known.networks().map(|n| name(n).to_vec()).collect()
    }

    #[test]
    fn the_last_used_is_first_and_a_new_password_replaces_the_old() {
        let mut known = Known::new();
        assert!(known.put_first(&network(b"home", b"correct horse")));
        assert!(known.put_first(&network(b"work", b"battery staple")));
        assert_eq!(names(&known), [b"work", b"home"]);
        assert!(known.put_first(&network(b"home", b"another horse")));
        assert_eq!(names(&known), [b"home", b"work"]);
        let again = read(known.bytes());
        assert_eq!(again.bytes(), known.bytes());
        assert_eq!(
            again.networks().next(),
            Some(&network(b"home", b"another horse")[..])
        );
        assert_eq!(again.find(b"work"), Some(1));
        assert_eq!(again.find(b"wor"), None);

        let mut out = [0; LIST_MAX];
        let length = again.names(&mut out);
        assert_eq!(&out[..length], b"\x04home\x04work");
    }

    #[test]
    fn a_hidden_network_stays_hidden() {
        let mut hidden = network(b"home", b"correct horse");
        hidden[0] |= HIDDEN;
        let mut known = Known::new();
        assert!(known.put_first(&network(b"home", b"correct horse")));
        assert!(known.put_first(&hidden));
        assert_eq!(names(&known), [b"home"]);
        assert_eq!(read(known.bytes()).networks().next(), Some(&hidden[..]));
        let mut out = [0; LIST_MAX];
        let length = known.names(&mut out);
        assert_eq!(&out[..length], b"\x04home");
        assert!(known.forget(b"home"));
    }

    #[test]
    fn nothing_is_left_of_a_forgotten_network() {
        let mut known = Known::new();
        known.put_first(&network(b"home", b"correct horse"));
        known.put_first(&network(b"work", b"battery staple"));
        assert!(!known.forget(b"other"));
        assert!(known.forget(b"work"));
        assert_eq!(names(&known), [b"home"]);
        assert!(known.forget(b"home"));
        assert_eq!(known.bytes(), MARK);
        assert!(known.bytes[MARK.len()..].iter().all(|byte| *byte == 0));
    }

    #[test]
    fn a_full_list_takes_only_what_it_has() {
        let mut known = Known::new();
        for i in 0..REMEMBERED_MAX as u8 {
            assert!(known.put_first(&network(&[b'a' + i; NAME_MAX], &[b'x'; 63])));
        }
        assert_eq!(known.length, FILE_MAX);
        assert!(!known.put_first(&network(b"one more", b"correct horse")));
        assert!(known.put_first(&network(&[b'a'; NAME_MAX], &[b'y'; 63])));
        assert_eq!(names(&known).len(), REMEMBERED_MAX);
        assert_eq!(read(known.bytes()).bytes(), known.bytes());
        assert_eq!(known.names(&mut [0; LIST_MAX]), LIST_MAX);
    }

    #[test]
    fn open_networks_and_damaged_files_are_refused() {
        let mut known = Known::new();
        assert!(!known.put_first(&network(b"cafe", b"")));
        assert!(!known.put_first(&network(b"", b"")));
        assert!(!known.put_first(b"\x04home"));
        for bytes in [
            &b""[..],
            b"wifi2\n",
            b"wifi1\n\x04home",
            b"wifi1\n\x04cafe\x00",
            b"wifi1\n\x04home\x0dcorrect hors",
            b"wifi1\n\xff",
        ] {
            assert_eq!(read(bytes).bytes(), MARK, "{bytes:?}");
        }
    }
}
