// SPDX-License-Identifier: MIT OR Apache-2.0
//! The private key's file: 32 random bytes, from which both keys are made
//! (`toren_update::SecretKey`), encrypted with a passphrase.
//!
//! In this order: the magic (16 bytes), Argon2id's memory in KiB, passes and lanes (`u32`,
//! little-endian), its salt (16 bytes), and the 32 bytes with AES-256-GCM-SIV, tag last. The key is
//! new for each file, so the nonce is zero; everything before the 32 bytes is authenticated.

use aes_gcm_siv::aead::{Aead, KeyInit, Payload};
use aes_gcm_siv::{Aes256GcmSiv, Nonce};
use argon2::{Algorithm, Argon2, Params, Version};
use zeroize::Zeroizing;

const MAGIC: &[u8; 16] = b"TOREN-UPDATE-KEY";
const SALT: usize = 16;
const HEAD: usize = MAGIC.len() + 12 + SALT;
const SEALED: usize = 32 + 16;

pub type Secret = Zeroizing<[u8; 32]>;

/// What each guess at the passphrase costs.
#[derive(Clone, Copy)]
pub struct Cost {
    memory_kib: u32,
    passes: u32,
    lanes: u32,
}

impl Cost {
    /// As for the password of a disk (`tfs::keys`).
    pub const FULL: Cost = Cost {
        memory_kib: 1 << 20,
        passes: 3,
        lanes: 4,
    };
}

pub fn random<const N: usize>() -> Result<Zeroizing<[u8; N]>, String> {
    let mut bytes = Zeroizing::new([0; N]);
    getrandom::fill(&mut bytes[..]).map_err(|e| format!("no random numbers: {e}"))?;
    Ok(bytes)
}

fn cipher(passphrase: &[u8], cost: Cost, salt: &[u8]) -> Result<Aes256GcmSiv, String> {
    let mut key = Zeroizing::new([0u8; 32]);
    Params::new(cost.memory_kib, cost.passes, cost.lanes, Some(key.len()))
        .and_then(|params| {
            Argon2::new(Algorithm::Argon2id, Version::V0x13, params).hash_password_into(
                passphrase,
                salt,
                &mut key[..],
            )
        })
        .map_err(|e| format!("the passphrase cannot be used on this computer: {e}"))?;
    Aes256GcmSiv::new_from_slice(&key[..]).map_err(|e| e.to_string())
}

pub fn seal(secret: &Secret, passphrase: &[u8], cost: Cost) -> Result<Vec<u8>, String> {
    let mut file = MAGIC.to_vec();
    for number in [cost.memory_kib, cost.passes, cost.lanes] {
        file.extend(number.to_le_bytes());
    }
    file.extend(random::<SALT>()?.iter());
    let sealed = cipher(passphrase, cost, &file[HEAD - SALT..])?
        .encrypt(
            &Nonce::default(),
            Payload {
                msg: &secret[..],
                aad: &file,
            },
        )
        .map_err(|e| e.to_string())?;
    file.extend(sealed);
    Ok(file)
}

/// `Ok(None)`: the wrong passphrase, or a damaged file.
pub fn open(file: &[u8], passphrase: &[u8]) -> Result<Option<Secret>, String> {
    if !file.starts_with(MAGIC) || file.len() != HEAD + SEALED {
        return Err("this is not a key file of sign-update".into());
    }
    let (head, sealed) = file.split_at(HEAD);
    let number = |i: usize| {
        let at = MAGIC.len() + 4 * i;
        u32::from_le_bytes([head[at], head[at + 1], head[at + 2], head[at + 3]])
    };
    let cost = Cost {
        memory_kib: number(0),
        passes: number(1),
        lanes: number(2),
    };
    // A changed file must not make this program take all memory, or all day.
    if cost.memory_kib > Cost::FULL.memory_kib || cost.passes > 16 || cost.lanes > 16 {
        return Err("the key file is damaged".into());
    }
    let opened = cipher(passphrase, cost, &head[HEAD - SALT..])?.decrypt(
        &Nonce::default(),
        Payload {
            msg: sealed,
            aad: head,
        },
    );
    let Ok(plain) = opened.map(Zeroizing::new) else {
        return Ok(None);
    };
    let mut secret = Secret::default();
    secret.copy_from_slice(&plain);
    Ok(Some(secret))
}

#[cfg(test)]
mod tests {
    use super::*;

    const CHEAP: Cost = Cost {
        memory_kib: 64,
        passes: 1,
        lanes: 1,
    };

    #[test]
    fn a_key_file_opens_with_its_passphrase_only() {
        let secret = random().unwrap();
        let file = seal(&secret, b"right", CHEAP).unwrap();
        assert_eq!(open(&file, b"right").unwrap().unwrap()[..], secret[..]);
        assert!(open(&file, b"wrong").unwrap().is_none());
        assert_ne!(file, seal(&secret, b"right", CHEAP).unwrap());
    }

    #[test]
    fn a_changed_key_file_does_not_open() {
        let file = seal(&random().unwrap(), b"right", CHEAP).unwrap();
        for i in 0..file.len() {
            let mut changed = file.clone();
            changed[i] ^= 1;
            assert!(!matches!(open(&changed, b"right"), Ok(Some(_))), "byte {i}");
        }
        assert!(open(&file[..file.len() - 1], b"right").is_err());
    }
}
