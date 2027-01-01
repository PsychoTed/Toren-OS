// SPDX-License-Identifier: MIT OR Apache-2.0
//! One network link's protocols: ARP, IPv4, DHCP, DNS and ping, by smoltcp. No system calls and
//! no unsafe code, so the tests run it on the host against a network of their own.
#![forbid(unsafe_code)]

use crate::names::Question;
use crate::neighbours::{CONNECTED_NS, Neighbours, WAITING_NS, next_hop};
use crate::net_link::{FRAME_MAX, HEADER};
use crate::ntp::{self, Answer, Random};
use crate::protocol::{
    CONFIGURING, DNS_SERVERS, ERR_ADDRESS, ERR_BUSY, ERR_MALFORMED, ERR_NOT_FOUND, ERR_OFFLINE,
    ERR_RIGHT, ERR_TIMEOUT, ERR_TOO_LONG, NAME_MAX, NAME_PORT, NO_CARRIER, ONLINE, PING_MAX_MS,
    QUESTION_MAX, REMOTE_BYTES, SocketState, Status, TCP, UDP, decode_remote, encode_remote,
    rights,
};
use crate::rights::Rights;
use crate::tcp::{After, Connections, PER_OWNER, SOCKETS};
use crate::udp::{Peer, Sockets};
use alloc::{boxed::Box, vec, vec::Vec};
use smoltcp::iface::{Config, Interface, PollIngressSingleResult, SocketHandle, SocketSet};
use smoltcp::phy::{ChecksumCapabilities, Device, DeviceCapabilities, Medium};
use smoltcp::socket::{dhcpv4, dns, icmp, udp};
use smoltcp::time::Instant;
use smoltcp::wire::{
    ArpOperation, ArpPacket, ArpRepr, DhcpMessageType, DhcpPacket, DnsQueryType, EthernetAddress,
    EthernetFrame, EthernetProtocol, HardwareAddress, Icmpv4Packet, Icmpv4Repr, IpAddress, IpCidr,
    IpEndpoint, IpProtocol, Ipv4Address, Ipv4Cidr, Ipv4Packet, TcpPacket, UdpPacket,
};

/// Addresses in one answer to a name lookup (the `dns-max-result-count` feature).
pub const ADDRESSES: usize = 4;
/// Requests that wait for the network at the same time.
pub const REQUESTS: usize = 8;
/// The slot of our own requests, for the clock (`crate::ntp`).
pub const CLOCK: usize = REQUESTS;
/// Random bytes in every echo request, so that only an answer to it counts.
const PING_DATA: usize = 32;
const ECHO_BYTES: usize = 8 + PING_DATA;
/// Random bytes a new stack needs: its seed and the ping data.
pub const RANDOM: usize = 8 + PING_DATA;
/// An ARP packet for IPv4 over Ethernet.
const ARP_BYTES: usize = 28;
const RESOLVE_TIMEOUT_NS: u64 = 10_000_000_000;
/// How long one name server may be silent before the next is asked. smoltcp waits 10 s, as long
/// as the whole lookup may take: it would never ask the second one.
const NAME_SERVER_NS: u64 = 2_000_000_000;
/// How long a silent name server stays last. The network put it first for a reason: it may be the
/// one that filters names.
const NAME_SERVERS_AGAIN_NS: u64 = 300_000_000_000;
/// When to ask a name server the same again.
const LOOKUP_AGAIN_NS: u64 = 1_000_000_000;
/// Questions of one program that wait for an answer.
const LOOKUPS: usize = 4;
const TIME_TIMEOUT_NS: u64 = 4_000_000_000;
/// The dynamic ports, 49152 and up.
const PORTS: u16 = 0xc000;
/// The DHCP option with the time servers (RFC 2132 section 8.3).
const OPT_NTP: u8 = 42;
/// Frames handled before the caller looks at its other work again.
const BURST: usize = 64;

/// What the stack needs from a link. A link that fails says `None` and `false` from then on.
pub trait Link {
    fn receive(&mut self, out: &mut [u8; FRAME_MAX]) -> Option<usize>;
    fn can_send(&mut self) -> bool;
    fn send(&mut self, frame: &[u8]);
}

/// The smoltcp device: a link and the two frame buffers.
struct Port<'p, L> {
    link: &'p mut L,
    rx: &'p mut [u8; FRAME_MAX],
    tx: &'p mut [u8; FRAME_MAX],
    mtu: usize,
    /// The time servers in the last DHCP acknowledgement: smoltcp keeps no options it does not
    /// know, unless it gets a buffer that is never freed.
    time_servers: &'p mut [[u8; 4]; ntp::SERVERS],
    /// Counts the frames from name servers.
    from_name_servers: &'p mut u32,
    /// The name server that is asked now, if there are more to try. Its "I cannot" is not shown to
    /// smoltcp, which would end the lookup there, but noted in `cannot`.
    name_server: Option<IpAddress>,
    cannot: &'p mut bool,
    /// The ports that programs listen on.
    listening: &'p [u16],
    /// Somebody wants to connect to one of them. That frame is not shown to smoltcp either:
    /// [`Stack::arrive`] is for it.
    arrival: &'p mut Option<Arrival>,
}

/// A frame that asks for a connection.
struct Arrival {
    frame: Vec<u8>,
    from: (Ipv4Address, u16),
    port: u16,
}

/// The link, but only one frame comes in.
struct Once<'l, L> {
    link: &'l mut L,
    frame: Option<Vec<u8>>,
}

impl<L: Link> Link for Once<'_, L> {
    fn receive(&mut self, out: &mut [u8; FRAME_MAX]) -> Option<usize> {
        let frame = self.frame.take()?;
        out.get_mut(..frame.len())?.copy_from_slice(&frame);
        Some(frame.len())
    }
    fn can_send(&mut self) -> bool {
        self.link.can_send()
    }
    fn send(&mut self, frame: &[u8]) {
        self.link.send(frame);
    }
}

struct Received<'t>(&'t [u8]);
struct Sender<'t, L> {
    link: &'t mut L,
    buffer: &'t mut [u8; FRAME_MAX],
}

impl smoltcp::phy::RxToken for Received<'_> {
    fn consume<R, F: FnOnce(&[u8]) -> R>(self, f: F) -> R {
        f(self.0)
    }
}

impl<L: Link> smoltcp::phy::TxToken for Sender<'_, L> {
    fn consume<R, F: FnOnce(&mut [u8]) -> R>(self, len: usize, f: F) -> R {
        // smoltcp keeps to the MTU in `capabilities`, which is at most `FRAME_MAX`.
        let frame = &mut self.buffer[..len];
        let result = f(frame);
        self.link.send(frame);
        result
    }
}

