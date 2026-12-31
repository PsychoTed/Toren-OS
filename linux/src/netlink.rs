// SPDX-License-Identifier: MIT OR Apache-2.0

//! `AF_NETLINK`: programs ask which network interfaces there are, as `getifaddrs` does. Everything else is refused,
//! and nothing is told when it changes. The requests of `ioctl` for one interface are here too.
//!
//! The library answers itself. A socket is a pipe that the library writes to and the program reads from, so waiting,
//! `poll`, `fork` and `SCM_RIGHTS` are those of other sockets.

use crate::calls::{Reply, int};
use crate::files::Object;
use crate::sockets::{KIND, Socket};
use crate::{Connection, End, Errno, Flow, Host, Interface, Peer, Pipe, Pipes, Process};
use alloc::format;
use alloc::string::String;
use alloc::sync::Arc;
use alloc::vec::Vec;
use linux_raw_sys::{general as raw, if_arp, ioctl, net, netlink};

/// `struct nlmsghdr`.
const HEADER: usize = 16;
/// `struct sockaddr_nl`.
const ADDRESS: usize = 12;
const SOL_NETLINK: u32 = 270;
/// Flags of a route. Not in `linux-raw-sys`.
const RTF_UP: u32 = 1;
const RTF_GATEWAY: u32 = 2;
/// The most in one request. Real ones are below 100 bytes.
const MAX_REQUEST: usize = 65_536;
/// `struct ifreq`, and the name in it.
const IFREQ: usize = 40;
const NAME: usize = net::IFNAMSIZ as usize;
/// `operstate`: Linux does not say it for the loopback.
const UNKNOWN: u8 = 0;
const DOWN: u8 = 2;
const UP: u8 = 6;

/// What a netlink socket has besides its pipe.
#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub struct Netlink {
    /// Its number, 0 before `bind` or the first request.
    pub(crate) port: u32,
    /// What it wants to be told about. It never is.
    pub(crate) groups: u32,
    /// It was opened as `SOCK_RAW`, which is the same.
    pub(crate) raw: bool,
}

struct Card {
    index: u32,
    name: &'static str,
    kind: u32,
    flags: u32,
    mtu: u32,
    state: u8,
    address: Option<Interface>,
}

/// The interfaces that a program sees: the loopback, and the network that the host lets it use. Which hardware
/// that is, is not told.
fn cards(host: &mut impl Host) -> Vec<Card> {
    let network = host.network();
    let has_network = network.is_some();
    let own = network.and_then(|network| network.interface());
    let up = if_arp::net_device_flags::IFF_UP as u32
        | if_arp::net_device_flags::IFF_RUNNING as u32
        | if_arp::net_device_flags::IFF_LOWER_UP as u32;
    let loopback = Card {
        index: 1,
        name: "lo",
        kind: if_arp::ARPHRD_LOOPBACK,
        flags: if_arp::net_device_flags::IFF_LOOPBACK as u32 | if has_network { up } else { 0 },
        mtu: 65_536,
        state: if has_network { UNKNOWN } else { DOWN },
        address: has_network.then_some(Interface {
            address: [127, 0, 0, 1],
            prefix: 8,
            router: [0; 4],
        }),
    };
    let ethernet = has_network.then(|| Card {
        index: 2,
        name: "eth0",
        kind: if_arp::ARPHRD_ETHER,
        flags: if_arp::net_device_flags::IFF_BROADCAST as u32 | if own.is_some() { up } else { 0 },
        mtu: 1500,
        state: if own.is_some() { UP } else { DOWN },
        address: own,
    });
    [loopback].into_iter().chain(ethernet).collect()
}

impl Interface {
    fn mask(self) -> u32 {
        let host = 32u32.saturating_sub(self.prefix.into());
        u32::MAX.checked_shl(host).unwrap_or(0)
    }

    fn broadcast(self) -> [u8; 4] {
        (u32::from_be_bytes(self.address) | !self.mask()).to_be_bytes()
    }
}

