// SPDX-License-Identifier: MIT OR Apache-2.0
//! Making the two keys and the two signatures. Not part of Toren: only the signing tool and the
//! tests turn the feature on.

extern crate alloc;

use super::*;
use alloc::vec::Vec;
use hkdf::Hkdf;
use zeroize::Zeroizing;

/// Both private keys, made from one secret of 32 random bytes, so that 24 words on paper are a
/// whole copy of them.
pub struct SecretKey {
    slh: slh_dsa::SigningKey<Sha2_256s>,
    ml: ml_dsa::SigningKey<MlDsa87>,
}

impl SecretKey {
    pub fn from_secret(secret: &[u8; 32]) -> SecretKey {
        SecretKey::derive(secret, b"toren-update-key-1")
    }

    fn derive(secret: &[u8; 32], purpose: &[u8]) -> SecretKey {
        let derive = Hkdf::<Sha384>::new(Some(purpose), secret);
        let mut slh = Zeroizing::new([0u8; 96]);
        let mut ml = Zeroizing::new([0u8; 32]);
        derive
            .expand(b"slh-dsa-sha2-256s", &mut slh[..])
            .expect("a length HKDF can give");
        derive
            .expand(b"ml-dsa-87", &mut ml[..])
            .expect("a length HKDF can give");
        SecretKey {
            slh: slh_dsa::SigningKey::slh_keygen_internal(&slh[..32], &slh[32..64], &slh[64..]),
            ml: ml_dsa::SigningKey::from_seed(&(*ml).into()),
        }
    }

    /// The key file with the public halves ([`PublicKey::parse`]).
    pub fn public(&self) -> Vec<u8> {
        self.public_file(KEY_MAGIC)
    }

    fn public_file(&self, magic: &[u8; 16]) -> Vec<u8> {
        let slh: &slh_dsa::VerifyingKey<Sha2_256s> = self.slh.as_ref();
        let ml = self.ml.expanded_key().verifying_key();
        [&magic[..], &slh.to_bytes(), &ml.encode()].concat()
    }

    /// The head of an update file with this manifest, signed.
    pub fn sign(&self, manifest: &Manifest) -> Vec<u8> {
        self.signed(&manifest.to_bytes(), CONTEXT)
    }

    pub(super) fn signed(&self, message: &[u8; MANIFEST], context: &[u8]) -> Vec<u8> {
        let mut head = alloc::vec![0; HEAD];
        head[..MANIFEST].copy_from_slice(message);
        let slh = self
            .slh
            .try_sign_with_context(message, context, None)
            .expect("the context is short");
        head[MANIFEST..ML_AT].copy_from_slice(&slh.to_bytes());
        let ml = self
            .ml
            .expanded_key()
            .sign_deterministic(message, context)
            .expect("the context is short");
        head[ML_AT..SIGNED_END].copy_from_slice(&ml.encode());
        head
    }
}

/// The key for notices, made from a secret of its own. Even with the main key's secret it would be another key.
pub struct NoticeSecret(pub(super) SecretKey);

impl NoticeSecret {
    pub fn from_secret(secret: &[u8; 32]) -> NoticeSecret {
        NoticeSecret(SecretKey::derive(secret, b"toren-notice-key-1"))
    }

    /// The key file with the public halves ([`notice::NoticeKey::parse`]).
    pub fn public(&self) -> Vec<u8> {
        self.0.public_file(notice::KEY_MAGIC)
    }

    pub fn sign(&self, notice: &notice::Notice) -> Vec<u8> {
        self.0.signed(&notice.to_bytes(), notice::CONTEXT)
    }
}
