// SPDX-License-Identifier: MIT OR Apache-2.0
//! The Wi-Fi network that Toren wants the guest to join, on its way to the guest's port `wifi`
//! (tools/driver-vm/init/src/wifi.rs), and what the guest says about it.

use super::memory::Memory;
use super::port::Port;
use super::wifi_protocol::{IDLE, JOIN_MAX, JOINED, NO_CARD, WAITING, WRONG_PASSWORD, is_join};

/// Writes zeros that the compiler may not leave out.
pub fn wipe(bytes: &mut [u8]) {
    bytes.fill(0);
    core::hint::black_box(bytes);
}

pub struct Login {
    request: [u8; JOIN_MAX],
    /// Of `request`, 0 without one.
    length: usize,
    /// The guest has the request. It stays here until the network proves wrong or another one is asked for, because
    /// the user may want it remembered.
    sent: bool,
    status: u8,
    /// Somebody wants a network, so `IDLE` was said before the guest had read its name.
    named: bool,
    /// There is a guest to ask.
    running: bool,
}

impl Login {
    pub fn new() -> Self {
        Self {
            request: [0; JOIN_MAX],
            length: 0,
            sent: false,
            named: false,
            status: NO_CARD,
            running: false,
        }
    }

    /// Until then no card is known. From now on the guest says it.
    pub fn guest_starts(&mut self) {
        self.running = true;
        self.status = WAITING;
    }

    /// The guest has not got the network yet that somebody wants to join. There is nothing to leave without one.
    pub fn waits(&self) -> bool {
        self.named && self.length != 0 && !self.sent
    }

    pub fn status(&self) -> u8 {
        self.status
    }

    /// `false`: nothing a guest should be asked.
    pub fn ask(&mut self, request: &[u8]) -> bool {
        if !is_join(request) {
            return false;
        }
        wipe(&mut self.request);
        self.request[..request.len()].copy_from_slice(request);
        self.length = request.len();
        self.sent = false;
        self.named = request[0] != 0;
        if self.running {
            self.status = WAITING;
        }
        true
    }

    /// The network that the guest has joined, with its password.
    pub fn joined(&self) -> Option<&[u8]> {
        (self.status == JOINED && self.named && self.sent && self.length != 0)
            .then(|| &self.request[..self.length])
    }

    fn drop_request(&mut self) {
        wipe(&mut self.request);
        self.length = 0;
    }

    /// Moves what waits on either side. Answers the status if the guest said one.
    pub fn exchange(&mut self, port: &mut Port, ram: &mut impl Memory) -> Option<u8> {
        port.connect(true);
        port.control(ram);
        let mut news = [0; 16];
        let named = self.named;
        let mut said = None;
        loop {
            match port.receive(ram, &mut news) {
                0 => break,
                // About the network before, if another one waits.
                _ if self.length != 0 && !self.sent => {}
                length => {
                    if let Some(&status) = news[..length]
                        .iter()
                        .rfind(|status| **status <= NO_CARD && !(named && **status == IDLE))
                    {
                        self.status = status;
                        said = Some(status);
                    }
                }
            }
        }
        // A whole request or nothing: it is far smaller than the guest's buffers.
        if self.length != 0 && !self.sent && port.send(ram, &self.request[..self.length]) != 0 {
            self.sent = true;
        }
        if self.sent && (!self.named || self.status == WRONG_PASSWORD) {
            self.drop_request();
        }
        said
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::port::tests::Guest;
    use crate::wifi_protocol::encode;

    #[test]
    fn a_request_reaches_the_guest_once_and_its_answer_comes_back() {
        let mut guest = Guest::new("wifi");
        let mut login = Login::new();
        assert_eq!(login.status(), NO_CARD);
        let mut request = [0; JOIN_MAX];
        let length = encode(b"", b"", &mut request).unwrap();
        assert!(login.ask(&request[..length]) && !login.waits());
        let length = encode(b"home", b"correct horse", &mut request).unwrap();
        assert!(login.ask(&request[..length]));
        assert!(login.waits());
        assert_eq!(login.status(), NO_CARD);
        login.guest_starts();
        // Linux has not started yet.
        login.exchange(&mut guest.port, &mut guest.ram);
        assert_eq!(login.status(), WAITING);

        guest.open();
        let at = guest.room();
        // Something about the network before.
        guest.write(&[JOINED]);
        login.exchange(&mut guest.port, &mut guest.ram);
        assert_eq!(login.status(), WAITING);
        assert_eq!(guest.heard(at, length), b"\x04home\x0dcorrect horse");
        assert_eq!(login.joined(), None);
        guest.write(&[JOINED]);
        assert_eq!(
            login.exchange(&mut guest.port, &mut guest.ram),
            Some(JOINED)
        );
        assert_eq!(login.joined(), Some(&request[..length]));

        let at = guest.room();
        // Said while the request was on its way.
        guest.write(&[IDLE]);
        assert_eq!(login.exchange(&mut guest.port, &mut guest.ram), None);
        assert_eq!(login.status(), JOINED);
        guest.write(&[1, WRONG_PASSWORD, 200]);
        login.exchange(&mut guest.port, &mut guest.ram);
        assert_eq!(login.status(), WRONG_PASSWORD);
        assert_eq!(login.joined(), None);
        assert_eq!(login.request, [0; JOIN_MAX]);
        assert_eq!(guest.heard(at, 4), [0; 4]);
    }

    #[test]
    fn only_what_a_network_can_have_is_asked_for() {
        let mut out = [0; JOIN_MAX];
        assert_eq!(encode(&[b'x'; 32], &[b'y'; 63], &mut out), Some(JOIN_MAX));
        assert!(is_join(&out));
        assert_eq!(encode(b"", b"", &mut out), Some(2));
        assert!(is_join(&out[..2]));
        for (name, password) in [
            (&[b'x'; 33][..], &b""[..]),
            (b"home", b"short"),
            (b"home", &[b'y'; 64]),
            (b"home", b"line\nbreak"),
        ] {
            assert_eq!(encode(name, password, &mut out), None);
        }
        for bytes in [
            &b""[..],
            b"\x04home",
            b"\x05home",
            b"\x04home\x01",
            b"\x04home\x00\x00",
            b"\xff",
        ] {
            assert!(!is_join(bytes), "{bytes:?}");
            assert!(!Login::new().ask(bytes));
        }
    }
}