/// `/proc/net/dev`. How much was sent and received is not told.
pub(crate) fn devices_text(host: &mut impl Host) -> String {
    let mut out = String::from(
        "Inter-|   Receive                                                |  Transmit\n \
         face |bytes    packets errs drop fifo frame compressed multicast|bytes    packets errs \
         drop fifo colls carrier compressed\n",
    );
    for card in cards(host) {
        out.push_str(&format!("{:>6}:", card.name));
        for width in [8, 8, 5, 5, 5, 6, 11, 10, 9, 8, 5, 5, 5, 6, 8, 11] {
            out.push_str(&format!("{:>width$}", 0));
        }
        out.push('\n');
    }
    out
}

/// `/proc/net/route`: the router, and the network that this machine is in.
pub(crate) fn routes_text(host: &mut impl Host) -> String {
    let heading =
        "Iface\tDestination\tGateway \tFlags\tRefCnt\tUse\tMetric\tMask\t\tMTU\tWindow\tIRTT";
    let mut lines = alloc::vec![String::from(heading)];
    // Linux writes addresses as numbers of this machine, with the first byte last.
    let number = |address: [u8; 4]| u32::from_le_bytes(address);
    for card in cards(host)
        .iter()
        .filter(|card| card.kind == if_arp::ARPHRD_ETHER)
    {
        let Some(own) = card.address else { continue };
        let mask = own.mask().to_be_bytes();
        let network = (u32::from_be_bytes(own.address) & own.mask()).to_be_bytes();
        let up = RTF_UP;
        let router = (own.router, [0; 4], [0; 4], up | RTF_GATEWAY);
        let near = ([0; 4], network, mask, up);
        for (router, network, mask, flags) in [router, near] {
            if flags != up && router == [0; 4] {
                continue;
            }
            lines.push(format!(
                "{}\t{:08X}\t{:08X}\t{flags:04X}\t0\t0\t0\t{:08X}\t0\t0\t0",
                card.name,
                number(network),
                number(router),
                number(mask),
            ));
        }
    }
    // All lines are as long, with spaces at the end.
    lines.iter().map(|line| format!("{line:<127}\n")).collect()
}

/// Add one attribute, or a whole message, with what fills it up to a multiple of 4.
fn pad(out: &mut Vec<u8>) {
    out.resize(out.len().next_multiple_of(4), 0);
}

fn attribute(out: &mut Vec<u8>, kind: u32, data: &[u8]) {
    let len = data.len().saturating_add(4) as u16;
    out.extend_from_slice(&len.to_le_bytes());
    out.extend_from_slice(&(kind as u16).to_le_bytes());
    out.extend_from_slice(data);
    pad(out);
}

impl Card {
    /// `RTM_NEWLINK`.
    fn link(&self) -> Vec<u8> {
        let mut out = alloc::vec![0; 2];
        out.extend_from_slice(&(self.kind as u16).to_le_bytes());
        for word in [self.index, self.flags, 0] {
            out.extend_from_slice(&word.to_le_bytes());
        }
        let name = [self.name.as_bytes(), &[0]].concat();
        attribute(&mut out, netlink::IFLA_IFNAME as u32, &name);
        attribute(&mut out, netlink::IFLA_OPERSTATE as u32, &[self.state]);
        attribute(&mut out, netlink::IFLA_MTU as u32, &self.mtu.to_le_bytes());
        // The hardware address stays with Toren, and programs know zeros as "none".
        attribute(&mut out, netlink::IFLA_ADDRESS as u32, &[0; 6]);
        let all = if self.kind == if_arp::ARPHRD_ETHER {
            [0xFF; 6]
        } else {
            [0; 6]
        };
        attribute(&mut out, netlink::IFLA_BROADCAST as u32, &all);
        out
    }

