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
        let derive = Hkdf::<Sha384>::new(Some(b"toren-update-key-1"), secret);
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
        let slh: &slh_dsa::VerifyingKey<Sha2_256s> = self.slh.as_ref();
        let ml = self.ml.expanded_key().verifying_key();
        [&KEY_MAGIC[..], &slh.to_bytes(), &ml.encode()].concat()
    }

    /// The head of an update file with this manifest, signed.
    pub fn sign(&self, manifest: &Manifest) -> Vec<u8> {
        let mut head = alloc::vec![0; HEAD];
        let message = manifest.to_bytes();
        head[..MANIFEST].copy_from_slice(&message);
        let slh = self
            .slh
            .try_sign_with_context(&message, CONTEXT, None)
            .expect("the context is short");
        head[MANIFEST..ML_AT].copy_from_slice(&slh.to_bytes());
        let ml = self
            .ml
            .expanded_key()
            .sign_deterministic(&message, CONTEXT)
            .expect("the context is short");
        head[ML_AT..SIGNED_END].copy_from_slice(&ml.encode());
        head
    }
}
