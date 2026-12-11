// SPDX-License-Identifier: MIT OR Apache-2.0
//! The recovery key as 24 words and passphrase suggestions: BIP-39 test vectors (Trezor's
//! `vectors.json`, 256-bit entries), the word list's hash, tolerant reading, and round trips.
//! See TESTING.md "Key slots".

use proptest::prelude::*;
use sha2::{Digest, Sha256};
use tfs::crypto::{Entropy, EntropyError};
use tfs::words::*;

fn hex(s: &str) -> [u8; 32] {
    let mut k = [0u8; 32];
    for (i, b) in k.iter_mut().enumerate() {
        *b = u8::from_str_radix(&s[2 * i..2 * i + 2], 16).unwrap();
    }
    k
}

const VECTORS: [(&str, &str); 5] = [
    (
        "0000000000000000000000000000000000000000000000000000000000000000",
        "abandon abandon abandon abandon abandon abandon abandon abandon abandon abandon abandon abandon abandon abandon abandon abandon abandon abandon abandon abandon abandon abandon abandon art",
    ),
    (
        "7f7f7f7f7f7f7f7f7f7f7f7f7f7f7f7f7f7f7f7f7f7f7f7f7f7f7f7f7f7f7f7f",
        "legal winner thank year wave sausage worth useful legal winner thank year wave sausage worth useful legal winner thank year wave sausage worth title",
    ),
    (
        "8080808080808080808080808080808080808080808080808080808080808080",
        "letter advice cage absurd amount doctor acoustic avoid letter advice cage absurd amount doctor acoustic avoid letter advice cage absurd amount doctor acoustic bless",
    ),
    (
        "ffffffffffffffffffffffffffffffffffffffffffffffffffffffffffffffff",
        "zoo zoo zoo zoo zoo zoo zoo zoo zoo zoo zoo zoo zoo zoo zoo zoo zoo zoo zoo zoo zoo zoo zoo vote",
    ),
    (
        "68a79eaca2324873eacc50cb9c6eca8cc68ea5d936f98787c60c7ebc74e6ce7c",
        "hamster diagram private dutch cause delay private meat slide toddler razor book happy fancy gospel tennis maple dilemma loan word shrug inflict delay length",
    ),
];

#[test]
fn bip39_vectors() {
    for (k, w) in VECTORS {
        let key = hex(k);
        assert_eq!(recovery_words(&key).join(" "), w);
        assert_eq!(parse_recovery_words(w), Ok(key));
    }
}

/// The list is BIP-39's English list, byte for byte (SHA-256 published with the BIP).
#[test]
fn the_word_list_is_bip39_english() {
    let all: Vec<&str> = (0..LIST_LEN).map(word).collect();
    let text = all.join("\n") + "\n";
    assert_eq!(
        Sha256::digest(text.as_bytes())
            .iter()
            .map(|b| format!("{b:02x}"))
            .collect::<String>(),
        "2f5eed53a4727b4bf8880d8f3f199efc90e58503646d9ff8eff3a2ed3b24dbda"
    );
    // Sorted (reading searches it) and unique in the first four letters.
    assert!(all.windows(2).all(|p| p[0] < p[1]));
    let mut p: Vec<&str> = all.iter().map(|w| &w[..w.len().min(4)]).collect();
    p.sort();
    p.dedup();
    assert_eq!(p.len(), LIST_LEN);
}