    /// `RTM_NEWADDR`.
    fn address(&self) -> Option<Vec<u8>> {
        let own = self.address?;
        let is_loopback = self.kind == if_arp::ARPHRD_LOOPBACK;
        let scope = if is_loopback {
            raw_scope::HOST
        } else {
            raw_scope::EVERYWHERE
        };
        let permanent = netlink::IFA_F_PERMANENT as u8;
        let mut out = alloc::vec![net::AF_INET as u8, own.prefix, permanent, scope];
        out.extend_from_slice(&self.index.to_le_bytes());
        attribute(&mut out, netlink::IFA_ADDRESS as u32, &own.address);
        attribute(&mut out, netlink::IFA_LOCAL as u32, &own.address);
        if !is_loopback {
            attribute(&mut out, netlink::IFA_BROADCAST as u32, &own.broadcast());
        }
        let name = [self.name.as_bytes(), &[0]].concat();
        attribute(&mut out, netlink::IFA_LABEL as u32, &name);
        Some(out)
    }
}

/// `enum rt_scope_t`.
mod raw_scope {
    pub const EVERYWHERE: u8 = 0;
    pub const HOST: u8 = 254;
}

/// `struct nlmsghdr`.
#[derive(Clone, Copy)]
struct Request {
    len: u32,
    kind: u16,
    flags: u16,
    number: u32,
}

impl Request {
    fn take(bytes: &[u8]) -> Option<Request> {
        let [a, b, c, d, e, f, g, h, i, j, k, l, ..] = *bytes.first_chunk::<HEADER>()?;
        Some(Request {
            len: u32::from_le_bytes([a, b, c, d]),
            kind: u16::from_le_bytes([e, f]),
            flags: u16::from_le_bytes([g, h]),
            number: u32::from_le_bytes([i, j, k, l]),
        })
    }

    fn has(self, flags: u32) -> bool {
        u32::from(self.flags) & flags == flags
    }

    /// Add an answer to `out`, for the socket with this number.
    fn answer(self, out: &mut Vec<u8>, port: u32, kind: u32, flags: u32, body: &[u8]) {
        let len = HEADER.saturating_add(body.len()) as u32;
        out.extend_from_slice(&len.to_le_bytes());
        out.extend_from_slice(&(kind as u16).to_le_bytes());
        out.extend_from_slice(&(flags as u16).to_le_bytes());
        out.extend_from_slice(&self.number.to_le_bytes());
        out.extend_from_slice(&port.to_le_bytes());
        out.extend_from_slice(body);
        pad(out);
    }

    /// What Linux tells about this request, whose bytes are `whole`: the messages, whether they are a list, or an error.
    fn ask(self, host: &mut impl Host, whole: &[u8]) -> Result<Vec<(u32, Vec<u8>)>, Errno> {
        // New, delete, get, set, again and again.
        if self.kind & 3 != 2 {
            return Err(Errno::EPERM);
        }
        let body = whole.get(HEADER..).unwrap_or_default();
        let family = body.first().copied().unwrap_or_default();
        let list = self.has(netlink::NLM_F_DUMP);
        match u32::from(self.kind) {
            GET_LINK if list => {
                let links = cards(host).into_iter().map(|card| (NEW_LINK, card.link()));
                Ok(links.collect())
            }
            GET_LINK => {
                let (index, name) = one_link(body).ok_or(Errno::EINVAL)?;
                let card = cards(host).into_iter().find(|card| {
                    if index == 0 {
                        card.name.as_bytes() == name
                    } else {
                        card.index == index
                    }
                });
                let card = card.ok_or(Errno::ENODEV)?;
                Ok(alloc::vec![(NEW_LINK, card.link())])
            }
            GET_ADDRESS if list => {
                let wanted = matches!(u32::from(family), net::AF_UNSPEC | net::AF_INET);
                let cards = cards(host).into_iter().filter(|_| wanted);
                Ok(cards
                    .filter_map(|card| Some((NEW_ADDRESS, card.address()?)))
                    .collect())
            }
            _ => Err(Errno::EOPNOTSUPP),
        }
    }
}

