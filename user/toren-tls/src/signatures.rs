// SPDX-License-Identifier: MIT OR Apache-2.0
//! Checks the signatures of certificates, and of a server that proves that the certificate is its
//! own. Nothing here has a secret.

use core::fmt;
use p256::ecdsa::signature::hazmat::PrehashVerifier;
use rsa::pkcs1::DecodeRsaPublicKey;
use rsa::{Pkcs1v15Sign, Pss, PublicKey};
use rustls::SignatureScheme;
use rustls::crypto::WebPkiSupportedAlgorithms;
use rustls::pki_types::{
    AlgorithmIdentifier, InvalidSignature, SignatureVerificationAlgorithm, alg_id,
};
use sha2::{Digest, Sha256, Sha384, Sha512};

pub const ALL: WebPkiSupportedAlgorithms = WebPkiSupportedAlgorithms {
    all: &[
        &P256_SHA256,
        &P256_SHA384,
        &P384_SHA256,
        &P384_SHA384,
        &PSS_SHA256,
        &PSS_SHA384,
        &PSS_SHA512,
        &PKCS1_SHA256,
        &PKCS1_SHA384,
        &PKCS1_SHA512,
    ],
    // In TLS 1.3 the first one counts for the server itself, and PKCS#1 only for certificates.
    mapping: &[
        (
            SignatureScheme::ECDSA_NISTP384_SHA384,
            &[&P384_SHA384, &P256_SHA384],
        ),
        (
            SignatureScheme::ECDSA_NISTP256_SHA256,
            &[&P256_SHA256, &P384_SHA256],
        ),
        (SignatureScheme::RSA_PSS_SHA512, &[&PSS_SHA512]),
        (SignatureScheme::RSA_PSS_SHA384, &[&PSS_SHA384]),
        (SignatureScheme::RSA_PSS_SHA256, &[&PSS_SHA256]),
        (SignatureScheme::RSA_PKCS1_SHA512, &[&PKCS1_SHA512]),
        (SignatureScheme::RSA_PKCS1_SHA384, &[&PKCS1_SHA384]),
        (SignatureScheme::RSA_PKCS1_SHA256, &[&PKCS1_SHA256]),
    ],
};

/// Gets the key, the message and the signature, all from the other side. `None` if they do not match.
type Verify = fn(&[u8], &[u8], &[u8]) -> Option<()>;

struct Check {
    key: AlgorithmIdentifier,
    signature: AlgorithmIdentifier,
    check: Verify,
}

impl fmt::Debug for Check {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_tuple("Check").field(&self.signature).finish()
    }
}

impl SignatureVerificationAlgorithm for Check {
    fn verify_signature(
        &self,
        key: &[u8],
        message: &[u8],
        signature: &[u8],
    ) -> Result<(), InvalidSignature> {
        (self.check)(key, message, signature).ok_or(InvalidSignature)
    }

    fn public_key_alg_id(&self) -> AlgorithmIdentifier {
        self.key
    }

    fn signature_alg_id(&self) -> AlgorithmIdentifier {
        self.signature
    }
}

macro_rules! ecdsa {
    ($name:ident, $curve:ident, $hash:ty, $key:ident, $signature:ident) => {
        static $name: Check = Check {
            key: alg_id::$key,
            signature: alg_id::$signature,
            check: |key, message, signature| {
                let key = $curve::ecdsa::VerifyingKey::from_sec1_bytes(key).ok()?;
                let signature = $curve::ecdsa::Signature::from_der(signature).ok()?;
                key.verify_prehash(&<$hash>::digest(message), &signature)
                    .ok()
            },
        };
    };
}

ecdsa!(P256_SHA256, p256, Sha256, ECDSA_P256, ECDSA_SHA256);
ecdsa!(P256_SHA384, p256, Sha384, ECDSA_P256, ECDSA_SHA384);
ecdsa!(P384_SHA256, p384, Sha256, ECDSA_P384, ECDSA_SHA256);
ecdsa!(P384_SHA384, p384, Sha384, ECDSA_P384, ECDSA_SHA384);

macro_rules! rsa {
    ($name:ident, $padding:expr, $hash:ty, $signature:ident) => {
        static $name: Check = Check {
            key: alg_id::RSA_ENCRYPTION,
            signature: alg_id::$signature,
            check: |key, message, signature| {
                let key = PublicKey::from_pkcs1_der(key).ok()?;
                if rsa::traits::PublicKeyParts::size(&key) < LEAST_RSA {
                    return None;
                }
                key.verify($padding, &<$hash>::digest(message), signature)
                    .ok()
            },
        };
    };
}

/// 2048 bits. The library itself refuses more than 4096.
const LEAST_RSA: usize = 256;

rsa!(PSS_SHA256, Pss::<Sha256>::new(), Sha256, RSA_PSS_SHA256);
rsa!(PSS_SHA384, Pss::<Sha384>::new(), Sha384, RSA_PSS_SHA384);
rsa!(PSS_SHA512, Pss::<Sha512>::new(), Sha512, RSA_PSS_SHA512);
rsa!(
    PKCS1_SHA256,
    Pkcs1v15Sign::new::<Sha256>(),
    Sha256,
    RSA_PKCS1_SHA256
);
rsa!(
    PKCS1_SHA384,
    Pkcs1v15Sign::new::<Sha384>(),
    Sha384,
    RSA_PKCS1_SHA384
);
rsa!(
    PKCS1_SHA512,
    Pkcs1v15Sign::new::<Sha512>(),
    Sha512,
    RSA_PKCS1_SHA512
);
