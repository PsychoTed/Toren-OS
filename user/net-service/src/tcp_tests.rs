// SPDX-License-Identifier: MIT OR Apache-2.0
//! TCP against another machine on the internet, which is a smoltcp of its own.

use crate::protocol::*;
use crate::stack::{Socket, Stack};
use crate::tcp::{PER_OWNER, SOCKETS};
use crate::tests::{GIVEN, MAC, MS, Net, OUTSIDE, ROUTER_MAC, chance, online};
use smoltcp::iface::{Config, Interface, SocketHandle, SocketSet};
use smoltcp::phy::{Device, DeviceCapabilities, Medium, RxToken, TxToken};
use smoltcp::socket::tcp;
use smoltcp::time::Instant;
use smoltcp::wire::*;
use std::collections::VecDeque;
use std::result::Result;

const SECOND: u64 = 1_000 * MS;
const PORT: u16 = 80;
/// An app with the internet alone.
const APP: u64 = rights::CONNECT | 0x100;

#[derive(Default)]
struct Wire {
    to: VecDeque<Vec<u8>>,
    from: Vec<Vec<u8>>,
}
struct Taken(Vec<u8>);
struct Sent<'a>(&'a mut Vec<Vec<u8>>);

impl RxToken for Taken {
    fn consume<R, F: FnOnce(&[u8]) -> R>(self, f: F) -> R {
        f(&self.0)
    }
}
impl TxToken for Sent<'_> {
    fn consume<R, F: FnOnce(&mut [u8]) -> R>(self, len: usize, f: F) -> R {
        let mut frame = vec![0; len];
        let result = f(&mut frame);
        self.0.push(frame);
        result
    }
}
impl Device for Wire {
    type RxToken<'a> = Taken;
    type TxToken<'a> = Sent<'a>;
    fn receive(&mut self, _: Instant) -> Option<(Taken, Sent<'_>)> {
        Some((Taken(self.to.pop_front()?), Sent(&mut self.from)))
    }
    fn transmit(&mut self, _: Instant) -> Option<Sent<'_>> {
        Some(Sent(&mut self.from))
    }
    fn capabilities(&self) -> DeviceCapabilities {
        let mut caps = DeviceCapabilities::default();
        caps.medium = Medium::Ethernet;
        caps.max_transmission_unit = 1514;
        caps
    }
}

/// Both machines, and the way between them.
struct World {
    stack: Stack,
    net: Net,
    now: u64,
    wire: Wire,
    far: Interface,
    sockets: SocketSet<'static>,
    /// Off: nothing gets through.
    connected: bool,
    /// Every so many frames one is lost, in both directions; 0: none.
    lose: usize,
    frames: usize,
}

impl World {
    fn send(&mut self, id: Socket, data: &[u8]) -> Result<usize, u32> {
        self.stack.send(id, data, [0; 4], self.now)
    }

    fn new() -> Self {
        let (stack, net, now) = online();
        let mut wire = Wire::default();
        let config = Config::new(HardwareAddress::Ethernet(ROUTER_MAC));
        let mut far = Interface::new(config, &mut wire, Instant::from_micros((now / 1000) as i64));
        // Everybody is a neighbour, and answers through `step`.
        far.update_ip_addrs(|list| list.push(IpCidr::new(OUTSIDE.into(), 0)).unwrap());
        Self {
            stack,
            net,
            now,
            wire,
            far,
            sockets: SocketSet::new(vec![]),
            connected: true,
            lose: 0,
            frames: 0,
        }
    }

    fn listen(&mut self) -> SocketHandle {
        let buffer = || tcp::SocketBuffer::new(vec![0; 64 * 1024]);
        let mut socket = tcp::Socket::new(buffer(), buffer());
        socket.listen(PORT).unwrap();
        self.sockets.add(socket)
    }

