// SPDX-License-Identifier: MIT OR Apache-2.0

//! What the library needs from the host for the network. The host decides whom a program may reach.

use crate::Errno;

/// The host's name for a socket. Never used again for another one.
pub type NetSocket = u64;
/// Its name for one on its way to another program. Never used again either, and the same for all programs.
pub type SentSocket = u64;

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Transport {
    Tcp,
    Udp,
}

/// An IPv4 address and a port.
#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub struct Remote {
    pub address: [u8; 4],
    pub port: u16,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum NetError {
    /// Nothing there yet, no room yet, or not connected yet.
    Wait,
    /// Too many sockets.
    Busy,
    /// The program has not been given the right to reach that address.
    Denied,
    Offline,
    /// Not an address that a program can reach.
    Address,
    NotConnected,
    Refused,
    Reset,
    TimedOut,
    TooLong,
    /// Another socket listens on that port.
    InUse,
    /// This process was copied from the one with the socket, and did not get it.
    Elsewhere,
    Invalid,
}

impl From<NetError> for Errno {
    fn from(e: NetError) -> Self {
        match e {
            NetError::Wait => Errno::EAGAIN,
            NetError::Busy => Errno::ENOBUFS,
            NetError::Denied => Errno::EACCES,
            NetError::Offline | NetError::Address => Errno::ENETUNREACH,
            NetError::NotConnected => Errno::ENOTCONN,
            NetError::Refused => Errno::ECONNREFUSED,
            NetError::Reset => Errno::ECONNRESET,
            NetError::TimedOut => Errno::ETIMEDOUT,
            NetError::TooLong => Errno::EMSGSIZE,
            NetError::InUse => Errno::EADDRINUSE,
            NetError::Elsewhere => Errno::EOPNOTSUPP,
            NetError::Invalid => Errno::EINVAL,
        }
    }
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Phase {
    Unconnected,
    Connecting,
    /// Always, for UDP.
    Connected,
    /// Others can connect. It receives connections, by [`Network::accept`], and `waiting` counts them.
    Listening,
    /// And why, unless both sides were done.
    Ended(Option<NetError>),
}

/// The state of a socket, with the counts of its changes in the same answer: whoever waits for another
/// count after that misses nothing.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct NetState {
    pub phase: Phase,
    /// Receiving, or sending, would not answer [`NetError::Wait`].
    pub can_receive: bool,
    pub can_send: bool,
    /// Bytes that are there. UDP: in the next datagram.
    pub waiting: u32,
    /// Counts what comes, and what makes room to send. The end counts for both.
    pub changes: [u32; 2],
}

/// The machine's own address in its network, and how many bits of it all machines there have in common.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct Interface {
    pub address: [u8; 4],
    pub prefix: u8,
    /// The way to all other networks. 0.0.0.0: there is none.
    pub router: [u8; 4],
}

/// Sockets for TCP and UDP. No function waits.
pub trait Network {
    /// `None` while the machine has no address.
    fn interface(&mut self) -> Option<Interface>;
    fn open(&mut self, transport: Transport) -> Result<NetSocket, NetError>;
    fn hold(&mut self, socket: NetSocket);
    /// The last one ends the socket. What was sent still goes out.
    fn release(&mut self, socket: NetSocket);
    /// Give a TCP socket an address in 127.0.0.0/8, with any free port if that is 0. Only this program and those that it
    /// started can connect to it then.
    fn bind(&mut self, socket: NetSocket, to: Remote) -> Result<(), NetError>;
    /// Begin to connect a TCP socket. [`Network::state`] tells how it goes. For UDP only [`Network::addresses`] tells `to` from
    /// now on, for all who share the socket.
    fn connect(&mut self, socket: NetSocket, to: Remote) -> Result<(), NetError>;
    /// Let others connect to this port of the machine, or to a free one if it is 0. After [`Network::bind`] it has one, and
    /// `port` is 0. At most `backlog` wait.
    fn listen(&mut self, socket: NetSocket, port: u16, backlog: u16) -> Result<(), NetError>;
    /// The connection that has waited longest, held once, and who made it.
    fn accept(&mut self, socket: NetSocket) -> Result<(NetSocket, Remote), NetError>;
    /// How many bytes were taken, as many as there is room for, and at least one. `to` is for UDP, where all of them are one datagram.
    fn send(
        &mut self,
        socket: NetSocket,
        to: Option<Remote>,
        data: &[u8],
    ) -> Result<usize, NetError>;
    /// How many bytes came, as many as are there: none after the other side has said that it is done. For UDP one datagram, and
    /// who sent it; what does not fit is lost. With `peek` the bytes stay there.
    fn receive(
        &mut self,
        socket: NetSocket,
        buf: &mut [u8],
        peek: bool,
    ) -> Result<(usize, Remote), NetError>;
    /// Nothing more will be sent over this TCP connection.
    fn finish(&mut self, socket: NetSocket) -> Result<(), NetError>;
    /// Send small pieces of a TCP connection at once, also while the other side has not answered to the one before.
    fn set_no_delay(&mut self, socket: NetSocket, on: bool) -> Result<(), NetError>;
    fn state(&mut self, socket: NetSocket) -> NetState;
    /// The socket's own address and the other side's, zeros as long as it has none.
    fn addresses(&mut self, socket: NetSocket) -> [Remote; 2];
}