const NEW_LINK: u32 = netlink::RTM_NEWLINK as u32;
const GET_LINK: u32 = netlink::RTM_GETLINK as u32;
const NEW_ADDRESS: u32 = netlink::RTM_NEWADDR as u32;
const GET_ADDRESS: u32 = netlink::RTM_GETADDR as u32;

/// Which interface a request is about: `struct ifinfomsg`, and a name if the number there is 0.
fn one_link(body: &[u8]) -> Option<(u32, &[u8])> {
    let (head, mut rest) = body.split_first_chunk::<16>()?;
    let [_, _, _, _, a, b, c, d, ..] = *head;
    let index = u32::from_le_bytes([a, b, c, d]);
    if index != 0 {
        return Some((index, &[]));
    }
    loop {
        let [a, b, c, d] = *rest.first_chunk::<4>()?;
        let len = usize::from(u16::from_le_bytes([a, b]));
        let data = rest.get(4..len)?;
        if u32::from(u16::from_le_bytes([c, d])) == netlink::IFLA_IFNAME as u32 {
            let end = data.iter().position(|byte| *byte == 0);
            return Some((0, data.get(..end.unwrap_or(data.len()))?));
        }
        rest = rest.get(len.next_multiple_of(4)..)?;
    }
}

/// The messages for all requests in `data`, in the parts that arrive one by one.
fn answers(host: &mut impl Host, mut data: &[u8], port: u32) -> Vec<Vec<u8>> {
    let mut out = Vec::new();
    while let Some(request) = Request::take(data) {
        let len = request.len as usize;
        let Some(whole) = data.get(..len).filter(|_| len >= HEADER) else {
            break;
        };
        data = data.get(len.next_multiple_of(4)..).unwrap_or_default();
        if !request.has(netlink::NLM_F_REQUEST) || u32::from(request.kind) < netlink::NLMSG_MIN_TYPE
        {
            continue;
        }
        let list = request.has(netlink::NLM_F_DUMP);
        let error = match request.ask(host, whole) {
            Ok(found) => {
                let mut part = Vec::new();
                let flags = if list { netlink::NLM_F_MULTI } else { 0 };
                for (kind, body) in found {
                    request.answer(&mut part, port, kind, flags, &body);
                }
                if !part.is_empty() {
                    out.push(part);
                }
                if list {
                    let mut end = Vec::new();
                    let done = netlink::NLMSG_DONE;
                    request.answer(&mut end, port, done, flags, &[0; 4]);
                    out.push(end);
                    continue;
                }
                None
            }
            Err(e) => Some(e),
        };
        if error.is_none() && !request.has(netlink::NLM_F_ACK) {
            continue;
        }
        // With what it is about: all of the request, or its header if it went well.
        let code = error.map_or(0, |e| i32::from(e.code()).wrapping_neg());
        let about = if error.is_some() {
            whole
        } else {
            whole.get(..HEADER).unwrap_or_default()
        };
        let flags = if error.is_some() {
            0
        } else {
            netlink::NLM_F_CAPPED
        };
        let body = [&code.to_le_bytes(), about].concat();
        let mut part = Vec::new();
        request.answer(&mut part, port, netlink::NLMSG_ERROR, flags, &body);
        out.push(part);
    }
    out
}

/// `struct sockaddr_nl`.
fn address(port: u32, groups: u32) -> [u8; ADDRESS] {
    let [a, b, c, d] = port.to_le_bytes();
    let [e, f, g, h] = groups.to_le_bytes();
    let [low, high] = (net::AF_NETLINK as u16).to_le_bytes();
    [low, high, 0, 0, a, b, c, d, e, f, g, h]
}

impl Process {
    /// The netlink socket `fd`, if it is one, and its pipe.
    pub(crate) fn netlink(&self, fd: u64) -> Option<(Netlink, Pipe)> {
        let object = &self.files.get(fd).ok()?.object;
        let Object::Socket(socket) = object else {
            return None;
        };
        Some((socket.netlink?, object.pipe(End::Write)?))
    }