    fn far(&mut self, socket: SocketHandle) -> &mut tcp::Socket<'static> {
        self.sockets.get_mut(socket)
    }

    fn passes(&mut self) -> bool {
        self.frames += 1;
        self.connected && (self.lose == 0 || !self.frames.is_multiple_of(self.lose))
    }

    /// One millisecond.
    fn step(&mut self) {
        self.now += MS;
        while self
            .stack
            .poll(&mut self.net, self.now, &mut chance(self.now))
            || !self.net.to_stack.is_empty()
        {}
        for frame in std::mem::take(&mut self.net.tcp) {
            if self.passes() {
                self.wire.to.push_back(frame);
            }
        }
        let at = Instant::from_micros((self.now / 1000) as i64);
        self.far.poll(at, &mut self.wire, &mut self.sockets);
        for bytes in std::mem::take(&mut self.wire.from) {
            let frame = EthernetFrame::new_checked(&bytes[..]).unwrap();
            if frame.ethertype() == EthernetProtocol::Arp {
                let mut reply = vec![0; 42];
                let mut to = EthernetFrame::new_unchecked(&mut reply);
                to.set_src_addr(EthernetAddress(MAC));
                to.set_dst_addr(ROUTER_MAC);
                to.set_ethertype(EthernetProtocol::Arp);
                ArpRepr::EthernetIpv4 {
                    operation: ArpOperation::Reply,
                    source_hardware_addr: EthernetAddress(MAC),
                    source_protocol_addr: GIVEN,
                    target_hardware_addr: ROUTER_MAC,
                    target_protocol_addr: OUTSIDE,
                }
                .emit(&mut ArpPacket::new_unchecked(to.payload_mut()));
                self.wire.to.push_back(reply);
            } else if self.passes() {
                self.net.to_stack.push_back(bytes);
            }
        }
    }

    fn run(&mut self, time: u64) {
        let until = self.now + time;
        while self.now < until {
            self.step();
        }
    }

    fn open(&mut self, owner: u64) -> Result<Socket, u32> {
        self.stack.open(TCP, owner, [0; 2])
    }

    fn connect(&mut self, owner: u64) -> Socket {
        let id = self.open(owner).unwrap();
        let Socket::Tcp(number) = id else { panic!() };
        let random = [owner as u8 ^ number as u8; 10];
        let connect = self
            .stack
            .connect(id, OUTSIDE.octets(), PORT, random, self.now);
        connect.unwrap();
        assert_eq!(self.state(id).state, CONNECTING);
        id
    }

    fn state(&mut self, id: Socket) -> SocketState {
        self.stack.state(id).unwrap()
    }

    /// Connected, with the other machine's end.
    fn pair(&mut self) -> (Socket, SocketHandle) {
        let far = self.listen();
        let id = self.connect(APP);
        self.run(100 * MS);
        assert_eq!(self.state(id).state, CONNECTED);
        (id, far)
    }

    fn receive(&mut self, id: Socket) -> Result<Vec<u8>, u32> {
        let mut out = vec![0; DATA_MAX];
        let count = self.stack.receive(id, &mut out, false)?;
        out.truncate(count);
        Ok(out)
    }

    fn news(&mut self) -> Vec<Socket> {
        std::iter::from_fn(|| self.stack.changed()).collect()
    }
}

#[test]
fn a_question_and_its_answer() {
    let mut w = World::new();
    let far = w.listen();
    let id = w.connect(APP);
    assert_eq!(w.send(id, b"early"), Err(ERR_WAIT));
    assert_eq!(w.receive(id), Err(ERR_WAIT));
    let first = w.state(id);
    w.run(100 * MS);
    let state = w.state(id);
    assert_eq!((state.state, state.can), (CONNECTED, CAN_WRITE));
    assert_ne!((state.came, state.went), (first.came, first.went));
    let [own, other] = w.stack.addresses(id).map(|at| decode_remote(&at).unwrap());
    assert_eq!((own.0, own.1 >= 0xc000), (GIVEN.octets(), true));
    assert_eq!(other.0, OUTSIDE.octets());
    assert_eq!(w.send(id, b"question"), Ok(8));
    w.run(100 * MS);
    let mut question = [0; 100];
    assert_eq!(w.far(far).recv_slice(&mut question), Ok(8));
    assert_eq!(&question[..8], b"question");
    w.far(far).send_slice(b"answer").unwrap();
    w.far(far).close();
    w.run(100 * MS);
    let answered = w.state(id);
    assert_eq!(answered.waiting, 6);
    assert_ne!(answered.came, state.came);
    let mut out = [0; 4];
    assert_eq!(w.stack.receive(id, &mut out, true), Ok(4));
    assert_eq!(&out, b"answ");
    assert_eq!(w.receive(id).unwrap(), b"answer");
    // What the owner does itself is not news.
    assert_eq!(w.state(id).came, answered.came);
    // The end, as often as somebody asks.
    assert_eq!(w.receive(id).unwrap(), b"");
    assert_eq!(w.state(id).can, CAN_READ | CAN_WRITE);
    w.stack.finish(id).unwrap();
    assert_eq!(w.send(id, b"late"), Err(ERR_NOT_CONNECTED));
    w.run(100 * MS);
    let state = w.state(id);
    assert_eq!((state.state, state.reason), (ENDED, 0));
    assert_eq!(w.receive(id).unwrap(), b"");
}

