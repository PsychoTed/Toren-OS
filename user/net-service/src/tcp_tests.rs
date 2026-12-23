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
