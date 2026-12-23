// SPDX-License-Identifier: MIT OR Apache-2.0
//! The cryptography for rustls, put together from the libraries that ADR-0059 chooses for now (#857). No
//! algorithm is written here, and there is only what TLS 1.3 needs.

use crate::signatures;
use aes_gcm::aead::AeadInOut;
use aes_gcm::{Aes128Gcm, Aes256Gcm, Tag};
use alloc::boxed::Box;
use alloc::sync::Arc;
use alloc::vec::Vec;
use core::marker::PhantomData;
use hmac::Mac;
use libcrux_ml_kem::mlkem768;
use rustls::crypto::cipher::{
    AeadKey, InboundOpaqueMessage, InboundPlainMessage, Iv, MessageDecrypter, MessageEncrypter,
    Nonce, OutboundOpaqueMessage, OutboundPlainMessage, PrefixedPayload, Tls13AeadAlgorithm,
    UnsupportedOperationError, make_tls13_aad,
};
use rustls::crypto::tls13::HkdfUsingHmac;
use rustls::crypto::{
    ActiveKeyExchange, CipherSuiteCommon, CryptoProvider, GetRandomFailed, KeyProvider,
    SecureRandom, SharedSecret, SupportedKxGroup, hash, hmac as tls_hmac,
};
use rustls::ffdhe_groups::FfdheGroup;
use rustls::pki_types::PrivateKeyDer;
use rustls::sign::SigningKey;
use rustls::{
    CipherSuite, ConnectionTrafficSecrets, ContentType, Error, NamedGroup, PeerMisbehaved,
    ProtocolVersion, SupportedCipherSuite, Tls13CipherSuite,
};
use sha2::{Digest, Sha256, Sha384};
use zeroize::Zeroizing;

pub fn provider() -> CryptoProvider {
    CryptoProvider {
        cipher_suites: alloc::vec![
            SupportedCipherSuite::Tls13(&AES_256),
            SupportedCipherSuite::Tls13(&AES_128),
        ],
        kx_groups: alloc::vec![&Hybrid, &Classical],
        signature_verification_algorithms: signatures::ALL,
        secure_random: &System,
        key_provider: &System,
    }
}

static AES_256: Tls13CipherSuite = Tls13CipherSuite {
    common: CipherSuiteCommon {
        suite: CipherSuite::TLS13_AES_256_GCM_SHA384,
        hash_provider: &Hash::<Sha384>(PhantomData),
        confidentiality_limit: MOST_RECORDS,
    },
    hkdf_provider: &HkdfUsingHmac(&Hmac::<Sha384>(PhantomData)),
    aead_alg: &Gcm::<Aes256Gcm>(PhantomData),
    quic: None,
};

static AES_128: Tls13CipherSuite = Tls13CipherSuite {
    common: CipherSuiteCommon {
        suite: CipherSuite::TLS13_AES_128_GCM_SHA256,
        hash_provider: &Hash::<Sha256>(PhantomData),
        confidentiality_limit: MOST_RECORDS,
    },
    hkdf_provider: &HkdfUsingHmac(&Hmac::<Sha256>(PhantomData)),
    aead_alg: &Gcm::<Aes128Gcm>(PhantomData),
    quic: None,
};

/// With one key (RFC 8446, 5.5: 2^24.5). rustls takes a new one before that.
const MOST_RECORDS: u64 = 1 << 24;

/// The kernel's generator. As a server, or with a certificate of its own, a program cannot be used.
#[derive(Debug)]
struct System;

fn random(out: &mut [u8]) -> Result<(), GetRandomFailed> {
    #[cfg(target_os = "none")]
    let result = libtoren::random_fill(out).map(|_| ());
    #[cfg(not(target_os = "none"))]
    let result = getrandom::fill(out);
    result.map_err(|_| GetRandomFailed)
}

impl SecureRandom for System {
    fn fill(&self, out: &mut [u8]) -> Result<(), GetRandomFailed> {
        random(out)
    }
}