    pub(crate) fn new_link(&mut self, host: &mut impl Host, kind: u64, protocol: u64) -> Reply {
        let kind = int(kind);
        let options = kind & (raw::O_NONBLOCK | raw::O_CLOEXEC);
        if kind & !(options | KIND) != 0 {
            return Err(Errno::EINVAL);
        }
        if !matches!(kind & KIND, net::SOCK_RAW | net::SOCK_DGRAM) {
            return Err(Errno::ESOCKTNOSUPPORT);
        }
        if int(protocol) != netlink::NETLINK_ROUTE {
            return Err(Errno::EPROTONOSUPPORT);
        }
        let pipe = host.pipes().create(Flow::Datagrams)?;
        let socket = Socket {
            connection: Some(Connection {
                receive: pipe,
                send: pipe,
                peer: Peer {
                    name: Arc::default(),
                    program: 0,
                },
            }),
            flow: Flow::Datagrams,
            netlink: Some(Netlink {
                raw: kind & KIND == net::SOCK_RAW,
                ..Netlink::default()
            }),
            ..Socket::default()
        };
        self.open_socket(host, socket, options)
    }

    fn read_link_address(
        &self,
        host: &mut impl Host,
        addr: u64,
        len: u64,
    ) -> Result<[u32; 2], Errno> {
        if (int(len) as usize) < ADDRESS {
            return Err(Errno::EINVAL);
        }
        let [low, high, _, _, a, b, c, d, e, f, g, h] = self.get::<ADDRESS>(host, addr)?;
        if u32::from(u16::from_le_bytes([low, high])) != net::AF_NETLINK {
            return Err(Errno::EINVAL);
        }
        Ok([[a, b, c, d], [e, f, g, h]].map(u32::from_le_bytes))
    }

    fn change_link(&mut self, fd: u64, change: impl FnOnce(&mut Netlink)) -> Result<(), Errno> {
        if let Object::Socket(socket) = &mut self.files.get_mut(fd)?.object {
            socket.netlink.as_mut().map(change);
        }
        Ok(())
    }

    /// The number of the socket. As on Linux, the first one of a program has the program's.
    fn link_port(&mut self, fd: u64) -> Result<u32, Errno> {
        let (link, pipe) = self.netlink(fd).ok_or(Errno::ENOTSOCK)?;
        if link.port != 0 {
            return Ok(link.port);
        }
        let own = self.shown(self.config.pid);
        let port = if self.files.has_netlink(own) {
            // Those are negative.
            (pipe as u32 & 0x3FFF_FFFF) | 0x8000_0000
        } else {
            own
        };
        self.change_link(fd, |link| link.port = port)?;
        Ok(port)
    }

    pub(crate) fn bind_link(
        &mut self,
        host: &mut impl Host,
        fd: u64,
        addr: u64,
        len: u64,
    ) -> Reply {
        let [port, groups] = self.read_link_address(host, addr, len)?;
        let (link, _) = self.netlink(fd).ok_or(Errno::ENOTSOCK)?;
        if link.port != 0 && port != link.port {
            return Err(Errno::EINVAL);
        }
        if port == 0 {
            self.link_port(fd)?;
        } else if link.port == 0 && self.files.has_netlink(port) {
            return Err(Errno::EADDRINUSE);
        }
        self.change_link(fd, |link| {
            link.groups = groups;
            if port != 0 {
                link.port = port;
            }
        })?;
        Ok(0)
    }

    /// Whom a request goes to: only the system answers.
    pub(crate) fn check_link(&self, host: &mut impl Host, addr: u64, len: u64) -> Reply {
        match self.read_link_address(host, addr, len)? {
            [0, 0] => Ok(0),
            [0, _] => Err(Errno::EPERM),
            _ => Err(Errno::ECONNREFUSED),
        }
    }

