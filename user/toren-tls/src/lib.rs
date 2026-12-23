// SPDX-License-Identifier: MIT OR Apache-2.0
//! TLS 1.3 for programs (ADR-0059): an encrypted connection to a server that has proved its name.
//! The protocol is rustls's, and [`provider`] puts the cryptography together. This crate moves no
//! bytes itself: the program carries them between [`Connection`] and its socket.
#![cfg_attr(not(test), no_std)]
#![forbid(unsafe_code)]

extern crate alloc;

mod provider;
mod signatures;
#[cfg(test)]
mod tests;

use alloc::string::ToString;
use alloc::sync::Arc;
use alloc::vec::Vec;
use core::time::Duration;
use rustls::client::{Resumption, UnbufferedClientConnection};
use rustls::pki_types::{CertificateDer, ServerName, UnixTime};
use rustls::time_provider::TimeProvider;
use rustls::unbuffered::{
    ConnectionState, EncodeError, EncryptError, InsufficientSizeError, UnbufferedStatus,
};
use rustls::{AlertDescription, CertificateError, ClientConfig, NamedGroup, RootCertStore};

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Error {
    /// Not a name or address that a certificate can be for.
    Name,
    /// Nobody that Toren trusts vouches for the server.
    Untrusted,
    /// The certificate is for another name.
    OtherName,
    /// The certificate is not valid now: it is too old, or this machine's clock is wrong.
    Time,
    /// Something else is wrong with the certificate.
    Certificate,
    /// The server has no TLS 1.3, or nothing else in common with us.
    Incompatible,
    /// The other side does not follow the protocol, or somebody changed what it sent.
    Broken,
    /// No random numbers or no memory.
    Internal,
}

impl From<rustls::Error> for Error {
    fn from(error: rustls::Error) -> Self {
        use rustls::Error as E;
        match error {
            E::InvalidCertificate(why) => match why {
                CertificateError::UnknownIssuer => Self::Untrusted,
                CertificateError::NotValidForName
                | CertificateError::NotValidForNameContext { .. } => Self::OtherName,
                CertificateError::Expired
                | CertificateError::ExpiredContext { .. }
                | CertificateError::NotValidYet
                | CertificateError::NotValidYetContext { .. } => Self::Time,
                _ => Self::Certificate,
            },
            E::NoCertificatesPresented | E::UnsupportedNameType => Self::Certificate,
            E::PeerIncompatible(_) => Self::Incompatible,
            E::AlertReceived(
                AlertDescription::HandshakeFailure
                | AlertDescription::ProtocolVersion
                | AlertDescription::InsufficientSecurity,
            ) => Self::Incompatible,
            E::FailedToGetCurrentTime | E::FailedToGetRandomBytes | E::General(_) => Self::Internal,
            _ => Self::Broken,
        }
    }
}

/// Whom to trust: the authorities that Mozilla's browsers trust, as this version of Toren has them.
/// `more` are certificates (DER) that the user trusts besides.
fn roots(more: &[&[u8]]) -> Result<RootCertStore, Error> {
    let mut roots = RootCertStore::empty();
    roots.extend(webpki_roots::TLS_SERVER_ROOTS.iter().cloned());
    for der in more {
        let certificate = CertificateDer::from(der.to_vec());
        roots.add(certificate).map_err(|_| Error::Certificate)?;
    }
    Ok(roots)
}

/// A connection does not last long enough for the time to matter again.
#[derive(Debug)]
struct Started(UnixTime);

impl TimeProvider for Started {
    fn current_time(&self) -> Option<UnixTime> {
        Some(self.0)
    }
}

/// The encryption of one connection. In a loop, until [`Connection::is_done`]:
///
/// 1. Send what [`Connection::to_send`] has, and tell how much with [`Connection::sent`].
/// 2. Give what arrives to [`Connection::came`], and take what was in it with [`Connection::take`].
pub struct Connection {
    tls: UnbufferedClientConnection,
    incoming: Vec<u8>,
    outgoing: Vec<u8>,
    /// Written before the other side had proved who it is.
    early: Vec<u8>,
    plain: Vec<u8>,
    is_ready: bool,
    is_done: bool,
    failed: Option<Error>,
}

impl Connection {
    /// To `host`, a name or an address, `unix` seconds after 1970.
    pub fn new(host: &str, unix: u64, trusted: &[&[u8]]) -> Result<Self, Error> {
        let name = ServerName::try_from(host.to_string()).map_err(|_| Error::Name)?;
        let time = Started(UnixTime::since_unix_epoch(Duration::from_secs(unix)));
        let mut config =
            ClientConfig::builder_with_details(Arc::new(provider::provider()), Arc::new(time))
                .with_protocol_versions(&[&rustls::version::TLS13])?
                .with_root_certificates(roots(trusted)?)
                .with_no_client_auth();
        // Nothing that a server could know this program by the next time.
        config.resumption = Resumption::disabled();
        let mut connection = Self {
            tls: UnbufferedClientConnection::new(Arc::new(config), name)?,
            incoming: Vec::new(),
            outgoing: Vec::new(),
            early: Vec::new(),
            plain: Vec::new(),
            is_ready: false,
            is_done: false,
            failed: None,
        };
        connection.work()?;
        Ok(connection)
    }