impl<L: Link> Device for Port<'_, L> {
    type RxToken<'t>
        = Received<'t>
    where
        Self: 't;
    type TxToken<'t>
        = Sender<'t, L>
    where
        Self: 't;

    fn receive(&mut self, _: Instant) -> Option<(Received<'_>, Sender<'_, L>)> {
        // A frame may need an answer: leave it in the ring until there is room for one.
        if !self.link.can_send() {
            return None;
        }
        let len = self.link.receive(self.rx)?;
        if let Some(servers) = self.rx.get(..len).and_then(time_servers) {
            *self.time_servers = servers;
        }
        // Without IP options, which nobody uses: IPv4, UDP, from port 53.
        if self.rx[12..15] == [8, 0, 0x45] && self.rx[23] == 17 && self.rx[34..36] == [0, 53] {
            *self.from_name_servers = self.from_name_servers.saturating_add(1);
            let from = [26, 27, 28, 29].map(|at| self.rx[at]);
            // SERVFAIL, NOTIMP and REFUSED. "No such name" is an answer.
            if self.name_server == Some(IpAddress::Ipv4(from.into()))
                && len > 45
                && matches!(self.rx[45] & 15, 2 | 4 | 5)
            {
                *self.cannot = true;
                // A type that nothing listens to.
                self.rx[12..14].copy_from_slice(&[0xff, 0xff]);
            }
        }
        if !self.listening.is_empty()
            && let Some(arrival) = self.rx.get(..len).and_then(arrival)
            && self.listening.contains(&arrival.port)
        {
            *self.arrival = Some(arrival);
            self.rx[12..14].copy_from_slice(&[0xff, 0xff]);
        }
        Some((
            Received(self.rx.get(..len)?),
            Sender {
                link: self.link,
                buffer: self.tx,
            },
        ))
    }

    fn transmit(&mut self, _: Instant) -> Option<Sender<'_, L>> {
        self.link.can_send().then_some(Sender {
            link: self.link,
            buffer: self.tx,
        })
    }

    fn capabilities(&self) -> DeviceCapabilities {
        let mut caps = DeviceCapabilities::default();
        caps.medium = Medium::Ethernet;
        caps.max_transmission_unit = self.mtu + HEADER;
        caps
    }
}

/// The time servers in a DHCP acknowledgement, `None` for every other frame. It is not known yet
/// whether it answers our question; smoltcp checks that before the address is used.
fn time_servers(frame: &[u8]) -> Option<[[u8; 4]; ntp::SERVERS]> {
    let frame = EthernetFrame::new_checked(frame).ok()?;
    if frame.ethertype() != EthernetProtocol::Ipv4 {
        return None;
    }
    let packet = Ipv4Packet::new_checked(frame.payload()).ok()?;
    if packet.next_header() != IpProtocol::Udp {
        return None;
    }
    let datagram = UdpPacket::new_checked(packet.payload()).ok()?;
    if (datagram.src_port(), datagram.dst_port()) != (67, 68) {
        return None;
    }
    let message = DhcpPacket::new_checked(datagram.payload()).ok()?;
    let mut servers = [[0; 4]; ntp::SERVERS];
    let mut acknowledged = false;
    for option in message.options() {
        match (option.kind, option.data) {
            (53, &[kind]) => acknowledged = DhcpMessageType::from(kind) == DhcpMessageType::Ack,
            (OPT_NTP, list) => {
                let usable = list.as_chunks::<4>().0.iter();
                let usable = usable.filter(|&&server| is_host(server.into()));
                for (to, from) in servers.iter_mut().zip(usable) {
                    *to = *from;
                }
            }
            _ => {}
        }
    }
    acknowledged.then_some(servers)
}

/// What asks for a connection. smoltcp checks the rest: whether it is for us, and the checksums.
fn arrival(bytes: &[u8]) -> Option<Arrival> {
    let frame = EthernetFrame::new_checked(bytes).ok()?;
    if frame.ethertype() != EthernetProtocol::Ipv4 {
        return None;
    }
    let packet = Ipv4Packet::new_checked(frame.payload()).ok()?;
    if packet.next_header() != IpProtocol::Tcp || packet.more_frags() || packet.frag_offset() != 0 {
        return None;
    }
    let tcp = TcpPacket::new_checked(packet.payload()).ok()?;
    if !tcp.syn() || tcp.ack() || tcp.rst() || tcp.fin() {
        return None;
    }
    Some(Arrival {
        frame: bytes.to_vec(),
        from: (packet.src_addr(), tcp.src_port()),
        port: tcp.dst_port(),
    })
}

enum Work {
    Resolve {
        query: dns::QueryHandle,
        name: Box<str>,
        /// When to ask the next name server.
        next_at: u64,
    },
    /// A program's own question, to the first name server. `socket` is only for this one.
    Lookup {
        /// The program's socket, and the address there that it asked.
        asker: usize,
        asked: Peer,
        socket: SocketHandle,
        server: IpAddress,
        question: Question,
        /// When to ask the same one again, as packets get lost.
        again_at: u64,
        /// As for `Resolve`.
        next_at: u64,
    },
    /// A question to a time server. Its socket and the hardware address are as for `Ping`.
    Time {
        socket: SocketHandle,
        address: Ipv4Address,
        nonce: [u8; 8],
        sent: u64,
    },
    /// A socket of its own: a request that waits for a silent neighbour's hardware address holds
    /// up its socket, and must not hold up the other pings.
    Ping {
        socket: SocketHandle,
        address: Ipv4Address,
        sequence: u16,
        sent: u64,
    },
}

struct Request {
    work: Work,
    deadline: u64,
}

impl Request {
    /// When a question about a name goes to the next name server. `None` for the others.
    fn next_name_server(&self) -> Option<u64> {
        match self.work {
            Work::Resolve { next_at, .. } | Work::Lookup { next_at, .. } => Some(next_at),
            _ => None,
        }
    }
}

/// What became of a request; the error is a code from the protocol.
#[derive(Clone, Debug, Eq, PartialEq)]
pub enum Outcome {
    Addresses([[u8; 4]; ADDRESSES], usize),
    /// Nanoseconds.
    Echo(u64),
    Time(Answer),
}

/// A program's socket.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Socket {
    Tcp(usize),
    Udp(usize),
}

pub struct Stack {
    interface: Interface,
    sockets: SocketSet<'static>,
    dhcp: SocketHandle,
    dns: SocketHandle,
    /// Those of `config`, the one that is asked first in front.
    name_servers: Vec<IpAddress>,
    /// Frames from name servers since the last lookup that ended well.
    from_name_servers: u32,
    /// How many of them said that they cannot answer, in this lookup.
    refusals: usize,
    /// When to go back to the network's own order.
    first_again_at: Option<u64>,
    /// A lookup without an answer, for the log.
    unanswered: Option<u32>,
    rx: Box<[u8; FRAME_MAX]>,
    tx: Box<[u8; FRAME_MAX]>,
    mtu: usize,
    mac: [u8; 6],
    carrier: bool,
    config: Option<Status>,
    /// From DHCP, 0.0.0.0 for none: the last seen, and those that came with `config`.
    heard_time_servers: [[u8; 4]; ntp::SERVERS],
    time_servers: [[u8; 4]; ntp::SERVERS],
    requests: [Option<Request>; REQUESTS + 1],
    sequence: u16,
    ping_data: [u8; PING_DATA],
    neighbours: Neighbours,
    /// What `next_hops` returned last. Its memory is used again, as that is asked for every packet.
    hops: Vec<(Ipv4Address, u64)>,
    connections: Connections,
    datagrams: Sockets,
    /// What each program may do.
    pub rights: Rights,
}

