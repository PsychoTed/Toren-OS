// SPDX-License-Identifier: MIT OR Apache-2.0
//! Against a server with other cryptography: AWS-LC, in rustls as well. The certificates are from
//! `tests/certificates/make.sh`.

use super::*;
use proptest::prelude::*;
use rustls::crypto::{CryptoProvider, SupportedKxGroup, aws_lc_rs};
use rustls::pki_types::PrivateKeyDer;
use rustls::{ServerConfig, ServerConnection, SupportedProtocolVersion, version};
use std::io::{Read, Write};

macro_rules! fixture {
    ($name:literal) => {
        include_bytes!(concat!("../tests/certificates/", $name)).as_slice()
    };
}

const AUTHORITIES: [&[u8]; 2] = [
    fixture!("authority-p384.der"),
    fixture!("authority-rsa.der"),
];
const P256: [&[u8]; 2] = [fixture!("p256.der"), fixture!("p256.key")];
const P384: [&[u8]; 2] = [fixture!("p384.der"), fixture!("p384.key")];
const RSA: [&[u8]; 2] = [fixture!("rsa.der"), fixture!("rsa.key")];
const NAME: &str = "server.test";
/// In December 2026.
const NOW: u64 = 1_798_000_000;
const TLS13: &SupportedProtocolVersion = &version::TLS13;