#[test]
fn much_data_arrives_whole_when_frames_are_lost() {
    let mut w = World::new();
    let (id, far) = w.pair();
    w.lose = 23;
    let data: Vec<u8> = (0..1_000_000u32)
        .map(|i| (i.wrapping_mul(2_654_435_761) >> 24) as u8)
        .collect();
    let (mut up, mut down) = (0, 0);
    let (mut arrived, mut came) = (Vec::<u8>::new(), Vec::<u8>::new());
    let limit = w.now + 600 * SECOND;
    while arrived.len() < data.len() || came.len() < data.len() {
        assert!(w.now < limit, "{} {}", arrived.len(), came.len());
        while up < data.len() {
            match w.send(id, &data[up..data.len().min(up + DATA_MAX)]) {
                Ok(count) => up += count,
                Err(error) => {
                    assert_eq!(error, ERR_WAIT);
                    break;
                }
            }
        }
        down += w.far(far).send_slice(&data[down..]).unwrap();
        w.step();
        let mut part = vec![0; 64 * 1024];
        let count = w.far(far).recv_slice(&mut part).unwrap();
        arrived.extend(&part[..count]);
        while let Ok(part) = w.receive(id) {
            came.extend(part);
        }
    }
    assert!(arrived == data && came == data);
}

#[test]
fn every_end_has_its_reason() {
    // Nobody listens there.
    let mut w = World::new();
    let id = w.connect(APP);
    // The other machine has to find us first and forgets its answer meanwhile: the second try.
    w.run(1_500 * MS);
    let state = w.state(id);
    assert_eq!((state.state, state.reason), (ENDED, ERR_REFUSED));
    assert_eq!(w.send(id, b"x"), Err(ERR_REFUSED));
    assert_eq!(w.receive(id), Err(ERR_REFUSED));

    // Nobody answers.
    let mut w = World::new();
    w.connected = false;
    let id = w.connect(APP);
    w.run(29 * SECOND);
    assert_eq!(w.state(id).state, CONNECTING);
    w.run(2 * SECOND);
    assert_eq!(w.state(id).reason, ERR_TIMEOUT);

    // Broken off. What came before can still be read.
    let mut w = World::new();
    let (id, far) = w.pair();
    w.far(far).send_slice(b"last").unwrap();
    w.run(100 * MS);
    w.far(far).abort();
    w.run(100 * MS);
    let state = w.state(id);
    assert_eq!(
        (state.state, state.reason, state.waiting),
        (ENDED, ERR_RESET, 4)
    );
    assert_eq!(w.receive(id).unwrap(), b"last");
    assert_eq!(w.receive(id), Err(ERR_RESET));

    // The other machine disappears.
    let mut w = World::new();
    let (id, _) = w.pair();
    w.connected = false;
    w.send(id, b"anybody?").unwrap();
    w.run(119 * SECOND);
    assert_eq!(w.state(id).state, CONNECTED);
    w.run(10 * SECOND);
    assert_eq!(w.state(id).reason, ERR_TIMEOUT);
}

#[test]
fn a_quiet_connection_stays() {
    let mut w = World::new();
    let (id, far) = w.pair();
    for _ in 0..2 {
        w.run(400 * SECOND);
        assert_eq!(w.state(id).state, CONNECTED);
        w.send(id, b"still there").unwrap();
        w.run(SECOND);
        assert_eq!(w.far(far).recv_slice(&mut [0; 100]), Ok(11));
    }
}

#[test]
fn a_program_reaches_only_what_its_rights_allow() {
    let mut w = World::new();
    let near = [
        [10, 0, 2, 99], // this network
        [192, 168, 1, 1],
        [172, 16, 0, 1],
        [10, 9, 9, 9],
        [169, 254, 1, 1],
        [100, 64, 0, 1],
    ];
    let far = [
        [192, 0, 2, 7],
        [172, 32, 0, 1],
        [100, 128, 0, 1],
        [9, 9, 9, 9],
    ];
    let mut connect = |owner, address| {
        let id = w.open(owner).unwrap();
        let result = w.stack.connect(id, address, PORT, [1; 10], w.now);
        w.stack.release(id, w.now);
        w.run(5 * MS);
        result
    };
    for address in near {
        assert_eq!(
            connect(rights::CONNECT, address),
            Err(ERR_RIGHT),
            "{address:?}"
        );
        assert_eq!(connect(rights::LOCAL, address), Ok(()), "{address:?}");
        assert_eq!(connect(0, address), Ok(()), "{address:?}");
    }
    for address in far {
        assert_eq!(
            connect(rights::LOCAL, address),
            Err(ERR_RIGHT),
            "{address:?}"
        );
        assert_eq!(connect(rights::CONNECT, address), Ok(()), "{address:?}");
    }
    // Nobody: this machine, everybody at once, and what is no address.
    for address in [
        GIVEN.octets(),
        [127, 0, 0, 1],
        [255; 4],
        [224, 0, 0, 1],
        [0; 4],
    ] {
        assert_eq!(connect(0, address), Err(ERR_ADDRESS), "{address:?}");
    }
}