/// A link for `Interface::new`, which only asks for the capabilities.
struct Nowhere;

impl Link for Nowhere {
    fn receive(&mut self, _: &mut [u8; FRAME_MAX]) -> Option<usize> {
        None
    }
    fn can_send(&mut self) -> bool {
        false
    }
    fn send(&mut self, _: &[u8]) {}
}

/// smoltcp's side of the link. `seed` must be really random.
fn interface(mac: [u8; 6], mtu: usize, seed: [u8; 8], now: u64) -> Interface {
    let mut config = Config::new(HardwareAddress::Ethernet(EthernetAddress(mac)));
    config.random_seed = u64::from_le_bytes(seed);
    let (mut rx, mut tx) = (Box::new([0; FRAME_MAX]), Box::new([0; FRAME_MAX]));
    let mut port = Port {
        link: &mut Nowhere,
        rx: &mut rx,
        tx: &mut tx,
        mtu,
        time_servers: &mut Default::default(),
        from_name_servers: &mut 0,
        name_server: None,
        cannot: &mut false,
        listening: &[],
        arrival: &mut None,
    };
    Interface::new(config, &mut port, instant(now))
}

/// A seed for [`interface`]; `None`: there are no random bytes.
pub fn seed(random: Random<'_>) -> Option<[u8; 8]> {
    let mut bytes = [0; 16];
    random(&mut bytes).then(|| core::array::from_fn(|at| bytes[at]))
}

/// smoltcp's clock, from nanoseconds since boot.
fn instant(ns: u64) -> Instant {
    Instant::from_micros((ns / 1000) as i64)
}

/// An address in the home network or in this machine, for the right `local`. A private or
/// link-local address counts also when it lies behind the router.
fn is_local(address: Ipv4Address, network: Ipv4Cidr) -> bool {
    let shared = address.octets()[0] == 100 && address.octets()[1] & 0xc0 == 64;
    network.contains_addr(&address)
        || address.is_private()
        || address.is_link_local()
        || address.is_loopback()
        || shared
}

/// An address one machine can have on this side of a router.
fn is_host(address: Ipv4Address) -> bool {
    !(address.is_unspecified() || address.is_broadcast() || address.is_multicast())
        && address.octets()[0] != 0
}

/// A dynamic port that no UDP socket has, our own ones included. `random` picks it.
fn free_port(sockets: &SocketSet<'_>, random: [u8; 2]) -> u16 {
    let used = |port| {
        let mut all = sockets.iter();
        all.any(|(_, socket)| {
            matches!(socket, smoltcp::socket::Socket::Udp(udp) if udp.endpoint().port == port)
        })
    };
    let mut port = PORTS | u16::from_le_bytes(random);
    while used(port) {
        port = PORTS | port.wrapping_add(1);
    }
    port
}

/// Sends `question` from a new socket. Its number and port are `random`: a stranger would have to
/// guess both to answer it.
fn ask(
    sockets: &mut SocketSet<'static>,
    server: IpAddress,
    question: &mut Question,
    random: [u8; 4],
) -> SocketHandle {
    let [a, b, c, d] = random;
    let queue = |bytes| udp::PacketBuffer::new(vec![udp::PacketMetadata::EMPTY; 2], vec![0; bytes]);
    let mut socket = udp::Socket::new(queue(FRAME_MAX), queue(QUESTION_MAX));
    // Neither fails: the socket is new and empty, and the port and the address are valid.
    let _ = socket.bind(free_port(sockets, [c, d]));
    let _ = socket.send_slice(question.ask([a, b]), IpEndpoint::new(server, NAME_PORT));
    sockets.add(socket)
}

impl Stack {
    /// `mac` must be a unicast address, `mtu` within the link protocol's limits and `random`
    /// really random.
    pub fn new(mac: [u8; 6], mtu: usize, random: [u8; RANDOM], now: u64) -> Self {
        let (seed, data) = random.split_at(8);
        let mut first = [0; 8];
        first.copy_from_slice(seed);
        let mut ping_data = [0; PING_DATA];
        ping_data.copy_from_slice(data);
        let interface = interface(mac, mtu, first, now);
        let mut sockets = SocketSet::new(vec![]);
        let mut dhcp = dhcpv4::Socket::new();
        // Subnet mask, router, name servers and time servers.
        dhcp.set_parameter_request_list(&[1, 3, 6, OPT_NTP]);
        let dhcp = sockets.add(dhcp);
        let dns = sockets.add(dns::Socket::new(&[], vec![]));
        Self {
            interface,
            sockets,
            dhcp,
            dns,
            name_servers: vec![],
            from_name_servers: 0,
            refusals: 0,
            first_again_at: None,
            unanswered: None,
            rx: Box::new([0; FRAME_MAX]),
            tx: Box::new([0; FRAME_MAX]),
            mtu,
            mac,
            carrier: false,
            config: None,
            heard_time_servers: Default::default(),
            time_servers: Default::default(),
            requests: [const { None }; REQUESTS + 1],
            sequence: 0,
            ping_data,
            neighbours: Neighbours::default(),
            hops: vec![],
            connections: Connections::new(),
            datagrams: Sockets::new(),
            rights: Rights::default(),
        }
    }

    pub fn status(&self) -> Status {
        self.config.unwrap_or(Status {
            state: if self.carrier {
                CONFIGURING
            } else {
                NO_CARRIER
            },
            mac: self.mac,
            ..Status::default()
        })
    }

    pub fn online(&self) -> bool {
        self.config.is_some()
    }

    /// The time servers that this network names.
    pub fn time_servers(&self) -> &[[u8; 4]] {
        let count = self.time_servers.iter().take_while(|&&s| s != [0; 4]);
        &self.time_servers[..count.count()]
    }

    /// The device's connection came or went. A new connection may be another network, so the
    /// address is asked for again, and the connections end.
    pub fn set_carrier(&mut self, up: bool) {
        if up != self.carrier {
            self.carrier = up;
            self.sockets.get_mut::<dhcpv4::Socket>(self.dhcp).reset();
            self.configure(None);
        }
    }