impl KeyProvider for System {
    fn load_private_key(&self, _: PrivateKeyDer<'static>) -> Result<Arc<dyn SigningKey>, Error> {
        Err(Error::General("no keys of our own".into()))
    }
}

/// The hash functions of the two suites.
trait Algorithm: Digest + Clone + Send + Sync + 'static {
    const NAME: hash::HashAlgorithm;
    type Hmac: Mac + hmac::KeyInit + Clone + Send + Sync + 'static;
}

impl Algorithm for Sha256 {
    const NAME: hash::HashAlgorithm = hash::HashAlgorithm::SHA256;
    type Hmac = hmac::Hmac<Self>;
}

impl Algorithm for Sha384 {
    const NAME: hash::HashAlgorithm = hash::HashAlgorithm::SHA384;
    type Hmac = hmac::Hmac<Self>;
}

struct Hash<A>(PhantomData<A>);
struct Hashing<A>(A);

impl<A: Algorithm> hash::Hash for Hash<A> {
    fn start(&self) -> Box<dyn hash::Context> {
        Box::new(Hashing(A::new()))
    }

    fn hash(&self, data: &[u8]) -> hash::Output {
        hash::Output::new(&A::digest(data))
    }

    fn output_len(&self) -> usize {
        <A as Digest>::output_size()
    }

    fn algorithm(&self) -> hash::HashAlgorithm {
        A::NAME
    }
}

impl<A: Algorithm> hash::Context for Hashing<A> {
    fn fork_finish(&self) -> hash::Output {
        hash::Output::new(&self.0.clone().finalize())
    }

    fn fork(&self) -> Box<dyn hash::Context> {
        Box::new(Self(self.0.clone()))
    }

    fn finish(self: Box<Self>) -> hash::Output {
        hash::Output::new(&self.0.finalize())
    }

    fn update(&mut self, data: &[u8]) {
        self.0.update(data);
    }
}

struct Hmac<A>(PhantomData<A>);
struct HmacKey<A: Algorithm>(A::Hmac);

impl<A: Algorithm> tls_hmac::Hmac for Hmac<A> {
    fn with_key(&self, key: &[u8]) -> Box<dyn tls_hmac::Key> {
        let key = <A::Hmac as hmac::KeyInit>::new_from_slice(key);
        Box::new(HmacKey::<A>(key.expect("HMAC takes a key of any length")))
    }

    fn hash_output_len(&self) -> usize {
        <A as Digest>::output_size()
    }
}

impl<A: Algorithm> tls_hmac::Key for HmacKey<A> {
    fn sign_concat(&self, first: &[u8], middle: &[&[u8]], last: &[u8]) -> tls_hmac::Tag {
        let mut mac = self.0.clone();
        mac.update(first);
        middle.iter().for_each(|part| mac.update(part));
        mac.update(last);
        tls_hmac::Tag::new(&mac.finalize().into_bytes())
    }

    fn tag_len(&self) -> usize {
        <A as Digest>::output_size()
    }
}

const TAG: usize = 16;

struct Gcm<C>(PhantomData<C>);
struct GcmKey<C>(C, Iv);

/// One of the two ciphers, and how rustls wants to hand out its keys.
trait Cipher: aes_gcm::KeyInit + Send + Sync + 'static {
    const KEY: usize;
    fn secrets(key: AeadKey, iv: Iv) -> ConnectionTrafficSecrets;
    fn seal(&self, nonce: [u8; 12], aad: &[u8], data: &mut [u8]) -> Option<[u8; TAG]>;
    fn open(&self, nonce: [u8; 12], aad: &[u8], data: &mut [u8], tag: [u8; TAG]) -> Option<()>;
}

macro_rules! cipher {
    ($cipher:ty, $key:literal, $secrets:ident) => {
        impl Cipher for $cipher {
            const KEY: usize = $key;

            fn secrets(key: AeadKey, iv: Iv) -> ConnectionTrafficSecrets {
                ConnectionTrafficSecrets::$secrets { key, iv }
            }

            fn seal(&self, nonce: [u8; 12], aad: &[u8], data: &mut [u8]) -> Option<[u8; TAG]> {
                let tag = self.encrypt_inout_detached(&nonce.into(), aad, data.into());
                tag.ok().map(Into::into)
            }

            fn open(
                &self,
                nonce: [u8; 12],
                aad: &[u8],
                data: &mut [u8],
                tag: [u8; TAG],
            ) -> Option<()> {
                self.decrypt_inout_detached(&nonce.into(), aad, data.into(), &Tag::from(tag))
                    .ok()
            }
        }
    };
}

