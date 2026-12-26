// SPDX-License-Identifier: MIT OR Apache-2.0
//! HKDF-SHA-384 (RFC 5869) for a key of 32 bytes, with everything that is derived from a key wiped.
//!
//! The `hkdf` crate leaves the extracted key, its output blocks and what HMAC makes of the key on the
//! stack (TFS-020). The digest states are wiped by `sha2`. A test compares the two.

use sha2::{Digest, Sha384};
use zeroize::Zeroizing;

/// SHA-384 takes blocks of this many bytes, and gives [`HASH`].
const BLOCK: usize = 128;
const HASH: usize = 48;

type Mac = Zeroizing<[u8; HASH]>;

fn finish(hash: Sha384) -> Mac {
    let mut out = Mac::new([0; HASH]);
    let bytes: &mut [u8; HASH] = &mut out;
    hash.finalize_into(bytes.into());
    out
}

/// HMAC (RFC 2104) of `parts`, one after the other.
fn hmac(key: &[u8], parts: &[&[u8]]) -> Mac {
    let mut block = Zeroizing::new([0; BLOCK]);
    if let Some(start) = block.get_mut(..key.len()) {
        start.copy_from_slice(key);
    } else {
        let hashed = finish(Sha384::new_with_prefix(key));
        block[..HASH].copy_from_slice(&hashed[..]);
    }
    let mut keyed = |pad: u8| {
        block.iter_mut().for_each(|byte| *byte ^= pad);
        let hash = Sha384::new_with_prefix(&block[..]);
        block.iter_mut().for_each(|byte| *byte ^= pad);
        hash
    };
    let mut inner = keyed(0x36);
    let outer = keyed(0x5c);
    for part in parts {
        inner.update(part);
    }
    finish(outer.chain_update(&finish(inner)[..]))
}

/// Fill `out` with the key that `key`, `salt` and `info` give. Without a salt, `key` has to be random itself
/// (RFC 5869, section 3.1).
pub(crate) fn derive(salt: Option<&[u8]>, key: &[u8], info: &[u8], out: &mut [u8; 32]) {
    let extracted = hmac(salt.unwrap_or_default(), &[key]);
    // The first block of the output is longer than the key, so there is no second.
    let block = hmac(&extracted[..], &[info, &[1]]);
    out.copy_from_slice(&block[..32]);
}

#[cfg(test)]
mod tests {
    use super::*;
    use proptest::prelude::*;

    /// RFC 4231, test case 2 and 6 (a key longer than a block).
    #[test]
    fn hmac_gives_the_published_answers() {
        let hex = |mac: Mac| -> alloc::string::String {
            mac.iter()
                .map(|byte| alloc::format!("{byte:02x}"))
                .collect()
        };
        assert_eq!(
            hex(hmac(b"Jefe", &[b"what do ya want ", b"for nothing?"])),
            "af45d2e376484031617f78d2b58a6b1b9c7ef464f5a01b47e42ec3736322445e8e2240ca5e69e2c78b3239ecfab21649"
        );
        assert_eq!(
            hex(hmac(
                &[0xaa; 131],
                &[b"Test Using Larger Than Block-Size Key - Hash Key First"]
            )),
            "4ece084485813e9088d2c63a041bc5b44f9ef1012a2b588f3cd11f05033ac4c60c2ef6ab4030fe8296248df163f44952"
        );
    }

    proptest! {
        /// The disks that exist were made with the `hkdf` crate.
        #[test]
        fn it_gives_what_the_crate_gives(
            salt in proptest::collection::vec(any::<u8>(), 0..200),
            key in proptest::collection::vec(any::<u8>(), 0..200),
            info in proptest::collection::vec(any::<u8>(), 0..100),
        ) {
            let (mut ours, mut theirs) = ([0; 32], [0; 32]);
            derive(Some(&salt), &key, &info, &mut ours);
            hkdf::Hkdf::<Sha384>::new(Some(&salt), &key).expand(&info, &mut theirs).unwrap();
            prop_assert_eq!(ours, theirs);
            derive(None, &key, &info, &mut ours);
            hkdf::Hkdf::<Sha384>::new(None, &key).expand(&info, &mut theirs).unwrap();
            prop_assert_eq!(ours, theirs);
        }
    }
}