    /// Answer the requests in one message, at once.
    pub(crate) fn ask_link(&mut self, host: &mut impl Host, fd: u64, parts: &[[u64; 2]]) -> Reply {
        let mut data = Vec::new();
        for [addr, len] in parts {
            let from = data.len();
            let to = usize::try_from(*len)
                .ok()
                .and_then(|len| from.checked_add(len));
            let to = to.filter(|to| *to <= MAX_REQUEST).ok_or(Errno::EMSGSIZE)?;
            data.resize(to, 0);
            let part = data.get_mut(from..).unwrap_or_default();
            self.memory.read(host, *addr, part)?;
        }
        let port = self.link_port(fd)?;
        let (_, pipe) = self.netlink(fd).ok_or(Errno::ENOTSOCK)?;
        for answer in answers(host, &data, port) {
            // As Linux when a program does not read its answers.
            if host
                .pipes()
                .write(pipe, &answer, &mut Vec::new())?
                .is_none()
            {
                return Err(Errno::ENOBUFS);
            }
        }
        Ok(data.len() as u64)
    }

    /// Where a message came from, for `recvfrom` and `recvmsg`: the system.
    pub(crate) fn link_source(
        &mut self,
        host: &mut impl Host,
        addr: u64,
        room: u32,
    ) -> Result<u32, Errno> {
        let from = address(0, 0);
        let part = from.get(..from.len().min(room as usize));
        self.memory.write(host, addr, part.unwrap_or_default())?;
        Ok(ADDRESS as u32)
    }

    /// `getsockname`, and `getpeername`, which is always the system.
    pub(crate) fn link_name(&self, link: Netlink, peer: bool) -> [u8; ADDRESS] {
        if peer {
            address(0, 0)
        } else {
            address(link.port, link.groups)
        }
    }

    /// `None` if the option is one that all sockets have.
    pub(crate) fn link_option(
        &mut self,
        host: &mut impl Host,
        fd: u64,
        [level, option]: [u32; 2],
        addr: u64,
        len: u64,
    ) -> Option<Reply> {
        self.netlink(fd)?;
        if level != SOL_NETLINK {
            return (option == net::SO_PASSCRED).then_some(Err(Errno::ENOPROTOOPT));
        }
        if int(len) < 4 {
            return Some(Err(Errno::EINVAL));
        }
        let value = match self.get(host, addr) {
            Ok(value) => u32::from_le_bytes(value),
            Err(e) => return Some(Err(e)),
        };
        let group = || match value {
            0 | 65.. => Err(Errno::EINVAL),
            group => Ok(1u32.checked_shl(group.saturating_sub(1)).unwrap_or(0)),
        };
        let change = |link: &mut Netlink, bits: u32, on: bool| {
            link.groups = if on {
                link.groups | bits
            } else {
                link.groups & !bits
            };
        };
        let joins = option == netlink::NETLINK_ADD_MEMBERSHIP;
        Some(match option {
            netlink::NETLINK_ADD_MEMBERSHIP | netlink::NETLINK_DROP_MEMBERSHIP => group()
                .and_then(|bits| self.change_link(fd, |link| change(link, bits, joins)))
                .map(|()| 0),
            netlink::NETLINK_NO_ENOBUFS | netlink::NETLINK_BROADCAST_ERROR => Ok(0),
            // As an older Linux: programs then do without.
            _ => Err(Errno::ENOPROTOOPT),
        })
    }