cipher!(Aes256Gcm, 32, Aes256Gcm);
cipher!(Aes128Gcm, 16, Aes128Gcm);

impl<C: Cipher> Gcm<C> {
    fn key(key: &AeadKey, iv: Iv) -> GcmKey<C> {
        let key = C::new_from_slice(key.as_ref());
        GcmKey(key.expect("rustls gives as many bytes as `key_len`"), iv)
    }
}

impl<C: Cipher> Tls13AeadAlgorithm for Gcm<C> {
    fn encrypter(&self, key: AeadKey, iv: Iv) -> Box<dyn MessageEncrypter> {
        Box::new(Self::key(&key, iv))
    }

    fn decrypter(&self, key: AeadKey, iv: Iv) -> Box<dyn MessageDecrypter> {
        Box::new(Self::key(&key, iv))
    }

    fn key_len(&self) -> usize {
        C::KEY
    }

    fn extract_keys(
        &self,
        key: AeadKey,
        iv: Iv,
    ) -> Result<ConnectionTrafficSecrets, UnsupportedOperationError> {
        Ok(C::secrets(key, iv))
    }
}

impl<C: Cipher> MessageEncrypter for GcmKey<C> {
    fn encrypt(
        &mut self,
        message: OutboundPlainMessage<'_>,
        number: u64,
    ) -> Result<OutboundOpaqueMessage, Error> {
        let size = self.encrypted_payload_len(message.payload.len());
        let mut out = PrefixedPayload::with_capacity(size);
        out.extend_from_chunks(&message.payload);
        out.extend_from_slice(&message.typ.to_array());
        let (nonce, aad) = (Nonce::new(&self.1, number).0, make_tls13_aad(size));
        let tag = self.0.seal(nonce, &aad, out.as_mut());
        out.extend_from_slice(&tag.ok_or(Error::EncryptError)?);
        // That is what TLS 1.3 calls itself here, for the sake of old equipment on the way.
        let version = ProtocolVersion::TLSv1_2;
        let kind = ContentType::ApplicationData;
        Ok(OutboundOpaqueMessage::new(kind, version, out))
    }

    fn encrypted_payload_len(&self, length: usize) -> usize {
        length + 1 + TAG
    }
}

impl<C: Cipher> MessageDecrypter for GcmKey<C> {
    fn decrypt<'a>(
        &mut self,
        mut message: InboundOpaqueMessage<'a>,
        number: u64,
    ) -> Result<InboundPlainMessage<'a>, Error> {
        let payload = &mut message.payload;
        let (nonce, aad) = (Nonce::new(&self.1, number).0, make_tls13_aad(payload.len()));
        let (data, tag) = payload
            .split_last_chunk_mut::<TAG>()
            .ok_or(Error::DecryptError)?;
        let length = data.len();
        let opened = self.0.open(nonce, &aad, data, *tag);
        opened.ok_or(Error::DecryptError)?;
        payload.truncate(length);
        message.into_tls13_unpadded_message()
    }
}

const BAD_SHARE: Error = Error::PeerMisbehaved(PeerMisbehaved::InvalidKeyShare);
const X25519: usize = 32;

/// X25519 alone, for servers that have nothing newer.
#[derive(Debug)]
struct Classical;

struct ClassicalStarted {
    secret: Zeroizing<[u8; X25519]>,
    public: [u8; X25519],
}

impl ClassicalStarted {
    fn new() -> Result<Self, Error> {
        let mut secret = Zeroizing::new([0; X25519]);
        random(&mut *secret)?;
        let public = x25519_dalek::x25519(*secret, x25519_dalek::X25519_BASEPOINT_BYTES);
        Ok(Self { secret, public })
    }