    /// Receives, sends and runs the timers. `true`: more frames may wait, poll again soon.
    pub fn poll(&mut self, link: &mut impl Link, now: u64, random: Random<'_>) -> bool {
        if !self.carrier {
            return false;
        }
        // Before frames come in: `finished` has taken every answered query since the last poll.
        self.skip_silent_name_server(now, random);
        self.repeat_lookups(now);
        let mut cannot = false;
        let listening = self.connections.ports();
        let mut arrival = None;
        let at = instant(now);
        let mut port = Port {
            link,
            rx: &mut self.rx,
            tx: &mut self.tx,
            mtu: self.mtu,
            time_servers: &mut self.heard_time_servers,
            from_name_servers: &mut self.from_name_servers,
            name_server: (self.name_servers.len() > self.refusals + 1)
                .then(|| self.name_servers[0]),
            cannot: &mut cannot,
            listening: &listening,
            arrival: &mut arrival,
        };
        let mut left = BURST;
        while left > 0 {
            let result = self
                .interface
                .poll_ingress_single(at, &mut port, &mut self.sockets);
            if let Some(arrival) = port.arrival.take()
                && let Some(config) = self.config
            {
                let network = Ipv4Cidr::new(config.address.into(), config.prefix);
                let mut once = Once {
                    link: &mut *port.link,
                    frame: Some(arrival.frame),
                };
                let mut port = Port {
                    link: &mut once,
                    rx: &mut *port.rx,
                    tx: &mut *port.tx,
                    mtu: self.mtu,
                    time_servers: &mut *port.time_servers,
                    from_name_servers: &mut *port.from_name_servers,
                    name_server: None,
                    cannot: &mut false,
                    listening: &[],
                    arrival: &mut None,
                };
                let (address, from_port) = arrival.from;
                let from = IpEndpoint::new(IpAddress::Ipv4(address), from_port);
                let datagrams = &self.datagrams;
                let full = |connections: &Connections, owner| {
                    let count = |owner| connections.count(owner) + datagrams.count(owner);
                    count(None) >= SOCKETS || count(Some(owner)) >= PER_OWNER
                };
                if self.connections.knows(&self.sockets, arrival.port, from) {
                    // Our answer got lost.
                    self.interface
                        .poll_ingress_single(at, &mut port, &mut self.sockets);
                } else if is_host(address)
                    && !address.is_loopback()
                    && address != network.address()
                    && from_port != 0
                    && let Some(seed) = seed(random)
                    && let Some(id) = self.connections.arrive(
                        &mut self.sockets,
                        (arrival.port, address),
                        full,
                        now,
                    )
                {
                    // Its first number comes from a seed that nobody has seen, as in `connect`.
                    let mut chance = interface(self.mac, self.mtu, seed, now);
                    chance.update_ip_addrs(|list| {
                        let _ = list.push(IpCidr::Ipv4(network));
                    });
                    chance.poll_ingress_single(at, &mut port, &mut self.sockets);
                    self.connections.arrived(id, &mut self.sockets);
                }
            }
            self.connections.check(&mut self.sockets, After::Frame, now);
            self.datagrams.check(&mut self.sockets, After::Frame, now);
            if result == PollIngressSingleResult::None {
                break;
            }
            left -= 1;
        }
        self.interface.poll_maintenance(at);
        self.interface.poll_egress(at, &mut port, &mut self.sockets);
        self.connections
            .check(&mut self.sockets, After::Timers, now);
        self.datagrams.check(&mut self.sockets, After::Timers, now);
        self.ask_neighbours(link, now);
        if cannot {
            // The next one at the next poll, when `finished` has seen this one's answers.
            self.refusals += 1;
            for request in self.requests.iter_mut().flatten() {
                if let Work::Resolve { next_at, .. } | Work::Lookup { next_at, .. } =
                    &mut request.work
                {
                    *next_at = now;
                }
            }
        }

        let event = self.sockets.get_mut::<dhcpv4::Socket>(self.dhcp).poll();
        let config = match event {
            None => return left == 0 || cannot,
            Some(dhcpv4::Event::Deconfigured) => None,
            Some(dhcpv4::Event::Configured(config)) => {
                Some((config.address, config.router, config.dns_servers))
            }
        };
        self.time_servers = self.heard_time_servers;
        self.configure(config.map(|(address, router, servers)| {
            let mut dns = [Ipv4Address::UNSPECIFIED; DNS_SERVERS];
            let usable = servers.iter().copied().filter(|&server| is_host(server));
            for (to, from) in dns.iter_mut().zip(usable) {
                *to = from;
            }
            (address, router, dns)
        }));
        true
    }

    /// The machines to ask for and how often, the same one perhaps more than once.
    fn next_hops(&mut self) -> Vec<(Ipv4Address, u64)> {
        let mut hops = core::mem::take(&mut self.hops);
        hops.clear();
        let Some(config) = self.config else {
            return hops;
        };
        let network = Ipv4Cidr::new(config.address.into(), config.prefix);
        let mut add = |address, every| {
            let hop = next_hop(network, config.router.into(), address);
            if is_host(address) && !hop.is_unspecified() {
                hops.push((hop, every));
            }
        };
        for request in self.requests.iter().flatten() {
            match request.work {
                Work::Ping { address, .. } | Work::Time { address, .. } => add(address, WAITING_NS),
                Work::Resolve { .. } | Work::Lookup { .. } => {
                    let servers = config.dns.into_iter();
                    servers.for_each(|server| add(server.into(), WAITING_NS));
                }
            }
        }
        for (address, connecting) in self.connections.remotes() {
            add(address, if connecting { WAITING_NS } else { CONNECTED_NS });
        }
        self.datagrams
            .remotes()
            .for_each(|address| add(address, WAITING_NS));
        hops
    }

    /// See [`Neighbours`].
    fn ask_neighbours(&mut self, link: &mut impl Link, now: u64) {
        let Some(config) = self.config else { return };
        let hops = self.next_hops();
        for &(hop, every) in &hops {
            if now < self.neighbours.ask_at(hop, every, now) || !link.can_send() {
                continue;
            }
            self.neighbours.asked(hop, now);
            let question = ArpRepr::EthernetIpv4 {
                operation: ArpOperation::Request,
                source_hardware_addr: EthernetAddress(self.mac),
                source_protocol_addr: config.address.into(),
                target_hardware_addr: EthernetAddress([0; 6]),
                target_protocol_addr: hop,
            };
            let mut bytes = [0; HEADER + ARP_BYTES];
            let mut frame = EthernetFrame::new_unchecked(&mut bytes[..]);
            frame.set_src_addr(EthernetAddress(self.mac));
            frame.set_dst_addr(EthernetAddress::BROADCAST);
            frame.set_ethertype(EthernetProtocol::Arp);
            question.emit(&mut ArpPacket::new_unchecked(frame.payload_mut()));
            link.send(&bytes);
        }
        self.hops = hops;
    }

    /// Takes over an address from DHCP, or drops the current one. The server is untrusted: what
    /// makes no sense is left out.
    fn configure(
        &mut self,
        config: Option<(Ipv4Cidr, Option<Ipv4Address>, [Ipv4Address; DNS_SERVERS])>,
    ) {
        // A renewed address keeps the connections.
        let same = |old: Status| config.is_some_and(|new| new.0.address().octets() == old.address);
        if self.config.is_some_and(|old| !same(old)) {
            self.connections.offline(&mut self.sockets);
            self.datagrams.offline(&mut self.sockets);
        }
        self.config = None;
        self.neighbours.forget();
        self.interface.update_ip_addrs(|list| list.clear());
        self.interface.routes_mut().remove_default_ipv4_route();
        let mut servers = [IpAddress::Ipv4(Ipv4Address::UNSPECIFIED); DNS_SERVERS];
        let mut count = 0;
        if let Some((address, router, dns)) =
            config.filter(|(address, ..)| is_host(address.address()))
        {
            self.interface.update_ip_addrs(|list| {
                let _ = list.push(IpCidr::Ipv4(address));
            });
            let router = router
                .filter(|&router| is_host(router))
                .filter(|&router| {
                    self.interface
                        .routes_mut()
                        .add_default_ipv4_route(router)
                        .is_ok()
                })
                .unwrap_or(Ipv4Address::UNSPECIFIED);
            for server in dns.into_iter().filter(|server| is_host(*server)) {
                servers[count] = IpAddress::Ipv4(server);
                count += 1;
            }
            self.config = Some(Status {
                state: ONLINE,
                mac: self.mac,
                prefix: address.prefix_len(),
                address: address.address().octets(),
                router: router.octets(),
                dns: dns.map(|server| server.octets()),
            });
        }
        self.use_name_servers(servers[..count].to_vec());
    }