    /// For the socket.
    pub fn to_send(&self) -> &[u8] {
        &self.outgoing
    }

    /// The socket has taken the first `count` bytes of [`Connection::to_send`].
    pub fn sent(&mut self, count: usize) {
        self.outgoing.drain(..count.min(self.outgoing.len()));
    }

    /// Bytes from the socket. After an error there may still be something to send, which tells the
    /// other side about it.
    pub fn came(&mut self, bytes: &[u8]) -> Result<(), Error> {
        self.incoming.extend_from_slice(bytes);
        self.work()
    }

    /// Encrypt `data`. It waits here until the server has proved who it is.
    pub fn write(&mut self, data: &[u8]) -> Result<(), Error> {
        self.early.extend_from_slice(data);
        self.work()
    }

    /// Everything that has been decrypted so far.
    pub fn take(&mut self) -> Vec<u8> {
        core::mem::take(&mut self.plain)
    }

    /// The server has proved who it is.
    pub fn is_ready(&self) -> bool {
        self.is_ready
    }

    /// The other side has said that nothing more comes. If the socket ends before this, something
    /// may be missing.
    pub fn is_done(&self) -> bool {
        self.is_done
    }

    /// Not even a quantum computer of the future can read what is recorded today.
    pub fn is_post_quantum(&self) -> bool {
        let group = self.tls.negotiated_key_exchange_group();
        group.is_some_and(|group| group.name() == NamedGroup::X25519MLKEM768)
    }

    fn work(&mut self) -> Result<(), Error> {
        if let Some(error) = self.failed {
            return Err(error);
        }
        let result = self.progress();
        if let Err(error) = result {
            self.failed = Some(error);
            // The message about it. No further, because what was wrong would be looked at again.
            while self.tls.wants_write() {
                let status = self.tls.process_tls_records(&mut self.incoming);
                let Ok(ConnectionState::EncodeTlsData(mut data)) = status.state else {
                    break;
                };
                let _ = append(&mut self.outgoing, |room| data.encode(room));
            }
        }
        result
    }

    /// Everything that can be done with the bytes that are here.
    fn progress(&mut self) -> Result<(), Error> {
        loop {
            let UnbufferedStatus { mut discard, state } =
                self.tls.process_tls_records(&mut self.incoming);
            let go_on = match state {
                Ok(ConnectionState::ReadTraffic(mut traffic)) => loop {
                    match traffic.next_record() {
                        Some(Ok(record)) => {
                            discard += record.discard;
                            self.plain.extend_from_slice(record.payload);
                        }
                        Some(Err(error)) => break Err(error.into()),
                        None => break Ok(true),
                    }
                },
                Ok(ConnectionState::EncodeTlsData(mut data)) => {
                    append(&mut self.outgoing, |room| data.encode(room)).map(|()| true)
                }
                // The caller sends everything in the end, in the same order.
                Ok(ConnectionState::TransmitTlsData(data)) => {
                    data.done();
                    Ok(true)
                }
                Ok(ConnectionState::WriteTraffic(mut traffic)) => {
                    self.is_ready = true;
                    let mut result = Ok(false);
                    if !self.early.is_empty() {
                        let data = core::mem::take(&mut self.early);
                        result = append(&mut self.outgoing, |room| traffic.encrypt(&data, room))
                            .map(|()| false);
                    }
                    result
                }
                Ok(ConnectionState::PeerClosed | ConnectionState::Closed) => {
                    self.is_done = true;
                    Ok(false)
                }
                // For more from the other side.
                Ok(ConnectionState::BlockedHandshake) => Ok(false),
                Ok(_) => Err(Error::Internal),
                Err(error) => Err(error.into()),
            };
            self.incoming.drain(..discard.min(self.incoming.len()));
            if !go_on? {
                return Ok(());
            }
        }
    }
}

/// What rustls says when there is not enough room.
trait TooSmall {
    fn required(&self) -> Option<usize>;
}

impl TooSmall for EncodeError {
    fn required(&self) -> Option<usize> {
        match self {
            Self::InsufficientSize(InsufficientSizeError { required_size }) => Some(*required_size),
            Self::AlreadyEncoded => None,
        }
    }
}

impl TooSmall for EncryptError {
    fn required(&self) -> Option<usize> {
        match self {
            Self::InsufficientSize(InsufficientSizeError { required_size }) => Some(*required_size),
            Self::EncryptExhausted => None,
        }
    }
}

/// Adds what `encode` writes to the end of `out`. The first try only asks for the size.
fn append<E: TooSmall>(
    out: &mut Vec<u8>,
    mut encode: impl FnMut(&mut [u8]) -> Result<usize, E>,
) -> Result<(), Error> {
    let start = out.len();
    let written = encode(&mut []).or_else(|error| {
        let size = error.required().ok_or(Error::Internal)?;
        out.resize(start + size, 0);
        encode(&mut out[start..]).map_err(|_| Error::Internal)
    });
    out.truncate(start + *written.as_ref().unwrap_or(&0));
    written.map(|_| ())
}
