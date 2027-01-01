// SPDX-License-Identifier: MIT OR Apache-2.0
//! UDP sockets of the programs, against the network of `crate::tests`.

use crate::protocol::*;
use crate::stack::{Socket, Stack};
use crate::tcp::{PER_OWNER, SOCKETS};
use crate::tests::{GIVEN, MS, Net, OUTSIDE, chance, online, run};
use smoltcp::wire::Ipv4Address;

const APP: u64 = rights::CONNECT | 0x100;
const HOME: u64 = rights::LOCAL | 0x200;
const PORT: u16 = 4433;
const SILENT: [u8; 4] = [10, 0, 2, 99];
const MOST: usize = 1500 - 28;

struct World {
    stack: Stack,
    net: Net,
    now: u64,
}

impl World {
    fn new() -> Self {
        let (stack, net, now) = online();
        Self { stack, net, now }
    }

    fn run(&mut self, ms: u64) {
        let until = self.now + ms * MS;
        while self.now < until {
            let done = run(&mut self.stack, &mut self.net, &mut self.now, until);
            assert_eq!(done, None);
        }
    }

    fn send(&mut self, id: Socket, to: [u8; 4], port: u16, data: &[u8]) -> Result<usize, u32> {
        let whole = [&encode_remote(to, port)[..], data].concat();
        let sent = self.stack.send(id, &whole, [0; 4], self.now)?;
        assert_eq!(sent, whole.len());
        Ok(data.len())
    }

    fn receive(&mut self, id: Socket) -> Result<([u8; 4], u16, Vec<u8>), u32> {
        let mut out = vec![0; DATA_MAX];
        let count = self.stack.receive(id, &mut out, false)?;
        let (from, data) = out[..count].split_at(REMOTE_BYTES);
        let (address, port) = decode_remote(from).unwrap();
        Ok((address, port, data.to_vec()))
    }

    /// A socket that has said something to `OUTSIDE`, and its port.
    fn known(&mut self) -> (Socket, u16) {
        let id = self.stack.open(UDP, APP, [7, 1]).unwrap();
        self.send(id, OUTSIDE.octets(), PORT, b"hello").unwrap();
        self.run(100);
        let (to, port, own, data) = self.net.datagrams.pop().unwrap();
        assert_eq!((to, port, &data[..]), (OUTSIDE, PORT, &b"hello"[..]));
        assert!(own >= 0xc000);
        (id, own)
    }

    fn from(&mut self, from: Ipv4Address, ports: (u16, u16), data: &[u8]) {
        self.net.udp_from(from, GIVEN, ports, data);
    }

    fn news(&mut self) -> Vec<Socket> {
        std::iter::from_fn(|| self.stack.changed()).collect()
    }
}

#[test]
fn a_datagram_and_its_answers() {
    let mut w = World::new();
    let (id, own) = w.known();
    assert_eq!(w.receive(id), Err(ERR_WAIT));
    let state = w.stack.state(id).unwrap();
    assert_eq!((state.state, state.can), (CONNECTED, CAN_WRITE));
    assert_eq!((state.waiting, state.room), (0, MOST as u32));
    assert!(w.news().is_empty());
    w.from(OUTSIDE, (PORT, own), b"one");
    w.from(OUTSIDE, (PORT, own), b"");
    w.from(OUTSIDE, (PORT, own), &[3; MOST]);
    w.run(10);
    assert_eq!(w.news(), [id]);
    let before = state;
    let state = w.stack.state(id).unwrap();
    assert_eq!((state.can, state.waiting), (CAN_READ | CAN_WRITE, 3));
    assert_eq!((state.came, state.went), (before.came + 3, before.went));
    let addresses = [encode_remote(GIVEN.octets(), own), encode_remote([0; 4], 0)];
    assert_eq!(w.stack.addresses(id), addresses);
    // Whom it is connected to matters only to those who share it.
    assert_eq!(w.stack.connect(id, [192, 0, 2, 9], 7, [0; 10], 0), Ok(()));
    let connected = [addresses[0], encode_remote([192, 0, 2, 9], 7)];
    assert_eq!(w.stack.addresses(id), connected);
    let from = OUTSIDE.octets();
    let mut out = [0; REMOTE_BYTES + 5];
    assert_eq!(w.stack.receive(id, &mut out, true), Ok(REMOTE_BYTES + 3));
    assert_eq!(&out[REMOTE_BYTES..][..3], b"one");
    assert_eq!(w.receive(id), Ok((from, PORT, b"one".to_vec())));
    assert_eq!(w.receive(id), Ok((from, PORT, vec![])));
    // Without room for all of it the rest is lost, not kept for the next call.
    let mut out = [0; REMOTE_BYTES + 5];
    assert_eq!(w.stack.receive(id, &mut out, false), Ok(REMOTE_BYTES + 5));
    assert_eq!(w.receive(id), Err(ERR_WAIT));
    assert_eq!(
        w.stack.receive(id, &mut out[..5], false),
        Err(ERR_MALFORMED)
    );
}