    /// The requests of `ioctl` that ask about interfaces, on any socket for the network.
    pub(crate) fn interface_ioctl(
        &mut self,
        host: &mut impl Host,
        request: u32,
        arg: u64,
    ) -> Reply {
        let cards = cards(host);
        if request == ioctl::SIOCGIFCONF {
            return self.list_interfaces(host, &cards, arg);
        }
        let asked = self.get::<IFREQ>(host, arg)?;
        let (name, value) = asked.split_first_chunk::<NAME>().ok_or(Errno::EFAULT)?;
        let card = if request == ioctl::SIOCGIFNAME {
            let index = value.first_chunk().map(|index| u32::from_le_bytes(*index));
            cards.iter().find(|card| Some(card.index) == index)
        } else {
            let end = name.iter().position(|byte| *byte == 0).unwrap_or(NAME);
            let name = name.get(..end);
            cards.iter().find(|card| Some(card.name.as_bytes()) == name)
        };
        let card = card.ok_or(Errno::ENODEV)?;
        let has = || card.address.ok_or(Errno::EADDRNOTAVAIL);
        let inet = |address: [u8; 4]| {
            let family = (net::AF_INET as u16).to_le_bytes();
            [family.as_slice(), &[0; 2], &address, &[0; 8]].concat()
        };
        let value = match request {
            ioctl::SIOCGIFNAME => {
                let mut name = [0; NAME];
                name.iter_mut()
                    .zip(card.name.bytes())
                    .for_each(|(to, byte)| *to = byte);
                self.memory.write(host, arg, &name)?;
                return Ok(0);
            }
            ioctl::SIOCGIFINDEX => card.index.to_le_bytes().to_vec(),
            // The field is 16 bits wide.
            ioctl::SIOCGIFFLAGS => (card.flags as u16).to_le_bytes().to_vec(),
            ioctl::SIOCGIFMTU => card.mtu.to_le_bytes().to_vec(),
            ioctl::SIOCGIFHWADDR => {
                let kind = (card.kind as u16).to_le_bytes();
                [kind.as_slice(), &[0; 14]].concat()
            }
            ioctl::SIOCGIFADDR => inet(has()?.address),
            ioctl::SIOCGIFNETMASK => inet(has()?.mask().to_be_bytes()),
            ioctl::SIOCGIFBRDADDR => inet(has()?.broadcast()),
            _ => return Err(Errno::ENOTTY),
        };
        self.memory
            .write(host, arg.saturating_add(NAME as u64), &value)?;
        Ok(0)
    }

    /// `SIOCGIFCONF`, with a `struct ifconf`: those with an address, as many as there is room for.
    fn list_interfaces(&mut self, host: &mut impl Host, cards: &[Card], arg: u64) -> Reply {
        let [room, to] = crate::layout::words(&self.get::<16>(host, arg)?).ok_or(Errno::EFAULT)?;
        let mut list = Vec::new();
        for card in cards {
            let Some(own) = card.address else { continue };
            let mut entry = [0; IFREQ];
            let family = (net::AF_INET as u16).to_le_bytes();
            let fields = [
                (0, card.name.as_bytes()),
                (NAME, &family),
                (20, &own.address),
            ];
            for (at, bytes) in fields {
                let place = entry.iter_mut().skip(at);
                place.zip(bytes).for_each(|(to, byte)| *to = *byte);
            }
            list.extend_from_slice(&entry);
        }
        let used = if to == 0 {
            list.len()
        } else {
            let fits = list.len().min(room as u32 as usize);
            fits.saturating_sub(fits % IFREQ)
        };
        if to != 0 {
            self.memory
                .write(host, to, list.get(..used).unwrap_or_default())?;
        }
        self.memory.write(host, arg, &(used as u32).to_le_bytes())?;
        Ok(0)
    }
}

/// Whether [`Process::interface_ioctl`] knows this request.
pub(crate) fn asks_for_interface(request: u32) -> bool {
    matches!(
        request,
        ioctl::SIOCGIFCONF
            | ioctl::SIOCGIFNAME
            | ioctl::SIOCGIFINDEX
            | ioctl::SIOCGIFFLAGS
            | ioctl::SIOCGIFMTU
            | ioctl::SIOCGIFHWADDR
            | ioctl::SIOCGIFADDR
            | ioctl::SIOCGIFNETMASK
            | ioctl::SIOCGIFBRDADDR
    )
}