    fn use_name_servers(&mut self, servers: Vec<IpAddress>) {
        self.sockets
            .get_mut::<dns::Socket>(self.dns)
            .update_servers(&servers);
        self.name_servers = servers;
        self.first_again_at = None;
        self.refusals = 0;
    }

    /// Asks the next name server when the first has been silent for a while. The silent one goes
    /// last, for later lookups too.
    fn skip_silent_name_server(&mut self, now: u64, random: Random<'_>) {
        if self.name_servers.len() < 2 {
            return;
        }
        let late = |r: &Request| r.next_name_server().is_some_and(|at| now >= at);
        if !self.requests.iter().flatten().any(late) {
            return;
        }
        self.name_servers.rotate_left(1);
        self.first_again_at = Some(now.saturating_add(NAME_SERVERS_AGAIN_NS));
        let sockets = &mut self.sockets;
        let socket = sockets.get_mut::<dns::Socket>(self.dns);
        socket.update_servers(&self.name_servers);
        for request in self.requests.iter_mut().flatten() {
            let (query, name, next_at) = match &mut request.work {
                Work::Resolve {
                    query,
                    name,
                    next_at,
                } => (query, name, next_at),
                Work::Lookup {
                    socket,
                    server,
                    question,
                    again_at,
                    next_at,
                    ..
                } => {
                    // Another number and another port, for the reason below.
                    if let Some([a, b, c, d, ..]) = seed(random) {
                        *server = self.name_servers[0];
                        let asked = ask(sockets, *server, question, [a, b, c, d]);
                        sockets.remove(core::mem::replace(socket, asked));
                    }
                    *again_at = now.saturating_add(LOOKUP_AGAIN_NS);
                    *next_at = now.saturating_add(NAME_SERVER_NS);
                    continue;
                }
                _ => continue,
            };
            // A seed of its own again: the silent server has seen the first question, and must not
            // be able to work out this one. Without random bytes the first question stays.
            if let Some(seed) = seed(random) {
                let mut chance = interface(self.mac, self.mtu, seed, now);
                // Does not fail: the name was good the first time, and there is always a free slot.
                let socket = sockets.get_mut::<dns::Socket>(self.dns);
                if let Ok(again) = socket.start_query(chance.context(), name, DnsQueryType::A) {
                    socket.cancel_query(core::mem::replace(query, again));
                }
            }
            *next_at = now.saturating_add(NAME_SERVER_NS);
        }
    }

    /// A new socket of the `kind` [`TCP`] or [`UDP`] for the program with the badge `owner`.
    /// `random` picks the local port of UDP.
    pub fn open(&mut self, kind: u32, owner: u64, random: [u8; 2]) -> Result<Socket, u32> {
        let count = |owner| self.connections.count(owner) + self.datagrams.count(owner);
        if count(None) >= SOCKETS || count(Some(owner)) >= PER_OWNER {
            return Err(ERR_BUSY);
        }
        match kind {
            TCP => self
                .connections
                .open(&mut self.sockets, owner)
                .map(Socket::Tcp),
            UDP if self.config.is_none() => Err(ERR_OFFLINE),
            UDP => {
                let port = free_port(&self.sockets, random);
                self.datagrams
                    .open(&mut self.sockets, owner, port)
                    .map(Socket::Udp)
            }
            _ => Err(ERR_MALFORMED),
        }
    }

    /// Whether `owner` may talk to that machine and port.
    fn allowed(&self, owner: u64, address: Ipv4Address, port: u16) -> Result<Ipv4Cidr, u32> {
        let config = self.config.ok_or(ERR_OFFLINE)?;
        let network = Ipv4Cidr::new(config.address.into(), config.prefix);
        // This machine's own services are not reached this way.
        if !is_host(address)
            || address.is_loopback()
            || address == network.address()
            || network.broadcast() == Some(address)
            || port == 0
        {
            return Err(ERR_ADDRESS);
        }
        let right = match is_local(address, network) {
            true => rights::LOCAL,
            false => rights::CONNECT,
        };
        match self.rights.allows(owner, right) {
            true => Ok(network),
            false => Err(ERR_RIGHT),
        }
    }

    /// The program may not reach that address. Until when the user can still change that, if it is asked.
    fn waits_for_user(&self, owner: u64, address: Ipv4Address, now: u64) -> Option<u64> {
        let config = self.config?;
        let network = Ipv4Cidr::new(config.address.into(), config.prefix);
        is_local(address, network)
            .then(|| self.rights.try_home(owner, now))
            .flatten()
    }

    /// Starts to connect, or waits for the user; `random` must be really random. Only for TCP.
    pub fn connect(
        &mut self,
        socket: Socket,
        address: [u8; 4],
        port: u16,
        random: [u8; 10],
        now: u64,
    ) -> Result<(), u32> {
        let address = Ipv4Address::from(address);
        let id = match socket {
            Socket::Tcp(id) => id,
            // Every datagram has its address, which is checked then.
            Socket::Udp(id) => {
                self.datagrams.set_remote(id, (address, port));
                return Ok(());
            }
        };
        let owner = self.connections.owner(id).ok_or(ERR_OFFLINE)?;
        let network = match self.allowed(owner, address, port) {
            Err(ERR_RIGHT) => {
                let until = self.waits_for_user(owner, address, now).ok_or(ERR_RIGHT)?;
                return self.connections.hold(id, (address, port), until);
            }
            result => result?,
        };
        let [low, high, seed @ ..] = random;
        let mut chance = interface(self.mac, self.mtu, seed, now);
        chance.update_ip_addrs(|list| {
            let _ = list.push(IpCidr::Ipv4(network));
        });
        self.connections.connect(
            id,
            &mut self.sockets,
            &mut chance,
            (address, port),
            u16::from_le_bytes([low, high]),
            now,
        )
    }

    /// Lets others connect to `port`, or to a free one if it is 0. Only for TCP.
    pub fn listen(
        &mut self,
        socket: Socket,
        port: u16,
        backlog: u16,
        random: [u8; 2],
    ) -> Result<(), u32> {
        let Socket::Tcp(id) = socket else {
            return Err(ERR_MALFORMED);
        };
        let owner = self.connections.owner(id).ok_or(ERR_OFFLINE)?;
        if !self.rights.allows(owner, rights::LISTEN) {
            return Err(ERR_RIGHT);
        }
        let random = u16::from_le_bytes(random);
        self.connections
            .listen(id, &mut self.sockets, (port, backlog), random)
    }