    fn shared(&self, theirs: &[u8]) -> Result<Zeroizing<[u8; X25519]>, Error> {
        let theirs = theirs.try_into().map_err(|_| BAD_SHARE)?;
        let shared = Zeroizing::new(x25519_dalek::x25519(*self.secret, theirs));
        // Then the other side's number was one of the few that make every secret the same
        // (RFC 8446, 7.4.2).
        let or = shared.iter().fold(0, |or, byte| or | byte);
        if or == 0 { Err(BAD_SHARE) } else { Ok(shared) }
    }
}

impl SupportedKxGroup for Classical {
    fn start(&self) -> Result<Box<dyn ActiveKeyExchange>, Error> {
        Ok(Box::new(ClassicalStarted::new()?))
    }

    fn ffdhe_group(&self) -> Option<FfdheGroup<'static>> {
        None
    }

    fn name(&self) -> NamedGroup {
        NamedGroup::X25519
    }
}

impl ActiveKeyExchange for ClassicalStarted {
    fn complete(self: Box<Self>, theirs: &[u8]) -> Result<SharedSecret, Error> {
        Ok(SharedSecret::from(&self.shared(theirs)?[..]))
    }

    fn pub_key(&self) -> &[u8] {
        &self.public
    }

    fn ffdhe_group(&self) -> Option<FfdheGroup<'static>> {
        None
    }

    fn group(&self) -> NamedGroup {
        NamedGroup::X25519
    }
}

/// X25519MLKEM768 (RFC 10024): both have to be broken to read the connection.
#[derive(Debug)]
struct Hybrid;

struct HybridStarted {
    classical: ClassicalStarted,
    secret: mlkem768::MlKem768PrivateKey,
    /// ML-KEM's, and then X25519's.
    public: Vec<u8>,
}

/// What a server answers with for ML-KEM-768.
const CIPHERTEXT: usize = 1088;

impl SupportedKxGroup for Hybrid {
    fn start(&self) -> Result<Box<dyn ActiveKeyExchange>, Error> {
        let classical = ClassicalStarted::new()?;
        let mut seed = Zeroizing::new([0; 64]);
        random(&mut *seed)?;
        let (secret, public) = mlkem768::portable::generate_key_pair(*seed).into_parts();
        let public = [public.as_ref(), &classical.public].concat();
        Ok(Box::new(HybridStarted {
            classical,
            secret,
            public,
        }))
    }

    fn ffdhe_group(&self) -> Option<FfdheGroup<'static>> {
        None
    }

    fn name(&self) -> NamedGroup {
        NamedGroup::X25519MLKEM768
    }

    fn usable_for_version(&self, version: ProtocolVersion) -> bool {
        version == ProtocolVersion::TLSv1_3
    }
}

impl ActiveKeyExchange for HybridStarted {
    fn complete(self: Box<Self>, theirs: &[u8]) -> Result<SharedSecret, Error> {
        let (ciphertext, theirs) = theirs.split_first_chunk::<CIPHERTEXT>().ok_or(BAD_SHARE)?;
        let classical = self.classical.shared(theirs)?;
        let quantum = mlkem768::portable::decapsulate(&self.secret, &ciphertext.into());
        let quantum = Zeroizing::new(quantum);
        let both = Zeroizing::new([&quantum[..], &classical[..]].concat());
        Ok(SharedSecret::from(&both[..]))
    }

    /// So that a server without ML-KEM needs no second round.
    fn hybrid_component(&self) -> Option<(NamedGroup, &[u8])> {
        Some((NamedGroup::X25519, &self.classical.public))
    }

    fn complete_hybrid_component(self: Box<Self>, theirs: &[u8]) -> Result<SharedSecret, Error> {
        Box::new(self.classical).complete(theirs)
    }

    fn pub_key(&self) -> &[u8] {
        &self.public
    }

    fn ffdhe_group(&self) -> Option<FfdheGroup<'static>> {
        None
    }

    fn group(&self) -> NamedGroup {
        NamedGroup::X25519MLKEM768
    }
}