#[test]
fn what_the_user_takes_away_breaks_off_at_once() {
    let mut w = World::new();
    let (id, far) = w.pair();
    w.listen();
    let other = w.connect(APP + 0x100);
    let home = w.open(APP).unwrap();
    w.stack.rights.set(APP, rights::ALL).unwrap();
    w.stack.cut(APP, w.now, &mut chance(w.now));
    let near = w.stack.connect(home, [10, 0, 2, 99], PORT, [1; 10], w.now);
    near.unwrap();
    let server = w.serve(APP, 1);
    let caller = w.call(80);
    w.run(100 * MS);
    let accepted = w.accept(server).unwrap();
    w.news();
    // Not the internet any more, but still the home network and those that connect to it.
    let left = rights::LOCAL | rights::LISTEN;
    w.stack.rights.set(APP, left).unwrap();
    w.stack.cut(APP, w.now, &mut chance(w.now));
    assert_eq!(w.news(), [id]);
    let state = w.state(id);
    assert_eq!((state.state, state.reason), (ENDED, ERR_RESET));
    assert_eq!(w.send(id, b"x"), Err(ERR_RESET));
    let again = w.open(APP).unwrap();
    let connect = w
        .stack
        .connect(again, OUTSIDE.octets(), PORT, [2; 10], w.now);
    assert_eq!(connect, Err(ERR_RIGHT));
    assert_eq!(w.state(home).state, CONNECTING);
    assert_eq!(w.state(accepted).state, CONNECTED);
    w.run(100 * MS);
    // The other machine heard of it. Another program noticed nothing.
    assert_eq!(w.far(far).state(), tcp::State::Closed);
    assert_eq!(w.state(other).state, CONNECTED);

    w.stack.rights.set(APP, 0).unwrap();
    w.stack.cut(APP, w.now, &mut chance(w.now));
    for id in [home, accepted, server] {
        assert_eq!(w.state(id).reason, ERR_RESET);
    }
    w.run(100 * MS);
    assert_ne!(w.far(caller).state(), tcp::State::Established);

    // And back again.
    w.stack.rights.set(APP, APP & rights::ALL).unwrap();
    let fresh = w.open(APP).unwrap();
    let connect = w
        .stack
        .connect(fresh, OUTSIDE.octets(), PORT, [3; 10], w.now);
    assert_eq!(connect, Ok(()));
}

#[test]
fn a_connection_to_the_home_network_waits_for_the_user() {
    const HOME: [u8; 4] = [192, 168, 1, 1];
    let mut w = World::new();
    let try_home = |w: &mut World| {
        let id = w.open(APP).unwrap();
        let connect = w.stack.connect(id, HOME, PORT, [1; 10], w.now);
        connect.map(|()| id)
    };
    let set = |w: &mut World, now| {
        w.stack.rights.set(APP, now).unwrap();
        w.stack.cut(APP, w.now, &mut chance(w.now));
    };
    let asks = rights::CONNECT | rights::ASK;
    assert_eq!(try_home(&mut w), Err(ERR_RIGHT));
    set(&mut w, asks);
    // The internet is no reason to ask.
    w.connect(APP);
    assert!(!w.stack.rights.has_tried(APP));
    let id = try_home(&mut w).unwrap();
    assert!(w.stack.rights.has_tried(APP));
    assert_eq!(w.send(id, b"x"), Err(ERR_WAIT));
    assert_eq!(w.receive(id), Err(ERR_WAIT));
    w.news();
    // Nothing goes out before the answer, whatever else is set again.
    set(&mut w, asks);
    w.run(100 * MS);
    assert_eq!(w.state(id).state, CONNECTING);
    let nobody = encode_remote([0; 4], 0);
    assert_eq!(w.stack.addresses(id)[1], nobody);
    set(&mut w, rights::CONNECT | rights::LOCAL);
    assert_eq!(w.stack.addresses(id)[1], encode_remote(HOME, PORT));
    assert_eq!(w.state(id).state, CONNECTING);

    // No.
    set(&mut w, asks);
    assert_eq!(w.state(id).reason, ERR_RESET);
    let id = try_home(&mut w).unwrap();
    w.news();
    set(&mut w, rights::CONNECT);
    assert_eq!(w.news(), [id]);
    let state = w.state(id);
    assert_eq!((state.state, state.reason), (ENDED, ERR_RIGHT));

    // No answer. A second try does not wait again.
    set(&mut w, asks);
    let id = try_home(&mut w).unwrap();
    w.stack.release(id, w.now);
    let id = try_home(&mut w).unwrap();
    let ends = w.now + HELD_NS;
    assert!(w.stack.next_poll(w.now).is_some_and(|at| at <= ends));
    w.now = ends;
    w.step();
    assert_eq!(w.state(id).reason, ERR_RIGHT);
    assert_eq!(try_home(&mut w), Err(ERR_RIGHT));
}

