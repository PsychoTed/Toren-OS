// SPDX-License-Identifier: MIT OR Apache-2.0
//! One network link's protocols: ARP, IPv4, DHCP, DNS and ping, by smoltcp. No system calls and
//! no unsafe code, so the tests run it on the host against a network of their own.
#![forbid(unsafe_code)]

use crate::net_link::{FRAME_MAX, HEADER};
use crate::protocol::{
    CONFIGURING, DNS_SERVERS, ERR_ADDRESS, ERR_BUSY, ERR_MALFORMED, ERR_NOT_FOUND, ERR_OFFLINE,
    ERR_TIMEOUT, NAME_MAX, NO_CARRIER, ONLINE, PING_MAX_MS, Status,
};
use alloc::{boxed::Box, vec};
use smoltcp::iface::{Config, Interface, PollIngressSingleResult, SocketHandle, SocketSet};
use smoltcp::phy::{ChecksumCapabilities, Device, DeviceCapabilities, Medium};
use smoltcp::socket::{dhcpv4, dns, icmp};
use smoltcp::time::Instant;
use smoltcp::wire::{
    ArpOperation, ArpPacket, ArpRepr, DnsQueryType, EthernetAddress, EthernetFrame,
    EthernetProtocol, HardwareAddress, Icmpv4Packet, Icmpv4Repr, IpAddress, IpCidr, Ipv4Address,
    Ipv4Cidr,
};

/// Addresses in one answer to a name lookup (the `dns-max-result-count` feature).
pub const ADDRESSES: usize = 4;
/// Requests that wait for the network at the same time.
pub const REQUESTS: usize = 8;
/// Random bytes in every echo request, so that only an answer to it counts.
const PING_DATA: usize = 32;
const ECHO_BYTES: usize = 8 + PING_DATA;
/// Random bytes a new stack needs: its seed and the ping data.
pub const RANDOM: usize = 8 + PING_DATA;
/// An ARP packet for IPv4 over Ethernet.
const ARP_BYTES: usize = 28;
const ASK_EVERY_NS: u64 = 1_000_000_000;
const RESOLVE_TIMEOUT_NS: u64 = 10_000_000_000;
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

enum Work {
    Resolve(dns::QueryHandle),
    /// A socket of its own: a request that waits for a silent neighbour's hardware address holds
    /// up its socket, and must not hold up the other pings.
    Ping {
        socket: SocketHandle,
        address: Ipv4Address,
        sequence: u16,
        sent: u64,
        /// When to ask for the next hop's hardware address (again).
        ask_at: u64,
    },
}

struct Request {
    work: Work,
    deadline: u64,
}

/// What became of a request; the error is a code from the protocol.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Outcome {
    Addresses([[u8; 4]; ADDRESSES], usize),
    /// Nanoseconds.
    Echo(u64),
}