    /// The connection that has waited longest at a socket that listens. [`Stack::take`] accepts it.
    pub fn first_waiting(&self, socket: Socket) -> Result<Socket, u32> {
        match socket {
            Socket::Tcp(id) => self.connections.first_waiting(id).map(Socket::Tcp),
            Socket::Udp(_) => Err(ERR_MALFORMED),
        }
    }

    pub fn take(&mut self, socket: Socket) {
        if let Socket::Tcp(id) = socket {
            self.connections.take(id);
        }
    }

    /// How many bytes of `data` were taken. For UDP it is a datagram behind its address, and all
    /// or nothing. `random` must be new and really random.
    pub fn send(
        &mut self,
        socket: Socket,
        data: &[u8],
        random: [u8; 4],
        now: u64,
    ) -> Result<usize, u32> {
        let id = match socket {
            Socket::Tcp(id) => return self.connections.send(id, &mut self.sockets, data),
            Socket::Udp(id) => id,
        };
        let (to, payload) = data
            .split_at_checked(REMOTE_BYTES)
            .filter(|(_, payload)| !payload.is_empty())
            .ok_or(ERR_MALFORMED)?;
        let (address, port) = decode_remote(to).ok_or(ERR_MALFORMED)?;
        let address = Ipv4Address::from(address);
        let owner = self.datagrams.owner(id).ok_or(ERR_OFFLINE)?;
        if address.is_loopback() && port == NAME_PORT {
            self.lookup((id, owner), (address, port), payload, random, now)?;
            return Ok(data.len());
        }
        if let Err(why) = self.allowed(owner, address, port) {
            // A datagram does not wait: the program sends another one if it matters.
            if why == ERR_RIGHT {
                self.waits_for_user(owner, address, now);
            }
            return Err(why);
        }
        self.datagrams
            .send(id, &mut self.sockets, (address, port), payload, self.mtu)?;
        Ok(data.len())
    }

    /// How many bytes there are in `out` now. For UDP one datagram behind its address. They stay
    /// for the next call too with `peek`.
    pub fn receive(&mut self, socket: Socket, out: &mut [u8], peek: bool) -> Result<usize, u32> {
        let id = match socket {
            Socket::Tcp(id) => return self.connections.receive(id, &mut self.sockets, out, peek),
            Socket::Udp(id) => id,
        };
        let (from, payload) = out
            .split_at_mut_checked(REMOTE_BYTES)
            .ok_or(ERR_MALFORMED)?;
        let ((address, port), length) = self.datagrams.receive(id, payload, peek)?;
        from.copy_from_slice(&encode_remote(address.octets(), port));
        Ok(REMOTE_BYTES + length)
    }

    /// Only for TCP.
    pub fn finish(&mut self, socket: Socket) -> Result<(), u32> {
        match socket {
            Socket::Tcp(id) => self.connections.finish(id, &mut self.sockets),
            Socket::Udp(_) => Err(ERR_MALFORMED),
        }
    }

    pub fn set_options(&mut self, socket: Socket, options: u32) -> Result<(), u32> {
        match socket {
            Socket::Tcp(id) => self.connections.set_options(id, &mut self.sockets, options),
            Socket::Udp(_) => Err(ERR_MALFORMED),
        }
    }

    /// The own address and port, and the other side's, for `ADDRESS`.
    pub fn addresses(&self, socket: Socket) -> [[u8; REMOTE_BYTES]; 2] {
        let known = match socket {
            Socket::Tcp(id) => self.connections.addresses(id, &self.sockets),
            Socket::Udp(id) => {
                let own = self.config.zip(self.datagrams.port(id));
                let own = own.map(|(own, port)| (Ipv4Address::from(own.address), port).into());
                [own, self.datagrams.remote(id).map(Into::into)]
            }
        };
        known.map(|known| {
            known.map_or(encode_remote([0; 4], 0), |at| {
                let IpAddress::Ipv4(address) = at.addr;
                encode_remote(address.octets(), at.port)
            })
        })
    }

    pub fn state(&mut self, socket: Socket) -> Result<SocketState, u32> {
        match socket {
            Socket::Tcp(id) => self.connections.state(id, &self.sockets),
            Socket::Udp(id) => self.datagrams.state(id, &self.sockets, self.mtu),
        }
    }

    pub fn release(&mut self, socket: Socket, now: u64) {
        match socket {
            Socket::Tcp(id) => self.connections.release(id, &mut self.sockets, now),
            Socket::Udp(id) => {
                self.datagrams.release(id);
                self.forget_lookups(id);
            }
        }
    }

    /// Nobody waits for the answers to the questions that the UDP socket `id` asked.
    fn forget_lookups(&mut self, id: usize) {
        for request in &mut self.requests {
            if let Some(Work::Lookup { asker, socket, .. }) =
                request.as_ref().map(|request| &request.work)
                && *asker == id
            {
                self.sockets.remove(*socket);
                *request = None;
            }
        }
    }

    /// The rights of the program with the badge `owner` are others: ends what it has open and may not have any more, and goes on with
    /// what waited for the user.
    pub fn cut(&mut self, owner: u64, time: u64, random: Random<'_>) {
        let Some(config) = self.config else {
            // Its connections are gone already, and a new one asks for the rights.
            return;
        };
        let network = Ipv4Cidr::new(config.address.into(), config.prefix);
        let now = self.rights.of(owner);
        let may = |address| match is_local(address, network) {
            true => now & rights::LOCAL != 0,
            false => now & rights::CONNECT != 0,
        };
        let listens = now & rights::LISTEN != 0;
        self.connections.cut(owner, &mut self.sockets, listens, may);
        for id in 0..SOCKETS {
            if self.datagrams.owner(id) == Some(owner) {
                self.datagrams.cut(id, &mut self.sockets, may);
                if now & rights::CONNECT == 0 {
                    self.forget_lookups(id);
                }
            }
        }
        if now & rights::LOCAL == 0 && now & rights::ASK != 0 {
            return;
        }
        while let Some((id, (address, port))) = self.connections.next_held(owner) {
            let mut bytes = [0; 16];
            let result = match random(&mut bytes) {
                true => {
                    let chance = core::array::from_fn(|at| bytes[at]);
                    self.connect(Socket::Tcp(id), address.octets(), port, chance, time)
                }
                false => Err(ERR_BUSY),
            };
            if let Err(why) = result {
                self.connections.refuse(id, why);
            }
        }
    }

    /// The next socket with something new for its owner. Call it after every [`Stack::poll`]
    /// until `None`.
    pub fn changed(&mut self) -> Option<Socket> {
        let tcp = self.connections.changed().map(Socket::Tcp);
        tcp.or_else(|| self.datagrams.changed().map(Socket::Udp))
    }

    fn free_slot(&self) -> Result<usize, u32> {
        if self.config.is_none() {
            return Err(ERR_OFFLINE);
        }
        self.requests[..REQUESTS]
            .iter()
            .position(Option::is_none)
            .ok_or(ERR_BUSY)
    }