#[test]
fn reading_is_tolerant_but_strict_about_mistakes() {
    let (k, w) = VECTORS[4];
    let key = hex(k);
    // Four letters, any case, any whitespace.
    let short: Vec<String> = w
        .split(' ')
        .enumerate()
        .map(|(i, x)| {
            let x = &x[..x.len().min(4)];
            if i % 2 == 0 {
                x.to_uppercase()
            } else {
                x.into()
            }
        })
        .collect();
    assert_eq!(parse_recovery_words(&short.join(" \n\t ")), Ok(key));
    assert_eq!(parse_recovery_words(&format!("  {w}\n")), Ok(key));

    let words: Vec<&str> = w.split(' ').collect();
    let with = |i: usize, x: &str| {
        let mut v = words.clone();
        v[i] = x;
        v.join(" ")
    };
    assert_eq!(
        parse_recovery_words(&words[..23].join(" ")),
        Err(WordsError::WrongCount { count: 23 })
    );
    assert_eq!(
        parse_recovery_words(&format!("{w} zoo")),
        Err(WordsError::WrongCount { count: 25 })
    );
    // "aba" names only "abandon", but three letters are not enough.
    for bad in ["ham", "aba", "hamsterx", "xyzzy", "häms", "abandonabandon"] {
        assert_eq!(
            parse_recovery_words(&with(0, bad)),
            Err(WordsError::UnknownWord { index: 0 }),
            "{bad}"
        );
    }
    // Two words swapped: the checksum catches it.
    let mut v = words.clone();
    v.swap(3, 4);
    assert_eq!(
        parse_recovery_words(&v.join(" ")),
        Err(WordsError::Checksum)
    );
}

struct Seq(u64);
impl Entropy for Seq {
    fn fill(&mut self, buf: &mut [u8]) -> Result<(), EntropyError> {
        for b in buf.iter_mut() {
            self.0 = self
                .0
                .wrapping_mul(6364136223846793005)
                .wrapping_add(1442695040888963407);
            *b = (self.0 >> 33) as u8;
        }
        Ok(())
    }
}

struct Fail;
impl Entropy for Fail {
    fn fill(&mut self, _: &mut [u8]) -> Result<(), EntropyError> {
        Err(EntropyError)
    }
}

#[test]
fn passphrase_suggestions() {
    let mut e = Seq(1);
    for n in MIN_PASSPHRASE_WORDS..=MAX_PASSPHRASE_WORDS {
        let p = suggest_passphrase(n, &mut e).unwrap();
        let w: Vec<&str> = p.split(' ').collect();
        assert_eq!(w.len(), n);
        assert!(w.iter().all(|x| (0..LIST_LEN).any(|i| word(i) == *x)));
    }
    for n in [0, MIN_PASSPHRASE_WORDS - 1, MAX_PASSPHRASE_WORDS + 1] {
        assert_eq!(suggest_passphrase(n, &mut e), Err(WordsError::BadLength));
    }
    assert_eq!(suggest_passphrase(5, &mut Fail), Err(WordsError::NoEntropy));
    assert_eq!(new_recovery_key(&mut Fail), Err(WordsError::NoEntropy));
    // Every word of the list can come up: 40,000 draws reach all 2,048.
    let mut seen = vec![false; LIST_LEN];
    for _ in 0..4000 {
        for x in suggest_passphrase(10, &mut e).unwrap().split(' ') {
            seen[(0..LIST_LEN).find(|&i| word(i) == x).unwrap()] = true;
        }
    }
    assert!(seen.iter().all(|&s| s));
    assert_ne!(new_recovery_key(&mut e), new_recovery_key(&mut e));
}

proptest! {
    #[test]
    fn any_key_round_trips(key in any::<[u8; 32]>()) {
        let w = recovery_words(&key).join(" ");
        prop_assert_eq!(parse_recovery_words(&w), Ok(key));
    }

    /// Replacing one word never gives back the same key: either the checksum catches it, or (1 in
    /// 256) it reads as a different key, which then fails to open any slot.
    #[test]
    fn one_wrong_word_never_reads_as_the_key(key in any::<[u8; 32]>(), i in 0usize..24, j in 0usize..2048) {
        let mut w: Vec<&str> = recovery_words(&key).to_vec();
        prop_assume!(w[i] != word(j));
        w[i] = word(j);
        prop_assert_ne!(parse_recovery_words(&w.join(" ")), Ok(key));
    }
}