pub struct Stack {
    interface: Interface,
    sockets: SocketSet<'static>,
    dhcp: SocketHandle,
    dns: SocketHandle,
    rx: Box<[u8; FRAME_MAX]>,
    tx: Box<[u8; FRAME_MAX]>,
    mtu: usize,
    mac: [u8; 6],
    carrier: bool,
    config: Option<Status>,
    requests: [Option<Request>; REQUESTS],
    sequence: u16,
    ping_data: [u8; PING_DATA],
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

/// smoltcp's clock, from nanoseconds since boot.
fn instant(ns: u64) -> Instant {
    Instant::from_micros((ns / 1000) as i64)
}

/// An address one machine can have on this side of a router.
fn is_host(address: Ipv4Address) -> bool {
    !(address.is_unspecified() || address.is_broadcast() || address.is_multicast())
        && address.octets()[0] != 0
}

impl Stack {
    /// `mac` must be a unicast address, `mtu` within the link protocol's limits and `random`
    /// really random.
    pub fn new(mac: [u8; 6], mtu: usize, random: [u8; RANDOM], now: u64) -> Self {
        let (seed, data) = random.split_at(8);
        let mut config = Config::new(HardwareAddress::Ethernet(EthernetAddress(mac)));
        config.random_seed = seed.iter().fold(0, |n, &b| n << 8 | u64::from(b));
        let mut ping_data = [0; PING_DATA];
        ping_data.copy_from_slice(data);
        let (mut rx, mut tx) = (Box::new([0; FRAME_MAX]), Box::new([0; FRAME_MAX]));
        let interface = Interface::new(
            config,
            &mut Port {
                link: &mut Nowhere,
                rx: &mut rx,
                tx: &mut tx,
                mtu,
            },
            instant(now),
        );
        let mut sockets = SocketSet::new(vec![]);
        let dhcp = sockets.add(dhcpv4::Socket::new());
        let dns = sockets.add(dns::Socket::new(&[], vec![]));
        Self {
            interface,
            sockets,
            dhcp,
            dns,
            rx,
            tx,
            mtu,
            mac,
            carrier: false,
            config: None,
            requests: [const { None }; REQUESTS],
            sequence: 0,
            ping_data,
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

    /// The device's connection came or went. A new connection may be another network, so the
    /// address is asked for again.
    pub fn set_carrier(&mut self, up: bool) {
        if up != self.carrier {
            self.carrier = up;
            self.sockets.get_mut::<dhcpv4::Socket>(self.dhcp).reset();
            self.configure(None);
        }
    }

    /// Receives, sends and runs the timers. `true`: more frames may wait, poll again soon.
    pub fn poll(&mut self, link: &mut impl Link, now: u64) -> bool {
        if !self.carrier {
            return false;
        }
        let at = instant(now);
        let mut port = Port {
            link,
            rx: &mut self.rx,
            tx: &mut self.tx,
            mtu: self.mtu,
        };
        let mut left = BURST;
        while left > 0 {
            let result = self
                .interface
                .poll_ingress_single(at, &mut port, &mut self.sockets);
            if result == PollIngressSingleResult::None {
                break;
            }
            left -= 1;
        }
        self.interface.poll_maintenance(at);
        self.interface.poll_egress(at, &mut port, &mut self.sockets);
        self.ask_neighbours(link, now);

        let event = self.sockets.get_mut::<dhcpv4::Socket>(self.dhcp).poll();
        let config = match event {
            None => return left == 0,
            Some(dhcpv4::Event::Deconfigured) => None,
            Some(dhcpv4::Event::Configured(config)) => {
                Some((config.address, config.router, config.dns_servers))
            }
        };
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

    /// Asks for the hardware address behind every waiting ping, once a second. smoltcp asks too,
    /// but for one address a second in all, and always for the oldest socket's first: one silent
    /// neighbour would keep all later pings from finding theirs. It learns from the answers to
    /// these requests just as well.
    fn ask_neighbours(&mut self, link: &mut impl Link, now: u64) {
        let Some(config) = self.config else { return };
        let own = Ipv4Address::from(config.address);
        let network = Ipv4Cidr::new(own, config.prefix);
        for request in self.requests.iter_mut().flatten() {
            let Work::Ping {
                address, ask_at, ..
            } = &mut request.work
            else {
                continue;
            };
            let next_hop = match network.contains_addr(address) {
                true => *address,
                false => Ipv4Address::from(config.router),
            };
            if now < *ask_at || next_hop.is_unspecified() || !link.can_send() {
                continue;
            }
            *ask_at = now.saturating_add(ASK_EVERY_NS);
            let question = ArpRepr::EthernetIpv4 {
                operation: ArpOperation::Request,
                source_hardware_addr: EthernetAddress(self.mac),
                source_protocol_addr: own,
                target_hardware_addr: EthernetAddress([0; 6]),
                target_protocol_addr: next_hop,
            };
            let mut bytes = [0; HEADER + ARP_BYTES];
            let mut frame = EthernetFrame::new_unchecked(&mut bytes[..]);
            frame.set_src_addr(EthernetAddress(self.mac));
            frame.set_dst_addr(EthernetAddress::BROADCAST);
            frame.set_ethertype(EthernetProtocol::Arp);
            question.emit(&mut ArpPacket::new_unchecked(frame.payload_mut()));
            link.send(&bytes);
        }
    }

    /// Takes over an address from DHCP, or drops the current one. The server is untrusted: what
    /// makes no sense is left out.
    fn configure(
        &mut self,
        config: Option<(Ipv4Cidr, Option<Ipv4Address>, [Ipv4Address; DNS_SERVERS])>,
    ) {
        self.config = None;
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
        self.sockets
            .get_mut::<dns::Socket>(self.dns)
            .update_servers(&servers[..count]);
    }

    fn free_slot(&self) -> Result<usize, u32> {
        if self.config.is_none() {
            return Err(ERR_OFFLINE);
        }
        self.requests
            .iter()
            .position(Option::is_none)
            .ok_or(ERR_BUSY)
    }

    /// Starts a name lookup. Returns the slot that [`Stack::finished`] will name.
    pub fn resolve(&mut self, name: &[u8], now: u64) -> Result<usize, u32> {
        let valid = |b: &u8| b.is_ascii_alphanumeric() || matches!(b, b'-' | b'_' | b'.');
        if name.len() > NAME_MAX || !name.iter().all(valid) {
            return Err(ERR_MALFORMED);
        }
        let name = core::str::from_utf8(name).map_err(|_| ERR_MALFORMED)?;
        let slot = self.free_slot()?;
        if self
            .config
            .is_none_or(|config| config.dns == [[0; 4]; DNS_SERVERS])
        {
            return Err(ERR_NOT_FOUND);
        }
        let query = self
            .sockets
            .get_mut::<dns::Socket>(self.dns)
            .start_query(self.interface.context(), name, DnsQueryType::A)
            .map_err(|error| match error {
                dns::StartQueryError::NoFreeSlot => ERR_BUSY,
                _ => ERR_MALFORMED,
            })?;
        self.requests[slot] = Some(Request {
            work: Work::Resolve(query),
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
                ask_at: now,
            },
            deadline: now.saturating_add(u64::from(limit_ms) * 1_000_000),
        });
        Ok(slot)
    }

    /// The next request that is done, with its slot. Call it after every [`Stack::poll`] until
    /// `None`.
    pub fn finished(&mut self, now: u64) -> Option<(usize, Result<Outcome, u32>)> {
        for slot in 0..REQUESTS {
            if let Some(result) = self.check(slot, now) {
                if let Some(Request {
                    work: Work::Ping { socket, .. },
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

    fn check(&mut self, slot: usize, now: u64) -> Option<Result<Outcome, u32>> {
        let request = self.requests[slot].as_ref()?;
        let over = if self.config.is_none() {
            Some(ERR_OFFLINE)
        } else if now >= request.deadline {
            Some(ERR_TIMEOUT)
        } else {
            None
        };
        match request.work {
            Work::Resolve(query) => {
                let socket = self.sockets.get_mut::<dns::Socket>(self.dns);
                match socket.get_query_result(query) {
                    Ok(found) => {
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
                        Err(code)
                    }),
                }
            }
            Work::Ping {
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

    /// When to call [`Stack::poll`] again if nothing else happens, in nanoseconds since boot.
    pub fn next_poll(&mut self, now: u64) -> Option<u64> {
        if !self.carrier {
            return None;
        }
        let timer = self
            .interface
            .poll_at(instant(now), &self.sockets)
            .map(|at| (at.total_micros().max(0) as u64).saturating_mul(1000));
        let requests = self.requests.iter().flatten().map(|r| match r.work {
            Work::Ping { ask_at, .. } => r.deadline.min(ask_at),
            Work::Resolve(_) => r.deadline,
        });
        requests.chain(timer).min()
    }
}
