// SPDX-License-Identifier: MIT OR Apache-2.0
//! Words for humans: the recovery key as 24 words, and passphrase suggestions (CRYPTO.md "Key
//! hierarchy", TFS.md "Key slots").
//!
//! Both use the BIP-39 English word list (2,048 words, MIT, see THIRD\_PARTY\_NOTICES.md). Every
//! word is unique in its first four letters, so four letters are enough to type one.
//!
//! **The recovery key** is 256 random bits written as 24 words with BIP-39's encoding: the key
//! and the first byte of its SHA-256 make 264 bits, 11 per word. The last 8 bits find almost
//! every typing mistake (all but 1 in 256). Only the encoding is BIP-39's: the words *are* the key,
//! nothing is derived from them the way a wallet derives a seed, and they must never be typed
//! into a wallet.
//!
//! **Passphrase suggestions** are words drawn uniformly from the list: 11 bits per word, so 5
//! words give 55 bits. Against an attacker with the disk that guesses through Argon2id (TFS.md),
//! that is the strong default; fewer words are the user's choice, with a warning.

#![expect(
    clippy::arithmetic_side_effects,
    reason = "positions in the fixed word list and in a key of 264 bits"
)]

use alloc::string::String;
use alloc::vec::Vec;
use sha2::{Digest, Sha256};
use zeroize::Zeroize;

use crate::crypto::{Entropy, KEY_LEN};

/// The word list, one word per line.
const LIST: &str = include_str!("bip39-english.txt");
/// Words in the list.
pub const LIST_LEN: usize = 2048;
/// Words in a recovery key.
pub const RECOVERY_WORDS: usize = 24;
/// Fewest words in a passphrase suggestion (44 bits).
pub const MIN_PASSPHRASE_WORDS: usize = 4;
/// Most words in a passphrase suggestion.
pub const MAX_PASSPHRASE_WORDS: usize = 12;
/// Bits each word of a passphrase suggestion adds.
pub const BITS_PER_WORD: usize = 11;

/// Errors from reading words.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum WordsError {
    /// Not 24 words.
    WrongCount {
        /// How many there were.
        count: usize,
    },
    /// Word `index` (from 0) is not in the list, and is not the first four (or more) letters of
    /// exactly one word.
    UnknownWord {
        /// Its position.
        index: usize,
    },
    /// Every word is known but the checksum does not match: a word is wrong or two are swapped.
    Checksum,
    /// A passphrase suggestion outside [`MIN_PASSPHRASE_WORDS`]..=[`MAX_PASSPHRASE_WORDS`].
    BadLength,
    /// The entropy source failed.
    NoEntropy,
}

/// Start of each word in [`LIST`], and one past the end: computed when compiling.
const OFFSETS: [u16; LIST_LEN + 1] = offsets();

const fn offsets() -> [u16; LIST_LEN + 1] {
    let b = LIST.as_bytes();
    let mut out = [0u16; LIST_LEN + 1];
    let (mut i, mut n) = (0, 1);
    while i < b.len() {
        if b[i] == b'\n' {
            assert!(n <= LIST_LEN, "too many words");
            out[n] = (i + 1) as u16;
            n += 1;
        }
        i += 1;
    }
    assert!(n == LIST_LEN + 1, "the list must have 2048 lines");
    out
}

/// Word `i` of the list (`i` < [`LIST_LEN`]).
pub fn word(i: usize) -> &'static str {
    &LIST[OFFSETS[i] as usize..OFFSETS[i + 1] as usize - 1]
}