fn server_with(
    [certificate, key]: [&[u8]; 2],
    versions: &[&'static SupportedProtocolVersion],
    change: impl FnOnce(&mut CryptoProvider),
) -> ServerConnection {
    let mut provider = aws_lc_rs::default_provider();
    change(&mut provider);
    let chain = vec![CertificateDer::from(certificate.to_vec())];
    let key = PrivateKeyDer::try_from(key.to_vec()).unwrap();
    let config = ServerConfig::builder_with_provider(Arc::new(provider))
        .with_protocol_versions(versions)
        .unwrap()
        .with_no_client_auth()
        .with_single_cert(chain, key)
        .unwrap();
    ServerConnection::new(Arc::new(config)).unwrap()
}

fn server(identity: [&[u8]; 2]) -> ServerConnection {
    server_with(identity, &[TLS13], |_| {})
}

fn groups(server: &mut CryptoProvider, groups: &[&'static dyn SupportedKxGroup]) {
    server.kx_groups = groups.to_vec();
}

fn client() -> Connection {
    Connection::new(NAME, NOW, &AUTHORITIES).unwrap()
}

/// Carries bytes, `piece` at a time, until neither has more to say. Returns what the server read.
fn carry(
    client: &mut Connection,
    server: &mut ServerConnection,
    piece: usize,
) -> Result<Vec<u8>, Error> {
    let mut read = Vec::new();
    loop {
        let mut quiet = true;
        while !client.to_send().is_empty() {
            quiet = false;
            let count = client.to_send().len().min(piece);
            let taken = server.read_tls(&mut &client.to_send()[..count]).unwrap();
            client.sent(taken);
            // What it does not like, it tells the client.
            if server.process_new_packets().is_ok() {
                let _ = server.reader().read_to_end(&mut read);
            }
        }
        let mut out = Vec::new();
        while server.wants_write() {
            server.write_tls(&mut out).unwrap();
        }
        for part in out.chunks(piece) {
            quiet = false;
            client.came(part)?;
        }
        if quiet {
            return Ok(read);
        }
    }
}

/// A question and its answer. The client's connection afterwards.
fn talk(mut server: ServerConnection, piece: usize) -> Result<Connection, Error> {
    let mut client = client();
    client.write(b"question").unwrap();
    assert!(!client.is_ready());
    assert_eq!(carry(&mut client, &mut server, piece)?, b"question");
    assert!(client.is_ready() && !client.is_done());
    server.writer().write_all(b"answer").unwrap();
    server.send_close_notify();
    carry(&mut client, &mut server, piece)?;
    assert_eq!(client.take(), b"answer");
    assert!(client.is_done());
    Ok(client)
}

#[test]
fn a_question_and_its_answer_in_any_pieces() {
    for piece in [1, 2, 7, 100, 1024, 100_000] {
        assert!(talk(server(P256), piece).unwrap().is_post_quantum());
    }
}

#[test]
fn every_kind_of_certificate() {
    for identity in [P256, P384, RSA] {
        talk(server(identity), 1000).unwrap();
    }
}

#[test]
fn a_short_rsa_key_proves_nothing() {
    use rustls::pki_types::alg_id::RSA_PKCS1_SHA256;
    let all = crate::signatures::ALL.all.iter();
    let mut check = all.filter(|check| check.signature_alg_id() == RSA_PKCS1_SHA256);
    let check = check.next().unwrap();
    let (key, signature) = (fixture!("rsa-2048.public"), fixture!("rsa-2048.signature"));
    assert!(check.verify_signature(key, b"message", signature).is_ok());
    assert!(check.verify_signature(key, b"another", signature).is_err());
    let (key, signature) = (fixture!("rsa-1024.public"), fixture!("rsa-1024.signature"));
    assert!(check.verify_signature(key, b"message", signature).is_err());
}

#[test]
fn every_way_to_agree() {
    use aws_lc_rs::cipher_suite::*;
    use aws_lc_rs::kx_group::*;
    for (theirs, is_post_quantum) in [
        (&[X25519MLKEM768, X25519][..], true),
        (&[X25519MLKEM768], true),
        (&[X25519, SECP256R1], false),
    ] {
        for suite in [TLS13_AES_256_GCM_SHA384, TLS13_AES_128_GCM_SHA256] {
            let server = server_with(P256, &[TLS13], |provider| {
                groups(provider, theirs);
                provider.cipher_suites = vec![suite];
            });
            let client = talk(server, 1000).unwrap();
            assert_eq!(client.is_post_quantum(), is_post_quantum);
        }
    }
    let nothing = server_with(P256, &[TLS13], |provider| groups(provider, &[SECP256R1]));
    assert_eq!(talk(nothing, 1000).err(), Some(Error::Incompatible));
    let old = server_with(P256, &[&version::TLS12], |_| {});
    assert_eq!(talk(old, 1000).err(), Some(Error::Incompatible));
}

#[test]
fn a_server_has_to_prove_its_name() {
    let refused = |host, time, trusted: &[&[u8]]| {
        let mut client = Connection::new(host, time, trusted).unwrap();
        client.write(b"secret").unwrap();
        let mut server = server(P256);
        let error = carry(&mut client, &mut server, 1000).err();
        assert!(error.is_none() || !client.is_ready());
        // It says so, once, and stays with it.
        assert_eq!(client.to_send().is_empty(), error.is_none());
        assert_eq!(client.came(b"").err(), error);
        error
    };
    assert_eq!(refused(NAME, NOW, &AUTHORITIES), None);
    assert_eq!(refused("192.0.2.7", NOW, &AUTHORITIES), None);
    assert_eq!(refused(NAME, NOW, &[]), Some(Error::Untrusted));
    assert_eq!(
        refused(NAME, NOW, &AUTHORITIES[1..]),
        Some(Error::Untrusted)
    );
    for other in ["other.test", "www.server.test", "192.0.2.8"] {
        assert_eq!(refused(other, NOW, &AUTHORITIES), Some(Error::OtherName));
    }
    for time in [0, 1_700_000_000, 5_000_000_000] {
        assert_eq!(refused(NAME, time, &AUTHORITIES), Some(Error::Time));
    }
    for bad in ["", "a b", "server.test/x"] {
        assert_eq!(Connection::new(bad, NOW, &[]).err(), Some(Error::Name));
    }
    assert_eq!(
        Connection::new(NAME, NOW, &[b"no certificate"]).err(),
        Some(Error::Certificate)
    );
}

#[test]
fn much_data_both_ways() {
    let data: Vec<u8> = (0..300_000u32).map(|i| (i / 7) as u8).collect();
    let (mut client, mut server) = (client(), server(P256));
    server.set_buffer_limit(None);
    client.write(&data).unwrap();
    assert_eq!(carry(&mut client, &mut server, 1024).unwrap(), data);
    server.writer().write_all(&data).unwrap();
    carry(&mut client, &mut server, 1024).unwrap();
    assert_eq!(client.take(), data);
    assert!(!client.is_done());
}

#[test]
fn nothing_that_was_changed_on_the_way_gets_through() {
    let (mut client, mut server) = (client(), server(P256));
    carry(&mut client, &mut server, 1000).unwrap();
    server.writer().write_all(b"answer").unwrap();
    let mut out = Vec::new();
    server.write_tls(&mut out).unwrap();
    // Behind the header, whose length would only make it wait for more.
    *out.last_mut().unwrap() ^= 1;
    assert_eq!(client.came(&out), Err(Error::Broken));
    assert_eq!(client.take(), b"");
}

proptest! {
    #[test]
    fn any_answer_is_taken_without_a_crash(
        bytes in proptest::collection::vec(any::<u8>(), 0..300),
        at in 0..4000usize,
        change in 1..=255u8,
    ) {
        let _ = client().came(&bytes);

        // One changed byte in what a real server says first.
        let (mut client, mut server) = (client(), server(P256));
        server.read_tls(&mut client.to_send()).unwrap();
        server.process_new_packets().unwrap();
        let mut out = Vec::new();
        while server.wants_write() {
            server.write_tls(&mut out).unwrap();
        }
        let at = at % out.len();
        out[at] ^= change;
        let _ = client.came(&out);
        prop_assert_eq!(client.take(), b"");
    }
}