#[test]
fn strangers_are_not_heard() {
    let mut w = World::new();
    let (id, own) = w.known();
    w.from(OUTSIDE, (PORT + 1, own), b"another port");
    w.from(
        Ipv4Address::new(192, 0, 2, 8),
        (PORT, own),
        b"another machine",
    );
    w.run(10);
    assert!(w.news().is_empty());
    assert_eq!(w.receive(id), Err(ERR_WAIT));
    // Only the latest sixteen are remembered; one that is spoken to again stays.
    for port in 1..=15 {
        w.send(id, OUTSIDE.octets(), port, b"x").unwrap();
        w.run(1);
    }
    w.send(id, OUTSIDE.octets(), PORT, b"x").unwrap();
    w.run(1);
    w.send(id, OUTSIDE.octets(), 16, b"x").unwrap();
    w.run(1);
    w.from(OUTSIDE, (1, own), b"forgotten");
    w.from(OUTSIDE, (PORT, own), b"remembered");
    w.run(10);
    assert_eq!(w.receive(id).unwrap().2, b"remembered");
    assert_eq!(w.receive(id), Err(ERR_WAIT));
}

#[test]
fn the_rights_decide_at_every_datagram() {
    let mut w = World::new();
    let router = [10, 0, 2, 2];
    let app = w.stack.open(UDP, APP, [0; 2]).unwrap();
    let home = w.stack.open(UDP, HOME, [0; 2]).unwrap();
    assert_eq!(w.send(app, OUTSIDE.octets(), PORT, b"x"), Ok(1));
    for address in [router, [192, 168, 0, 1], [169, 254, 1, 1]] {
        assert_eq!(w.send(app, address, PORT, b"x"), Err(ERR_RIGHT));
    }
    assert_eq!(w.send(home, router, PORT, b"x"), Ok(1));
    assert_eq!(w.send(home, OUTSIDE.octets(), PORT, b"x"), Err(ERR_RIGHT));
    let all = w.stack.open(UDP, 0, [0; 2]).unwrap();
    for bad in [
        [0; 4],
        [255; 4],
        [224, 0, 0, 251],
        [10, 0, 2, 255],
        [127, 0, 0, 1],
        GIVEN.octets(),
    ] {
        assert_eq!(w.send(all, bad, PORT, b"x"), Err(ERR_ADDRESS), "{bad:?}");
    }
    assert_eq!(w.send(all, router, 0, b"x"), Err(ERR_ADDRESS));
    assert_eq!(w.send(all, router, PORT, b""), Err(ERR_MALFORMED));
    assert_eq!(
        w.stack.send(all, b"short", [0; 4], w.now),
        Err(ERR_MALFORMED)
    );
    assert_eq!(w.stack.finish(all), Err(ERR_MALFORMED));
    assert_eq!(w.stack.open(3, 0, [0; 2]), Err(ERR_MALFORMED));
}