#[test]
fn one_program_cannot_take_all_connections() {
    let mut w = World::new();
    let open = |w: &mut World, owner| -> Vec<Socket> {
        std::iter::from_fn(|| w.open(owner).ok()).collect()
    };
    let first = open(&mut w, 0x101);
    assert_eq!(first.len(), PER_OWNER);
    let second = open(&mut w, 0x201);
    assert_eq!(second.len(), SOCKETS - PER_OWNER);
    assert_eq!(w.open(0x301), Err(ERR_BUSY));
    w.stack.release(first[0], w.now);
    w.step();
    assert_eq!(w.open(0x301), Ok(first[0]));
}

impl World {
    /// How much the other machine gets to send when the program does not read.
    fn fills(&mut self, id: Socket, far: SocketHandle) -> u32 {
        let mut before = None;
        while before != Some(self.state(id).waiting) {
            before = Some(self.state(id).waiting);
            for _ in 0..50 {
                let _ = self.far(far).send_slice(&[7; 64 * 1024]);
                self.step();
            }
        }
        self.state(id).waiting
    }
}

#[test]
fn the_first_connections_of_a_program_have_more_room() {
    const LARGE: u32 = 512 * 1024;
    const ORDINARY: u32 = 128 * 1024;
    let mut w = World::new();
    let pairs: Vec<_> = (0..5).map(|_| w.pair()).collect();
    let sizes: Vec<_> = pairs.iter().map(|&(id, far)| w.fills(id, far)).collect();
    assert_eq!(sizes, [LARGE, LARGE, LARGE, LARGE, ORDINARY]);
    // The place is free again when one of them is gone.
    w.stack.release(pairs[0].0, w.now);
    w.run(100 * MS);
    let (id, far) = w.pair();
    assert_eq!(w.fills(id, far), LARGE);
    // Eight in all: four are left for others.
    let mut others = Vec::new();
    for other in 1..=5 {
        let far = w.listen();
        let id = w.connect(APP | other << 16);
        w.run(100 * MS);
        others.push(w.fills(id, far));
    }
    assert_eq!(others, [LARGE, LARGE, LARGE, LARGE, ORDINARY]);
}

#[test]
fn a_caller_gets_ordinary_room() {
    let mut w = World::new();
    let id = w.serve(rights::LISTEN | 0x100, 4);
    let far = w.call(50_000);
    w.run(100 * MS);
    let accepted = w.accept(id).unwrap();
    assert_eq!(w.fills(accepted, far), 128 * 1024);
}

#[test]
fn only_what_the_owner_does_not_know_is_news() {
    let mut w = World::new();
    let far = w.listen();
    let id = w.connect(APP);
    w.run(100 * MS);
    assert_eq!(w.news(), [id]);
    assert_eq!(w.news(), []);
    w.state(id);
    w.far(far).send_slice(b"one").unwrap();
    w.run(100 * MS);
    assert_eq!(w.news(), [id]);
    // Not read, and more comes.
    w.far(far).send_slice(b"two").unwrap();
    w.run(100 * MS);
    assert_eq!(w.news(), [id]);
    assert_eq!(w.receive(id).unwrap(), b"onetwo");
    w.run(100 * MS);
    assert_eq!(w.news(), []);
    // Full, and then there is room again.
    while w.send(id, &[7; DATA_MAX]).is_ok() {}
    w.far(far).recv_slice(&mut [0; 10]).ok();
    w.run(100 * MS);
    assert_eq!(w.news(), [id]);
    w.state(id);
    w.far(far).close();
    w.run(100 * MS);
    assert_eq!(w.news(), [id]);
}

#[test]
fn small_pieces_go_at_once_when_the_program_wants_it() {
    for (options, at_once) in [(0, 1), (crate::protocol::NO_DELAY, 2)] {
        let mut w = World::new();
        let (id, far) = w.pair();
        w.stack.set_options(id, options).unwrap();
        // The other side waits a little with its answer to the first one.
        for piece in [b"a", b"b"] {
            w.send(id, piece).unwrap();
            w.step();
        }
        assert_eq!(w.far(far).recv_queue(), at_once);
        w.run(100 * MS);
        assert_eq!(w.far(far).recv_queue(), 2);
        assert_eq!(w.stack.set_options(id, 2), Err(ERR_MALFORMED));
    }
}

