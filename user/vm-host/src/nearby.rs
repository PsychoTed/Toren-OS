// SPDX-License-Identifier: MIT OR Apache-2.0
//! The networks in reach, as the guest lists them after [`LOOK`]. Everything in it is hostile input: from Linux, and the
//! names from whoever has an access point nearby.

use super::wifi_protocol::{NEARBY_MAX, nearby_end};

/// What asks the guest for the list (tools/driver-vm/init/src/wifi.rs).
pub const LOOK: u8 = 0xff;
/// Comes before the list, among the bytes that say a status.
const LIST: u8 = 0x80;

#[derive(Clone, Copy, PartialEq)]
enum State {
    /// Nobody asked.
    Idle,
    /// To be asked for as soon as there is a card.
    Wanted,
    Asked,
    Arriving,
    Whole,
}

pub struct Nearby {
    list: [u8; NEARBY_MAX],
    length: usize,
    state: State,
}

impl Nearby {
    pub fn new() -> Self {
        Self {
            list: [0; NEARBY_MAX],
            length: 0,
            state: State::Idle,
        }
    }

    /// Asks for a new list, unless one is on its way.
    pub fn look(&mut self) {
        if matches!(self.state, State::Idle | State::Whole) {
            self.state = State::Wanted;
        }
    }

    pub fn is_wanted(&self) -> bool {
        self.state == State::Wanted
    }

    pub fn asked(&mut self) {
        self.state = State::Asked;
    }

    /// As `../../wifi-protocol.rs` has it. Empty until it is whole.
    pub fn list(&self) -> &[u8] {
        match self.state {
            State::Whole => &self.list[..self.length],
            _ => &[],
        }
    }

    /// `false`: the byte is not of the list.
    pub fn takes(&mut self, byte: u8) -> bool {
        match self.state {
            State::Asked if byte == LIST => {
                self.length = 0;
                self.state = State::Arriving;
            }
            State::Arriving => {
                // A list that is right ends before the room does.
                if let Some(place) = self.list.get_mut(self.length) {
                    *place = byte;
                    self.length += 1;
                }
                match nearby_end(&self.list[..self.length]) {
                    Ok(None) => {}
                    Ok(Some(_)) => self.state = State::Whole,
                    Err(()) => {
                        // Not a list: no networks.
                        self.list[0] = 0;
                        self.length = 1;
                        self.state = State::Whole;
                    }
                }
            }
            _ => return false,
        }
        true
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::wifi_protocol::{IN_REACH_MAX, networks};

    fn heard(bytes: &[u8]) -> Nearby {
        let mut nearby = Nearby::new();
        assert!(!nearby.takes(LIST));
        nearby.look();
        assert!(nearby.is_wanted());
        nearby.asked();
        assert!(!nearby.takes(2));
        for byte in bytes {
            assert!(nearby.list().is_empty() && nearby.takes(*byte));
        }
        nearby
    }

    #[test]
    fn a_list_arrives_byte_by_byte() {
        let mut nearby = heard(b"\x80\x02\x04home\x01\x64\x04cafe\x00\x14");
        let found: Vec<_> = networks(nearby.list()).collect();
        assert_eq!(found, [(&b"home"[..], 1, 100), (b"cafe", 0, 20)]);
        assert!(!nearby.takes(LIST));
        nearby.look();
        assert!(nearby.is_wanted() && nearby.list().is_empty());
        assert_eq!(heard(b"\x80\x00").list(), [0]);
    }

    #[test]
    fn the_longest_list_fits_and_a_wrong_one_is_empty() {
        let mut bytes = vec![LIST, IN_REACH_MAX as u8];
        for _ in 0..IN_REACH_MAX {
            bytes.push(32);
            bytes.extend([b'x'; 34]);
        }
        assert_eq!(heard(&bytes).list().len(), NEARBY_MAX);
        for bytes in [&b"\x80\xff"[..], b"\x80\x01\x00", b"\x80\x01\x21"] {
            assert_eq!(heard(bytes).list(), [0], "{bytes:?}");
        }
    }
}