#[test]
fn a_right_that_is_taken_away_counts_for_open_sockets() {
    let mut w = World::new();
    let (id, own) = w.known();
    w.stack.rights.set(APP, rights::ALL).unwrap();
    let router = Ipv4Address::new(10, 0, 2, 2);
    w.send(id, router.octets(), PORT, b"x").unwrap();
    w.from(OUTSIDE, (PORT, own), b"waits");
    w.run(100);
    w.news();
    w.net.datagrams.clear();
    w.stack.rights.set(APP, rights::LOCAL).unwrap();
    w.stack.cut(APP, w.now, &mut chance(w.now));
    assert_eq!(w.news(), [id]);
    assert_eq!(w.receive(id), Err(ERR_WAIT));
    w.from(OUTSIDE, (PORT, own), b"late");
    w.from(router, (PORT, own), b"near");
    w.run(100);
    assert_eq!(w.receive(id).unwrap().2, b"near");
    assert_eq!(w.receive(id), Err(ERR_WAIT));
    assert_eq!(w.send(id, OUTSIDE.octets(), PORT, b"x"), Err(ERR_RIGHT));
    assert_eq!(w.send(id, router.octets(), PORT, b"y"), Ok(1));
    w.run(100);
    let (to, _, from, data) = w.net.datagrams.pop().unwrap();
    assert_eq!((to, from, &data[..]), (router, own, &b"y"[..]));
    // The same port as before, with the internet back.
    w.stack.rights.set(APP, rights::CONNECT).unwrap();
    w.stack.cut(APP, w.now, &mut chance(w.now));
    assert_eq!(w.send(id, OUTSIDE.octets(), PORT, b"z"), Ok(1));
}

#[test]
fn a_datagram_to_the_home_network_has_the_user_asked() {
    let mut w = World::new();
    let (id, _) = w.known();
    let router = [10, 0, 2, 2];
    let asks = rights::CONNECT | rights::ASK;
    w.stack.rights.set(APP, asks).unwrap();
    // Nobody can be asked about these.
    for address in [[255; 4], [224, 0, 0, 251], [10, 0, 2, 255]] {
        assert_eq!(w.send(id, address, PORT, b"x"), Err(ERR_ADDRESS));
    }
    assert!(!w.stack.rights.has_tried(APP));
    assert_eq!(w.send(id, router, PORT, b"x"), Err(ERR_RIGHT));
    assert!(w.stack.rights.has_tried(APP));
}

#[test]
fn the_longest_datagram_goes_and_a_longer_one_does_not() {
    let mut w = World::new();
    let (id, _) = w.known();
    let to = OUTSIDE.octets();
    assert_eq!(w.send(id, to, PORT, &[1; MOST + 1]), Err(ERR_TOO_LONG));
    assert_eq!(w.send(id, to, PORT, &[1; MOST]), Ok(MOST));
    w.run(10);
    assert_eq!(w.net.datagrams.pop().unwrap().3, [1; MOST]);
}

/// A machine nearby that is not there must not block the socket for ever.
#[test]
fn what_nobody_takes_is_dropped() {
    let mut w = World::new();
    let id = w.stack.open(UDP, 0, [0; 2]).unwrap();
    let mut taken = 0;
    while w.send(id, SILENT, PORT, &[1; 700]).is_ok() {
        taken += 1;
    }
    assert!((5..32).contains(&taken));
    assert_eq!(w.stack.state(id).unwrap().can, 0);
    w.run(2_900);
    assert!(w.news().is_empty());
    assert_eq!(w.send(id, OUTSIDE.octets(), PORT, b"x"), Err(ERR_WAIT));
    w.run(300);
    assert_eq!(w.news(), [id]);
    w.send(id, OUTSIDE.octets(), PORT, b"heard").unwrap();
    w.run(10);
    let (_, _, own, data) = w.net.datagrams.pop().unwrap();
    assert_eq!(data, b"heard");
    assert!(w.net.datagrams.is_empty());
    // The same socket for the others.
    w.from(OUTSIDE, (PORT, own), b"yes");
    w.run(10);
    assert_eq!(w.receive(id).unwrap().2, b"yes");
}