#[test]
fn what_was_sent_still_arrives_when_the_program_is_gone() {
    let mut w = World::new();
    let (id, far) = w.pair();
    w.send(id, b"goodbye").unwrap();
    w.stack.release(id, w.now);
    w.run(100 * MS);
    let mut out = [0; 100];
    assert_eq!(w.far(far).recv_slice(&mut out), Ok(7));
    assert_eq!(w.far(far).state(), tcp::State::CloseWait);
    // More comes that nobody will read: broken off, and the place is free.
    w.far(far).send_slice(b"wait").unwrap();
    w.run(100 * MS);
    assert_eq!(w.far(far).state(), tcp::State::Closed);
    assert_eq!(w.stack.state(id), Err(ERR_NOT_CONNECTED));

    // The other side does not end its half: not for ever.
    let (id, _) = w.pair();
    w.stack.release(id, w.now);
    w.run(59 * SECOND);
    assert!(w.stack.state(id).is_ok());
    w.run(2 * SECOND);
    assert_eq!(w.stack.state(id), Err(ERR_NOT_CONNECTED));
}

#[test]
fn a_lost_network_ends_the_connections() {
    let mut w = World::new();
    let (id, _) = w.pair();
    w.stack.set_carrier(false);
    assert_eq!(w.news(), [id]);
    let state = w.state(id);
    assert_eq!((state.state, state.reason), (ENDED, ERR_OFFLINE));
    let new = w.open(APP).unwrap();
    let connect = w.stack.connect(new, OUTSIDE.octets(), PORT, [1; 10], w.now);
    assert_eq!(connect, Err(ERR_OFFLINE));
}

/// The local port and the first sequence number.
fn first_frame(w: &mut World, random: [u8; 10]) -> (u16, i32) {
    let id = w.open(0).unwrap();
    let from = w.net.sent.len();
    let connect = w.stack.connect(id, OUTSIDE.octets(), PORT, random, w.now);
    connect.unwrap();
    w.run(5 * MS);
    let syn = w.net.sent[from..].iter().find_map(|bytes| {
        let frame = EthernetFrame::new_checked(&bytes[..]).unwrap();
        let packet = Ipv4Packet::new_checked(frame.payload()).ok()?;
        let tcp = (packet.next_header() == IpProtocol::Tcp).then(|| packet.payload())?;
        let tcp = TcpPacket::new_checked(tcp).unwrap();
        tcp.syn().then(|| (tcp.src_port(), tcp.seq_number().0))
    });
    w.stack.release(id, w.now);
    w.run(5 * MS);
    syn.unwrap()
}

#[test]
fn the_first_number_tells_nothing_about_the_next_one() {
    let mut w = World::new();
    let random = [1, 2, 3, 4, 5, 6, 7, 8, 9, 10];
    let one = first_frame(&mut w, random);
    assert!(one.0 >= 49152);
    // Only from what came for this connection, whatever was sent before.
    assert_eq!(first_frame(&mut w, random), one);
    let other = first_frame(&mut w, [10, 9, 8, 7, 6, 5, 4, 3, 2, 1]);
    assert!(one.0 != other.0 && one.1 != other.1, "{one:?} {other:?}");
}

/// A server program: it may wait for others, and nothing else.
const SERVER: u64 = rights::LISTEN | 0x500;

impl World {
    fn serve(&mut self, owner: u64, backlog: u16) -> Socket {
        let id = self.open(owner).unwrap();
        self.stack.listen(id, PORT, backlog, [0; 2]).unwrap();
        id
    }

    /// The other machine connects from `port`.
    fn call(&mut self, port: u16) -> SocketHandle {
        let buffer = || tcp::SocketBuffer::new(vec![0; 64 * 1024]);
        let mut socket = tcp::Socket::new(buffer(), buffer());
        socket
            .connect(self.far.context(), (GIVEN, PORT), port)
            .unwrap();
        self.sockets.add(socket)
    }

    fn accept(&mut self, id: Socket) -> Result<Socket, u32> {
        let accepted = self.stack.first_waiting(id)?;
        self.stack.take(accepted);
        Ok(accepted)
    }

    /// Only the first packet of a connection, from any address. Returns the number that we answer with.
    fn knock(&mut self, from: [u8; 4], port: u16, seed: u8) -> Option<i32> {
        self.net.to_stack.push_back(first_packet(from, port));
        let before = self.net.sent.len();
        self.stack
            .poll(&mut self.net, self.now, &mut |bytes: &mut [u8; 16]| {
                bytes.fill(seed);
                true
            });
        let answers = self.net.sent[before..].iter();
        answers.filter_map(|bytes| answer(bytes, port)).next()
    }
}