    /// Starts a name lookup; `seed` must be new and really random. Returns the slot that [`Stack::finished`] will name.
    pub fn resolve(&mut self, name: &[u8], seed: [u8; 8], now: u64) -> Result<usize, u32> {
        let valid = |b: &u8| b.is_ascii_alphanumeric() || matches!(b, b'-' | b'_' | b'.');
        if name.len() > NAME_MAX || !name.iter().all(valid) {
            return Err(ERR_MALFORMED);
        }
        let name = core::str::from_utf8(name).map_err(|_| ERR_MALFORMED)?;
        let slot = self.free_slot()?;
        self.query(slot, name, seed, now)
    }

    /// Looks up the name of a time server, in the slot [`CLOCK`], which must be free.
    pub fn resolve_time_server(
        &mut self,
        name: &[u8],
        seed: [u8; 8],
        now: u64,
    ) -> Result<usize, u32> {
        let name = core::str::from_utf8(name).map_err(|_| ERR_MALFORMED)?;
        self.query(CLOCK, name, seed, now)
    }

    /// Sends a program's own question to the name servers. The answer comes to its socket. As with
    /// a real name server, a question can get lost: programs ask again.
    fn lookup(
        &mut self,
        (asker, owner): (usize, u64),
        asked: Peer,
        message: &[u8],
        random: [u8; 4],
        now: u64,
    ) -> Result<(), u32> {
        if !self.rights.allows(owner, rights::CONNECT) {
            return Err(ERR_RIGHT);
        }
        if message.len() > QUESTION_MAX {
            return Err(ERR_TOO_LONG);
        }
        let mut question = Question::new(message).ok_or(ERR_MALFORMED)?;
        let same = |request: &&Request| match request.work {
            Work::Lookup { asker, .. } => self.datagrams.owner(asker) == Some(owner),
            _ => false,
        };
        let waiting = self.requests.iter().flatten().filter(same).count();
        let slot = match self.free_slot() {
            Ok(slot) if waiting < LOOKUPS => slot,
            Err(ERR_OFFLINE) => return Err(ERR_OFFLINE),
            _ => return Ok(()),
        };
        self.choose_name_servers(now)?;
        let server = *self.name_servers.first().ok_or(ERR_NOT_FOUND)?;
        let socket = ask(&mut self.sockets, server, &mut question, random);
        self.requests[slot] = Some(Request {
            work: Work::Lookup {
                asker,
                asked,
                socket,
                server,
                question,
                again_at: now.saturating_add(LOOKUP_AGAIN_NS),
                next_at: now.saturating_add(NAME_SERVER_NS),
            },
            deadline: now.saturating_add(RESOLVE_TIMEOUT_NS),
        });
        Ok(())
    }

    /// Asks once more what has got no answer for a while.
    fn repeat_lookups(&mut self, now: u64) {
        for request in self.requests.iter_mut().flatten() {
            if let Work::Lookup {
                socket,
                server,
                question,
                again_at,
                ..
            } = &mut request.work
                && now >= *again_at
            {
                *again_at = now.saturating_add(LOOKUP_AGAIN_NS);
                let socket = self.sockets.get_mut::<udp::Socket>(*socket);
                // The first may still wait for the server's hardware address.
                if socket.send_queue() == 0 {
                    let to = IpEndpoint::new(*server, NAME_PORT);
                    let _ = socket.send_slice(question.again(), to);
                }
            }
        }
    }

    /// Before a question about a name: whom to ask first.
    fn choose_name_servers(&mut self, now: u64) -> Result<(), u32> {
        if self
            .config
            .is_none_or(|config| config.dns == [[0; 4]; DNS_SERVERS])
        {
            return Err(ERR_NOT_FOUND);
        }
        let resolving = |r: &Request| r.next_name_server().is_some();
        if !self.requests.iter().flatten().any(resolving) {
            self.refusals = 0;
            if let Some(config) = self.config
                && self.first_again_at.is_some_and(|at| now >= at)
            {
                let known = config.dns.iter().filter(|&&server| server != [0; 4]);
                self.use_name_servers(known.map(|&s| IpAddress::Ipv4(s.into())).collect());
            }
        }
        Ok(())
    }

    fn query(&mut self, slot: usize, name: &str, seed: [u8; 8], now: u64) -> Result<usize, u32> {
        self.choose_name_servers(now)?;
        // The question's number and port, which a stranger who wants to answer it has to guess.
        // smoltcp's generator is not made for secrets: who sees some of its numbers can work out
        // the next ones. So this question gets one of its own, which nobody has seen.
        let mut chance = interface(self.mac, self.mtu, seed, now);
        let query = self
            .sockets
            .get_mut::<dns::Socket>(self.dns)
            .start_query(chance.context(), name, DnsQueryType::A)
            .map_err(|error| match error {
                dns::StartQueryError::NoFreeSlot => ERR_BUSY,
                _ => ERR_MALFORMED,
            })?;
        self.requests[slot] = Some(Request {
            work: Work::Resolve {
                query,
                name: name.into(),
                next_at: now.saturating_add(NAME_SERVER_NS),
            },
            deadline: now.saturating_add(RESOLVE_TIMEOUT_NS),
        });
        Ok(slot)
    }

    /// Sends one echo request. Returns the slot that [`Stack::finished`] will name.
    pub fn ping(&mut self, address: [u8; 4], limit_ms: u32, now: u64) -> Result<usize, u32> {
        let address = Ipv4Address::from(address);
        if limit_ms == 0 || limit_ms > PING_MAX_MS {
            return Err(ERR_MALFORMED);
        }
        if !is_host(address) {
            return Err(ERR_ADDRESS);
        }
        let slot = self.free_slot()?;
        self.sequence = self.sequence.wrapping_add(1);
        let sequence = self.sequence;
        // One identifier per request: the sockets tell their answers apart by it. The high bits
        // are random like the data.
        let ident = u16::from_le_bytes([self.ping_data[0], self.ping_data[1]]) ^ sequence;
        let queue =
            || icmp::PacketBuffer::new(vec![icmp::PacketMetadata::EMPTY], vec![0; ECHO_BYTES]);
        let mut socket = icmp::Socket::new(queue(), queue());
        let echo = Icmpv4Repr::EchoRequest {
            ident,
            seq_no: sequence,
            data: &self.ping_data,
        };
        // Neither fails: the socket is new and empty, the address and identifier are valid.
        socket
            .bind(icmp::Endpoint::Ident(ident))
            .map_err(|_| ERR_ADDRESS)?;
        let packet = socket
            .send(echo.buffer_len(), IpAddress::Ipv4(address))
            .map_err(|_| ERR_ADDRESS)?;
        echo.emit(
            &mut Icmpv4Packet::new_unchecked(packet),
            &ChecksumCapabilities::default(),
        );
        self.requests[slot] = Some(Request {
            work: Work::Ping {
                socket: self.sockets.add(socket),
                address,
                sequence,
                sent: now,
            },
            deadline: now.saturating_add(u64::from(limit_ms) * 1_000_000),
        });
        Ok(slot)
    }

