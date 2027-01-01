// SPDX-License-Identifier: MIT OR Apache-2.0
//! Connections to web servers, encrypted or not, for programs with a heap. The caller needs about 100 KiB of stack for
//! the encrypted ones.
#![cfg_attr(not(test), no_std)]
#![forbid(unsafe_code)]

extern crate alloc;

mod response;

pub use response::{Response, Server, get, get_moved};

use alloc::boxed::Box;
use alloc::vec;
use alloc::vec::Vec;
use libtoren::wire::{HEADER_SIZE, MAX_MESSAGE};
use libtoren::{
    Deadline, Endpoint, Notification, OwnedHandle, clock_get, flags, rights, unix_time_ns,
};
use toren_net::protocol as np;
use toren_net::web::Page;
use toren_net::{BROKEN, SECOND, Socket, address_of, why};
use toren_tls::{Connection, Error as Tls};

/// How long a server may say nothing.
const SILENCE_NS: u64 = 30 * SECOND;
const NEWS: u64 = 1;
/// After so many bytes it is a large file, and what comes is left to gather for a moment before it is fetched: waking up for every
/// packet costs more than the packet (DOS-365). The network service has room for 128 KiB, and at 100 Mbit/s this is 25 KiB.
const LARGE: usize = 256 * 1024;
const GATHER_NS: u64 = 2_000_000;

#[cfg(feature = "test-authority")]
const TRUSTED: &[&[u8]] = &[include_bytes!(
    "../../toren-tls/tests/certificates/authority-p384.der"
)];
#[cfg(not(feature = "test-authority"))]
const TRUSTED: &[&[u8]] = &[];

/// A connection to a server. Its functions wait. Errors are the network protocol's codes, or from [`why`].
pub struct Stream {
    socket: Socket,
    news: OwnedHandle,
    /// Nobody rings it.
    pause: OwnedHandle,
    tls: Option<Box<Connection>>,
    /// Bytes that came since the last were sent.
    came: usize,
    /// The last answer had everything that there was.
    is_empty: bool,
}

fn code(error: Tls) -> u32 {
    match error {
        Tls::Name => np::ERR_ADDRESS,
        Tls::Untrusted => why::UNTRUSTED,
        Tls::OtherName => why::OTHER_NAME,
        Tls::Time => why::TIME,
        Tls::Certificate => why::CERTIFICATE,
        Tls::Incompatible => why::INCOMPATIBLE,
        Tls::Broken => why::BROKEN,
        Tls::Internal => why::INTERNAL,
    }
}

impl Stream {
    /// Connects to the server of `page`, over `service`, the program's network capability.
    pub fn open(service: Endpoint, page: &Page<'_>) -> Result<Self, u32> {
        let tls = if page.is_secure {
            let now = unix_time_ns().map_err(|_| why::TIME)? / SECOND;
            let tls = Connection::new(page.host, now, TRUSTED).map_err(code)?;
            Some(Box::new(tls))
        } else {
            None
        };
        let address = address_of(service, page.host)?;
        let socket = Socket::open(service, np::TCP)?;
        let news = Notification::create().map_err(|_| BROKEN)?;
        let bell = news.handle().derive(rights::SEND, flags::TRANSFERABLE);
        let bell = bell.map_err(|_| BROKEN)?;
        socket.ask(np::WATCH, &NEWS.to_le_bytes(), Some(bell), &mut [])?;
        let remote = np::encode_remote(address, page.port);
        socket.ask(np::CONNECT, &remote, None, &mut [])?;
        let pause = Notification::create().map_err(|_| BROKEN)?;
        Ok(Self {
            socket,
            news,
            pause,
            tls,
            came: 0,
            is_empty: true,
        })
    }

    /// Sends all of `data`. An encrypted connection first waits until the server has proved its name.
    pub fn send(&mut self, data: &[u8]) -> Result<(), u32> {
        self.came = 0;
        let Some(tls) = &mut self.tls else {
            return self.send_plain(data);
        };
        tls.write(data).map_err(code)?;
        self.flush()?;
        while self.tls.as_ref().is_some_and(|tls| !tls.is_ready()) {
            if !self.more()? {
                return Err(why::CUT);
            }
        }
        Ok(())
    }

    /// What comes next. Empty when the server has said that it is done.
    pub fn receive(&mut self) -> Result<Vec<u8>, u32> {
        if self.tls.is_none() {
            return self.receive_plain();
        }
        loop {
            if let Some(tls) = &mut self.tls {
                let data = tls.take();
                if !data.is_empty() || tls.is_done() {
                    return Ok(data);
                }
            }
            if !self.more()? {
                return Err(why::CUT);
            }
        }
    }

    /// Hands the next bytes from the socket to TLS. `false` at their end.
    fn more(&mut self) -> Result<bool, u32> {
        let bytes = self.receive_plain()?;
        let Some(tls) = &mut self.tls else {
            return Err(BROKEN);
        };
        let result = tls.came(&bytes).map_err(code);
        // The server gets to know what was wrong, if it still listens.
        let sent = self.flush();
        result?;
        sent?;
        Ok(!bytes.is_empty())
    }

    /// Sends what TLS has for the server.
    fn flush(&mut self) -> Result<(), u32> {
        while let Some(tls) = &mut self.tls
            && !tls.to_send().is_empty()
        {
            let (socket, news) = (&self.socket, &self.news);
            let count = wait(news, || socket.send(tls.to_send()))?;
            tls.sent(count);
        }
        Ok(())
    }

    fn send_plain(&self, mut data: &[u8]) -> Result<(), u32> {
        while !data.is_empty() {
            let count = wait(&self.news, || self.socket.send(data))?;
            data = data.get(count..).ok_or(BROKEN)?;
        }
        Ok(())
    }

    fn receive_plain(&mut self) -> Result<Vec<u8>, u32> {
        if self.is_empty && self.came >= LARGE {
            let until = clock_get().map_err(|_| BROKEN)?.saturating_add(GATHER_NS);
            let _ = Notification(self.pause.handle()).wait(Deadline::At(until));
        }
        let mut buffer = vec![0; MAX_MESSAGE];
        let mut bytes = vec![0; MAX_MESSAGE - HEADER_SIZE];
        let count = wait(&self.news, || self.socket.receive(&mut bytes, &mut buffer))?;
        self.is_empty = count < bytes.len();
        self.came = self.came.saturating_add(count);
        bytes.truncate(count);
        Ok(bytes)
    }
}

/// Tries again every time that the socket has something new, until it is not `ERR_WAIT`, or the server has been silent
/// for too long.
fn wait(news: &OwnedHandle, mut attempt: impl FnMut() -> Result<usize, u32>) -> Result<usize, u32> {
    let end = clock_get().map_err(|_| BROKEN)?.saturating_add(SILENCE_NS);
    loop {
        match attempt() {
            Err(np::ERR_WAIT) => {}
            result => return result,
        }
        if clock_get().map_err(|_| BROKEN)? >= end {
            return Err(np::ERR_TIMEOUT);
        }
        let _ = Notification(news.handle()).wait(Deadline::At(end));
    }
}