fn first_packet(from: [u8; 4], port: u16) -> Vec<u8> {
    let tcp = TcpRepr {
        src_port: port,
        dst_port: PORT,
        control: TcpControl::Syn,
        seq_number: TcpSeqNumber(1),
        ack_number: None,
        window_len: 1000,
        window_scale: None,
        max_seg_size: Some(1460),
        sack_permitted: false,
        sack_ranges: [None; 3],
        timestamp: None,
        payload: &[],
    };
    let ip = Ipv4Repr {
        src_addr: from.into(),
        dst_addr: GIVEN,
        next_header: IpProtocol::Tcp,
        payload_len: tcp.buffer_len(),
        hop_limit: 64,
    };
    let mut bytes = vec![0; 14 + 20 + tcp.buffer_len()];
    let mut frame = EthernetFrame::new_unchecked(&mut bytes);
    frame.set_src_addr(ROUTER_MAC);
    frame.set_dst_addr(EthernetAddress(MAC));
    frame.set_ethertype(EthernetProtocol::Ipv4);
    let sums = smoltcp::phy::ChecksumCapabilities::default();
    let mut packet = Ipv4Packet::new_unchecked(frame.payload_mut());
    ip.emit(&mut packet, &sums);
    tcp.emit(
        &mut TcpPacket::new_unchecked(packet.payload_mut()),
        &IpAddress::Ipv4(from.into()),
        &GIVEN.into(),
        &sums,
    );
    bytes
}

/// The first sequence number, if the frame agrees to a connection with that port.
fn answer(bytes: &[u8], port: u16) -> Option<i32> {
    let frame = EthernetFrame::new_checked(bytes).ok()?;
    let packet = Ipv4Packet::new_checked(frame.payload()).ok()?;
    if frame.ethertype() != EthernetProtocol::Ipv4 || packet.next_header() != IpProtocol::Tcp {
        return None;
    }
    let tcp = TcpPacket::new_checked(packet.payload()).ok()?;
    (tcp.syn() && tcp.ack() && tcp.dst_port() == port).then(|| tcp.seq_number().0)
}

#[test]
fn others_can_connect_to_a_program_that_listens() {
    let mut w = World::new();
    // Every third frame is lost.
    w.lose = 3;
    let server = w.serve(SERVER, 5);
    assert_eq!(w.state(server).state, LISTENING);
    assert_eq!(w.accept(server), Err(ERR_WAIT));
    let far = w.call(4000);
    w.run(20 * SECOND);
    assert_eq!(w.far(far).state(), tcp::State::Established);
    assert!(w.news().contains(&server));
    let state = w.state(server);
    assert_eq!((state.can, state.waiting, state.came), (CAN_READ, 1, 1));

    let id = w.accept(server).unwrap();
    assert_eq!((w.state(server).can, w.state(server).waiting), (0, 0));
    assert_eq!(w.accept(server), Err(ERR_WAIT));
    let ends = [
        encode_remote(GIVEN.octets(), PORT),
        encode_remote(OUTSIDE.octets(), 4000),
    ];
    assert_eq!(w.stack.addresses(id), ends);
    w.far(far).send_slice(b"question").unwrap();
    w.run(5 * SECOND);
    assert_eq!(w.receive(id).unwrap(), b"question");
    w.send(id, b"answer").unwrap();
    // It stays when nobody listens any more.
    w.stack.release(server, w.now);
    w.run(5 * SECOND);
    let mut out = [0; 10];
    assert_eq!(w.far(far).recv_slice(&mut out), Ok(6));
    assert_eq!(w.state(id).state, CONNECTED);
    assert!(w.stack.state(server).is_err());
}

#[test]
fn nobody_gets_in_without_a_program_with_the_right() {
    let mut w = World::new();
    for owner in [APP, rights::CONNECT | rights::LOCAL | rights::PING] {
        let id = w.open(owner).unwrap();
        assert_eq!(w.stack.listen(id, PORT, 1, [0; 2]), Err(ERR_RIGHT));
    }
    // The first answer may wait for the hardware address, and get lost.
    let far = w.call(4000);
    w.run(5 * SECOND);
    assert_eq!(w.far(far).state(), tcp::State::Closed);

    // One port, one program, until it is gone.
    let server = w.serve(SERVER, 1);
    let other = w.open(0).unwrap();
    assert_eq!(w.stack.listen(other, PORT, 1, [0; 2]), Err(ERR_IN_USE));
    assert_eq!(w.stack.listen(server, 81, 1, [0; 2]), Err(ERR_MALFORMED));
    w.stack.release(server, w.now);
    assert_eq!(w.stack.listen(other, PORT, 1, [0; 2]), Ok(()));
    // Any port.
    let ports = [(); 2].map(|()| {
        let any = w.open(0).unwrap();
        w.stack.listen(any, 0, 1, [7; 2]).unwrap();
        decode_remote(&w.stack.addresses(any)[0]).unwrap()
    });
    assert_eq!(ports, [([0; 4], 0xc707), ([0; 4], 0xc708)]);
    // Not a connection, and not for UDP.
    let far = w.listen();
    let id = w.connect(APP);
    assert_eq!(w.stack.first_waiting(id), Err(ERR_MALFORMED));
    let datagrams = w.stack.open(UDP, 0, [0; 2]).unwrap();
    assert_eq!(w.stack.listen(datagrams, 1, 1, [0; 2]), Err(ERR_MALFORMED));
    w.sockets.remove(far);
}