#[test]
fn a_program_that_does_not_read_fills_only_its_own_socket() {
    let mut w = World::new();
    let (id, own) = w.known();
    // First it gets more room, and keeps what came before.
    for n in 0..700u32 {
        let data = [&n.to_le_bytes()[..], &[9; 996]].concat();
        w.from(OUTSIDE, (PORT, own), &data);
        w.run(1);
    }
    let mut count = 0u32;
    while let Ok((_, _, data)) = w.receive(id) {
        assert_eq!((&data[..4], data.len()), (&count.to_le_bytes()[..], 1000));
        count += 1;
    }
    assert!((500..=524).contains(&count), "{count}");
    w.from(OUTSIDE, (PORT, own), b"again");
    w.run(1);
    assert_eq!(w.receive(id).unwrap().2, b"again");
}

#[test]
fn only_some_sockets_get_more_room() {
    let mut w = World::new();
    let fill = |w: &mut World| {
        let (id, own) = w.known();
        for _ in 0..200 {
            w.from(OUTSIDE, (PORT, own), &[9; 1000]);
            w.run(1);
        }
        let count = std::iter::from_fn(|| w.receive(id).ok()).count();
        (id, count)
    };
    let all = [(); 5].map(|()| fill(&mut w));
    for (_, count) in &all[..4] {
        assert_eq!(*count, 200);
    }
    assert!((50..=65).contains(&all[4].1), "{}", all[4].1);
    // One that goes makes room for another.
    w.stack.release(all[0].0, w.now);
    w.run(100);
    assert_eq!(fill(&mut w).1, 200);
}

#[test]
fn sockets_are_counted_together_and_given_back() {
    let mut w = World::new();
    let mut all = vec![];
    // The first program takes as many as one may have, and the second the rest.
    for (owner, count) in [(APP, PER_OWNER), (HOME, SOCKETS - PER_OWNER)] {
        for n in 0..count {
            let kind = if n % 2 == 0 { TCP } else { UDP };
            all.push(w.stack.open(kind, owner, [0; 2]).unwrap());
        }
        assert_eq!(w.stack.open(UDP, owner, [0; 2]), Err(ERR_BUSY));
    }
    assert_eq!(all.len(), SOCKETS);
    assert_eq!(w.stack.open(TCP, 0, [0; 2]), Err(ERR_BUSY));
    // The last word still goes out, also to somebody who has to be found first.
    let last = all[1];
    w.send(last, OUTSIDE.octets(), PORT, b"bye").unwrap();
    for id in all {
        w.stack.release(id, w.now);
    }
    w.run(100);
    assert_eq!(w.net.datagrams.pop().unwrap().3, b"bye");
    // One that nobody takes keeps its socket for three seconds.
    let id = w.stack.open(UDP, HOME, [0; 2]).unwrap();
    w.send(id, SILENT, PORT, b"bye").unwrap();
    w.stack.release(id, w.now);
    w.run(3_200);
    for n in 0..SOCKETS {
        let owner = [APP, HOME][n / PER_OWNER];
        w.stack.open(UDP, owner, [0; 2]).unwrap();
    }
}

#[test]
fn a_lost_network_ends_the_sockets() {
    let mut w = World::new();
    let (id, own) = w.known();
    w.from(OUTSIDE, (PORT, own), b"before");
    w.run(10);
    w.news();
    w.stack.set_carrier(false);
    assert_eq!(w.news(), [id]);
    let state = w.stack.state(id).unwrap();
    assert_eq!((state.state, state.reason), (ENDED, ERR_OFFLINE));
    assert_eq!(w.receive(id).unwrap().2, b"before");
    assert_eq!(w.receive(id), Err(ERR_OFFLINE));
    assert_eq!(w.send(id, OUTSIDE.octets(), PORT, b"x"), Err(ERR_OFFLINE));
    assert_eq!(w.stack.open(UDP, APP, [0; 2]), Err(ERR_OFFLINE));
}