    /// Asks a time server, in the slot [`CLOCK`], which must be free. `random` is the port and the
    /// nonce of the question: a stranger would have to guess both to answer it.
    pub fn ask_time(&mut self, server: [u8; 4], random: [u8; 16], now: u64) -> Result<usize, u32> {
        let address = Ipv4Address::from(server);
        if self.config.is_none() {
            return Err(ERR_OFFLINE);
        }
        if !is_host(address) {
            return Err(ERR_ADDRESS);
        }
        let [p0, p1, nonce @ .., _, _, _, _, _, _] = random;
        let port = PORTS | u16::from_le_bytes([p0, p1]);
        let queue =
            || udp::PacketBuffer::new(vec![udp::PacketMetadata::EMPTY; 2], vec![0; 2 * 128]);
        let mut socket = udp::Socket::new(queue(), queue());
        // Neither fails: the socket is new and empty, the port and address are valid.
        socket.bind(port).map_err(|_| ERR_ADDRESS)?;
        socket
            .send_slice(
                &ntp::question(nonce),
                IpEndpoint::new(IpAddress::Ipv4(address), ntp::PORT),
            )
            .map_err(|_| ERR_ADDRESS)?;
        self.requests[CLOCK] = Some(Request {
            work: Work::Time {
                socket: self.sockets.add(socket),
                address,
                nonce,
                sent: now,
            },
            deadline: now.saturating_add(TIME_TIMEOUT_NS),
        });
        Ok(CLOCK)
    }

    /// The next request that is done, with its slot. Call it after every [`Stack::poll`] until
    /// `None`.
    pub fn finished(&mut self, now: u64) -> Option<(usize, Result<Outcome, u32>)> {
        for slot in 0..self.requests.len() {
            if self.check_lookup(slot, now) {
                continue;
            }
            if let Some(result) = self.check(slot, now) {
                if let Some(Request {
                    work: Work::Ping { socket, .. } | Work::Time { socket, .. },
                    ..
                }) = self.requests[slot].take()
                {
                    self.sockets.remove(socket);
                }
                return Some((slot, result));
            }
        }
        None
    }

    /// Whether the slot has a program's own question. Its answer goes to the program's socket.
    fn check_lookup(&mut self, slot: usize, now: u64) -> bool {
        let Some(Request {
            work:
                Work::Lookup {
                    asker,
                    asked,
                    socket,
                    server,
                    question,
                    ..
                },
            deadline,
        }) = &self.requests[slot]
        else {
            return false;
        };
        let own = self.sockets.get_mut::<udp::Socket>(*socket);
        let mut over = self.config.is_none();
        while let Ok((bytes, meta)) = own.recv() {
            let from = (meta.endpoint.addr, meta.endpoint.port);
            if from == (*server, NAME_PORT)
                && let Some(answer) = question.answer(bytes)
            {
                self.from_name_servers = 0;
                self.datagrams.deliver(*asker, *asked, &answer);
                over = true;
                break;
            }
        }
        if !over && now >= *deadline {
            self.unanswered = Some(self.from_name_servers);
            over = true;
        }
        if over {
            self.sockets.remove(*socket);
            self.requests[slot] = None;
        }
        true
    }

    fn check(&mut self, slot: usize, now: u64) -> Option<Result<Outcome, u32>> {
        let request = self.requests[slot].as_ref()?;
        let over = if self.config.is_none() {
            Some(ERR_OFFLINE)
        } else if now >= request.deadline {
            Some(ERR_TIMEOUT)
        } else {
            None
        };
        match &request.work {
            // `check_lookup`
            Work::Lookup { .. } => None,
            &Work::Resolve { query, .. } => {
                let socket = self.sockets.get_mut::<dns::Socket>(self.dns);
                match socket.get_query_result(query) {
                    Ok(found) => {
                        self.from_name_servers = 0;
                        let mut list = [[0; 4]; ADDRESSES];
                        let mut count = 0;
                        for (to, address) in list.iter_mut().zip(&found) {
                            // IPv6 is not built in, so every address is one of these.
                            let IpAddress::Ipv4(address) = address;
                            *to = address.octets();
                            count += 1;
                        }
                        Some(if count == 0 {
                            Err(ERR_NOT_FOUND)
                        } else {
                            Ok(Outcome::Addresses(list, count))
                        })
                    }
                    Err(dns::GetQueryResultError::Failed) => Some(Err(ERR_NOT_FOUND)),
                    Err(dns::GetQueryResultError::Pending) => over.map(|code| {
                        socket.cancel_query(query);
                        if code == ERR_TIMEOUT {
                            self.unanswered = Some(self.from_name_servers);
                        }
                        Err(code)
                    }),
                }
            }
            &Work::Time {
                socket,
                address,
                nonce,
                sent,
                ..
            } => {
                let from = IpEndpoint::new(IpAddress::Ipv4(address), ntp::PORT);
                let socket = self.sockets.get_mut::<udp::Socket>(socket);
                while let Ok((bytes, meta)) = socket.recv() {
                    let answer = ntp::answer(bytes, nonce, now.saturating_sub(sent));
                    if let Some(answer) = answer
                        && meta.endpoint == from
                    {
                        return Some(Ok(Outcome::Time(answer)));
                    }
                }
                over.map(Err)
            }
            &Work::Ping {
                socket,
                address,
                sequence,
                sent,
                ..
            } => {
                let socket = self.sockets.get_mut::<icmp::Socket>(socket);
                while let Ok((bytes, from)) = socket.recv() {
                    let packet = Icmpv4Packet::new_checked(bytes).ok();
                    let echo = packet.as_ref().and_then(|packet| {
                        Icmpv4Repr::parse(packet, &ChecksumCapabilities::default()).ok()
                    });
                    if let Some(Icmpv4Repr::EchoReply { seq_no, data, .. }) = echo
                        && from == IpAddress::Ipv4(address)
                        && seq_no == sequence
                        && data == self.ping_data
                    {
                        return Some(Ok(Outcome::Echo(now.saturating_sub(sent))));
                    }
                }
                over.map(Err)
            }
        }
    }

    /// Whether a name lookup has got no answer since the last call, and how many frames from name
    /// servers came since one went well: more than none means that they came but did not fit.
    pub fn unanswered_lookup(&mut self) -> Option<u32> {
        self.unanswered.take()
    }

    /// When to call [`Stack::poll`] again if nothing else happens, in nanoseconds since boot.
    pub fn next_poll(&mut self, now: u64) -> Option<u64> {
        if !self.carrier {
            return None;
        }
        let timer = self
            .interface
            .poll_at(instant(now), &self.sockets)
            .map(|at| (at.total_micros().max(0) as u64).saturating_mul(1000));
        // Nobody waits for those of a connection: they are asked for when something else happens.
        let hops = self.next_hops();
        let waited = hops.iter().filter(|(_, every)| *every == WAITING_NS);
        let questions = waited.map(|&(hop, every)| self.neighbours.ask_at(hop, every, now));
        let others = self.name_servers.len() > 1;
        let requests = self.requests.iter().flatten().flat_map(|r| {
            let again = match r.work {
                Work::Lookup { again_at, .. } => Some(again_at),
                _ => None,
            };
            let next = r.next_name_server().filter(|_| others);
            [Some(r.deadline), next, again].into_iter().flatten()
        });
        let connections = self.connections.next_check();
        let next = requests
            .chain(questions)
            .chain(connections)
            .chain(self.datagrams.next_check())
            .chain(timer)
            .min();
        self.hops = hops;
        next
    }
}