/// The list's index of `w`: the word itself, or at least its first four letters when they
/// name exactly one word. Upper and lower case are the same. The list is sorted, so this is a
/// binary search.
pub fn index_of(w: &str) -> Option<usize> {
    // The longest word has 8 letters.
    let mut buf = [0u8; 8];
    if !w.is_ascii() || w.len() > buf.len() {
        return None;
    }
    for (o, b) in buf.iter_mut().zip(w.bytes()) {
        *o = b.to_ascii_lowercase();
    }
    let w = &buf[..w.len()];
    let (mut lo, mut hi) = (0, LIST_LEN);
    while lo < hi {
        let mid = (lo + hi) / 2;
        if word(mid).as_bytes() < w {
            lo = mid + 1;
        } else {
            hi = mid;
        }
    }
    let starts = |i: usize| i < LIST_LEN && word(i).as_bytes().starts_with(w);
    // Words that start with `w` follow each other from `lo`; exactly one may be taken.
    let whole = lo < LIST_LEN && word(lo).as_bytes() == w;
    (whole || (w.len() >= 4 && starts(lo) && !starts(lo + 1))).then_some(lo)
}

/// The 24 words for a recovery key.
pub fn recovery_words(key: &[u8; KEY_LEN]) -> [&'static str; RECOVERY_WORDS] {
    let mut bits = [0u8; KEY_LEN + 1];
    bits[..KEY_LEN].copy_from_slice(key);
    bits[KEY_LEN] = Sha256::digest(key)[0];
    let mut out = [""; RECOVERY_WORDS];
    for (i, w) in out.iter_mut().enumerate() {
        *w = word(take11(&bits, i));
    }
    bits.zeroize();
    out
}

/// Reads a recovery key from its 24 words, separated by any whitespace. Each word may be
/// written in full or by its first four letters, in any case.
pub fn parse_recovery_words(text: &str) -> Result<[u8; KEY_LEN], WordsError> {
    let count = text.split_whitespace().count();
    if count != RECOVERY_WORDS {
        return Err(WordsError::WrongCount { count });
    }
    let mut bits = [0u8; KEY_LEN + 1];
    for (i, w) in text.split_whitespace().enumerate() {
        let v = index_of(w).ok_or(WordsError::UnknownWord { index: i })?;
        put11(&mut bits, i, v);
    }
    let mut key = [0u8; KEY_LEN];
    key.copy_from_slice(&bits[..KEY_LEN]);
    let ok = Sha256::digest(key)[0] == bits[KEY_LEN];
    bits.zeroize();
    if !ok {
        key.zeroize();
        return Err(WordsError::Checksum);
    }
    Ok(key)
}

/// A new random recovery key.
pub fn new_recovery_key(entropy: &mut dyn Entropy) -> Result<[u8; KEY_LEN], WordsError> {
    let mut k = [0u8; KEY_LEN];
    entropy.fill(&mut k).map_err(|_| WordsError::NoEntropy)?;
    Ok(k)
}

/// A passphrase suggestion of `words` random words separated by spaces
/// (`words` × [`BITS_PER_WORD`] bits).
pub fn suggest_passphrase(words: usize, entropy: &mut dyn Entropy) -> Result<String, WordsError> {
    if !(MIN_PASSPHRASE_WORDS..=MAX_PASSPHRASE_WORDS).contains(&words) {
        return Err(WordsError::BadLength);
    }
    let mut r = [0u8; 2 * MAX_PASSPHRASE_WORDS];
    entropy
        .fill(&mut r[..2 * words])
        .map_err(|_| WordsError::NoEntropy)?;
    let picked: Vec<&str> = r[..2 * words]
        .as_chunks::<2>()
        .0
        .iter()
        // 2048 is a power of two, so the low 11 bits of a uniform u16 are uniform.
        .map(|c| word(u16::from_le_bytes([c[0], c[1]]) as usize & (LIST_LEN - 1)))
        .collect();
    r.zeroize();
    Ok(picked.join(" "))
}

/// The `i`th 11-bit group of `bits`, most significant bit first (BIP-39 order).
fn take11(bits: &[u8], i: usize) -> usize {
    (0..11).fold(0, |v, j| {
        let b = i * 11 + j;
        (v << 1) | ((bits[b / 8] >> (7 - b % 8)) & 1) as usize
    })
}

/// Writes `v` as the `i`th 11-bit group of `bits`.
fn put11(bits: &mut [u8], i: usize, v: usize) {
    for j in 0..11 {
        let b = i * 11 + j;
        if (v >> (10 - j)) & 1 != 0 {
            bits[b / 8] |= 1 << (7 - b % 8);
        }
    }
}