#[test]
fn only_so_many_wait() {
    let mut w = World::new();
    let server = w.serve(SERVER, 2);
    let far = [4000, 4001, 4002].map(|port| {
        let far = w.call(port);
        w.run(20 * MS);
        far
    });
    let connected = |w: &mut World| far.map(|far| w.far(far).state() == tcp::State::Established);
    assert_eq!(connected(&mut w), [true, true, false]);
    // In the order that they came. The third one asks again by itself.
    let first = w.accept(server).unwrap();
    assert_eq!(decode_remote(&w.stack.addresses(first)[1]).unwrap().1, 4000);
    w.run(5 * SECOND);
    assert_eq!(connected(&mut w), [true; 3]);
    let second = w.accept(server).unwrap();
    assert_eq!(
        decode_remote(&w.stack.addresses(second)[1]).unwrap().1,
        4001
    );

    // Whoever nobody has accepted is told when the program ends.
    w.stack.release(server, w.now);
    w.run(100 * MS);
    assert_eq!(connected(&mut w), [true, true, false]);
    assert_eq!(w.far(far[2]).state(), tcp::State::Closed);
}

#[test]
fn a_flood_leaves_room_for_others() {
    let mut w = World::new();
    let server = w.serve(SERVER, u16::MAX);
    let mut answered = 0;
    for last in 1..=200 {
        w.knock([9, 9, 9, last], 4000, last);
        w.step();
    }
    for bytes in &w.net.sent {
        answered += usize::from(answer(bytes, 4000).is_some());
    }
    assert!(answered >= 1);
    let others = std::iter::from_fn(|| w.open(APP).ok()).count();
    assert_eq!(others, PER_OWNER);
    assert_eq!(w.state(server).waiting, 0);
    // They never answer, and then a real one gets in.
    w.run(11 * SECOND);
    let far = w.call(4001);
    w.run(100 * MS);
    assert_eq!(w.far(far).state(), tcp::State::Established);
    assert_eq!(w.state(server).waiting, 1);
}

#[test]
fn a_packet_that_makes_no_sense_takes_no_place() {
    let mut w = World::new();
    let server = w.serve(SERVER, 1);
    let good = first_packet(OUTSIDE.octets(), 4000);
    let mut broken: Vec<Vec<u8>> = (14..good.len())
        .map(|at| {
            let mut bytes = good.clone();
            bytes[at] ^= 0x55;
            bytes
        })
        .collect();
    broken.extend((0..good.len()).map(|length| good[..length].to_vec()));
    // From nobody, from everybody and from ourselves.
    let sources = [
        [0; 4],
        [255; 4],
        [224, 0, 0, 1],
        [127, 0, 0, 1],
        GIVEN.octets(),
    ];
    broken.extend(sources.map(|from| first_packet(from, 4000)));
    broken.push(first_packet(OUTSIDE.octets(), 0));
    for bytes in broken {
        w.net.to_stack.push_back(bytes);
        w.step();
    }
    // The only place is free.
    let far = w.call(4001);
    w.run(100 * MS);
    assert_eq!(w.far(far).state(), tcp::State::Established);
    assert!(w.accept(server).is_ok());
}

#[test]
fn the_number_for_a_caller_tells_nothing_about_the_next_one() {
    let mut w = World::new();
    w.serve(SERVER, 8);
    // The first one waits for the machine's hardware address.
    w.knock(OUTSIDE.octets(), 3999, 1);
    w.run(20 * MS);
    let numbers = [(4000, 7), (4001, 7), (4002, 8)]
        .map(|(port, seed)| w.knock(OUTSIDE.octets(), port, seed).unwrap());
    // Only from what came for this connection, whatever was sent before.
    assert_eq!(numbers[0], numbers[1]);
    assert_ne!(numbers[1], numbers[2]);
    // Nobody hears us: the answer is repeated, and stays the same.
    w.connected = false;
    w.run(5 * SECOND);
    assert_eq!(w.knock(OUTSIDE.octets(), 4002, 9), None);
    w.run(2 * SECOND);
    let again = w.net.sent.iter().filter_map(|bytes| answer(bytes, 4002));
    let again: Vec<i32> = again.collect();
    assert!(again.len() > 2, "{again:?}");
    assert!(
        again.iter().all(|&number| number == numbers[2]),
        "{again:?}"
    );
}

#[test]
fn who_listens_goes_on_after_the_network_was_away() {
    let mut w = World::new();
    let server = w.serve(SERVER, 4);
    w.call(4000);
    w.run(100 * MS);
    assert_eq!(w.state(server).waiting, 1);
    w.stack.set_carrier(false);
    let state = w.state(server);
    assert_eq!((state.state, state.waiting), (LISTENING, 0));
}
